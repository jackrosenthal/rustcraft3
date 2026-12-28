//! Mafarazzo's pre-game ballot. Only the host assigns seats. The regular slot
//! table remains authoritative for the game, replay, and loading screen.
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

mod screen;

pub(super) fn has_dashboard(archive: &w3_mpq::Archive) -> bool {
    archive.read("war3map.j").or_else(|_| archive.read("Scripts\\war3map.j")).is_ok_and(|script| crate::tddash::is_mafarazzo_script(&script))
}

// Some revisions rename script globals. Check the map's internal title and
// player layout, independent of the filename used for LAN downloads.
pub(super) fn named_map(summary: &crate::skirmish::MapSummary) -> bool {
    summary.user_slots() == 11 && summary.text(&summary.info.name).to_ascii_lowercase().contains("mafarazzo")
}

const INVITE: &str = "Mafarazzo TD v1: type /bid 1 3 2 (optional positions), then /ready. After assignment use /move N, /veto or /continue.";
const PREFIX: &str = "/mafa1 ";

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Draft {
    // Changes on every new ballot or seating arrangement, so a delayed Continue
    // can never approve a different arrangement.
    revision: u32,
    review: bool,
    votes: Vec<u8>,
    ranks: BTreeMap<u8, Vec<usize>>,
    // Public membership only. Bit p of each position denotes player p.
    // Older hosts send just the recipient's ballot, so counts are unavailable.
    #[serde(default)]
    bidders: Option<[u16; 12]>,
    #[serde(skip)]
    clients: Vec<u8>,
}

#[derive(Serialize, Deserialize, Debug)]
enum Action {
    Hello,
    Communism(bool),
    Toggle(usize),
    Bid(Vec<usize>),
    Ready,
    Move(usize),
    Veto,
    Continue,
}

fn positions(setup: &Setup) -> Vec<usize> {
    setup
        .slots
        .iter()
        .enumerate()
        .filter_map(|(i, s)| (s.team != OBSERVERS && matches!(s.holder, Holder::Open | Holder::Human(_))).then_some(i))
        .collect()
}

// The players seated at those positions: observers have no say.
fn seated(setup: &Setup, seats: &[usize]) -> Vec<u8> {
    seats
        .iter()
        .filter_map(|&i| match setup.slots[i].holder {
            Holder::Human(id) => Some(id),
            _ => None,
        })
        .collect()
}

// Rank-maximal matching. Each nibble counts matches of one rank (at most
// twelve). For each set of occupied seats count optimal completions, then
// draw a single ticket among them. Even empty ballots get a uniform tie break.
fn assign(seats: &[usize], ballots: &[&[usize]], draw: impl FnOnce(u32) -> u32) -> Vec<usize> {
    let n = seats.len();
    assert!(ballots.len() <= n && n <= 12);
    let mut best = vec![(0u64, 1u32); 1 << n];
    let edges = |mask: usize, ballot: &[usize]| {
        seats
            .iter()
            .enumerate()
            .filter(move |(i, _)| mask & (1 << i) == 0)
            .map(move |(i, s)| {
                let score = ballot.iter().position(|p| p == s).map_or(0, |r| 1u64 << (4 * (n - 1 - r)));
                (i, mask | (1 << i), score)
            })
            .collect::<Vec<_>>()
    };
    for mask in (0..best.len()).rev() {
        let Some(ballot) = ballots.get(mask.count_ones() as usize) else { continue };
        let mut optimum = (0, 0);
        for (_, next, score) in edges(mask, ballot) {
            let (suffix, count) = best[next];
            let total = score + suffix;
            if total > optimum.0 {
                optimum = (total, count);
            } else if total == optimum.0 {
                optimum.1 += count;
            }
        }
        best[mask] = optimum;
    }
    let mut ticket = draw(best[0].1);
    let mut mask = 0;
    let mut result = Vec::new();
    for ballot in ballots {
        for (i, next, score) in edges(mask, ballot) {
            let (suffix, count) = best[next];
            if score + suffix != best[mask].0 {
                continue;
            }
            if ticket < count {
                result.push(seats[i]);
                mask = next;
                break;
            }
            ticket -= count;
        }
    }
    result
}

impl Draft {
    fn bidder_masks(&self) -> [u16; 12] {
        let mut masks = [0; 12];
        for (&pid, ballot) in &self.ranks {
            for &seat in ballot {
                masks[seat] |= 1 << pid;
            }
        }
        masks
    }

    fn reset(&mut self, review: bool) {
        self.review = review;
        self.revision = self.revision.wrapping_add(1);
        self.votes.clear();
    }

    fn apply(&mut self, setup: &mut Setup, pid: u8, action: Action) -> bool {
        let Some(from) = setup.slots.iter().position(|s| s.holder == Holder::Human(pid)) else { return false };
        let seats = positions(setup);
        let people = seated(setup, &seats);
        if !people.contains(&pid) {
            return false;
        }
        match action {
            Action::Hello => {
                if !self.clients.contains(&pid) {
                    self.clients.push(pid);
                }
            }
            Action::Toggle(i) if !self.review && seats.contains(&i) => {
                let ballot = self.ranks.entry(pid).or_default();
                if let Some(k) = ballot.iter().position(|&s| s == i) {
                    ballot.remove(k);
                } else {
                    ballot.push(i);
                }
                self.votes.retain(|&p| p != pid);
            }
            Action::Bid(rank)
                if !self.review && rank.len() <= seats.len() && rank.iter().enumerate().all(|(k, s)| seats.contains(s) && !rank[..k].contains(s)) =>
            {
                self.ranks.insert(pid, rank);
                self.votes.retain(|&p| p != pid);
            }
            Action::Ready if !self.review => {
                self.vote(pid);
                if self.votes.len() == people.len() {
                    let ballots: Vec<_> = people.iter().map(|p| self.ballot(*p)).collect();
                    let targets = assign(&seats, &ballots, |count| rand::random_range(0..count));
                    let players: Vec<_> = people
                        .iter()
                        .map(|&p| {
                            let s = setup.slot_of(p).unwrap();
                            (p, s.name.clone(), s.handicap)
                        })
                        .collect();
                    for i in seats {
                        setup.slots[i].holder = Holder::Open;
                        setup.slots[i].name.clear();
                        setup.slots[i].handicap = 0;
                    }
                    for ((p, name, handicap), i) in players.into_iter().zip(targets) {
                        setup.slots[i].handicap = handicap;
                        setup.slots[i].holder = Holder::Human(p);
                        setup.slots[i].name = name;
                    }
                    self.reset(true);
                }
            }
            Action::Move(to) if self.review && seats.contains(&to) && from != to => {
                let [a, b] = setup.slots.get_disjoint_mut([from, to]).unwrap();
                std::mem::swap(&mut a.holder, &mut b.holder);
                std::mem::swap(&mut a.name, &mut b.name);
                std::mem::swap(&mut a.handicap, &mut b.handicap);
                self.reset(true);
            }
            Action::Veto if self.review => self.reset(false),
            Action::Continue if self.review => {
                self.vote(pid);
                return self.votes.len() == people.len();
            }
            _ => {}
        }
        false
    }

    fn ballot(&self, pid: u8) -> &[usize] {
        self.ranks.get(&pid).map_or(&[], Vec::as_slice)
    }

    fn vote(&mut self, pid: u8) {
        if self.votes.contains(&pid) {
            self.votes.retain(|&p| p != pid);
        } else {
            self.votes.push(pid);
        }
    }
}

// Offer the extension as a readable lobby line. Only clients that answer
// receive private ballot snapshots. Older clients can use the same actions
// through ordinary lobby chat and see the resulting W3GS seat changes.
fn command(text: &str, communism: bool) -> Option<Action> {
    if let Some(arg) = crate::chatsound::command(text, "communism") {
        let on = match arg.to_ascii_lowercase().as_str() {
            "on" => true,
            "off" => false,
            _ => !communism,
        };
        return Some(Action::Communism(on));
    }
    let mut words = text.split_whitespace();
    let seat = |s: &str| s.parse::<usize>().ok()?.checked_sub(1);
    Some(match words.next()? {
        "/bid" => Action::Bid(words.map(seat).collect::<Option<_>>()?),
        "/move" => Action::Move(seat(words.next()?)?),
        "/ready" => Action::Ready,
        "/continue" => Action::Continue,
        "/veto" => Action::Veto,
        _ => return None,
    })
}

impl Lan {
    pub fn map_lobby(&self) -> bool {
        self.mafarazzo_map || self.drafting()
    }

    pub(super) fn drafting(&self) -> bool {
        self.draft.is_some()
    }

    pub(super) fn send_draft(&mut self) {
        let (Some(d), Some(h)) = (&self.draft, &mut self.host) else { return };
        let bidders = d.bidder_masks();
        for &pid in &d.clients {
            let mut view = d.clone();
            view.bidders = Some(bidders);
            view.ranks.retain(|&p, _| p == pid);
            h.chat(&[pid], Chat::Lobby(format!("{PREFIX}{}", serde_json::to_string(&view).unwrap())));
        }
    }

    pub(super) fn roster_change(&mut self, pid: u8, joined: bool) {
        if self.counting_down() {
            return;
        }
        let Some(d) = &mut self.draft else { return };
        d.clients.retain(|&p| p != pid);
        d.ranks.remove(&pid);
        if !joined {
            d.reset(false);
        } else {
            // A join leaves everyone else ready. During review it reopens bidding, to seat
            // the newcomer, but those there had all been ready with the same bids.
            if d.review {
                d.reset(false);
                d.votes = seated(&self.setup, &positions(&self.setup));
            }
            d.votes.retain(|&p| p != pid);
            self.host.as_mut().unwrap().chat(&[pid], Chat::Lobby(INVITE.into()));
        }
    }

    // Author of the message comes from the connection, never the payload.
    pub(super) fn draft_message(&mut self, pid: u8, text: &str) -> bool {
        if self.setup.saved {
            return false;
        }
        if self.client.is_some() && pid == HOST_PID {
            if text == INVITE {
                self.request(Action::Hello);
                return true;
            }
            if let Some(json) = text.strip_prefix(PREFIX) {
                if let Ok(d) = serde_json::from_str(json) {
                    self.rebuild |= self.draft.is_none();
                    self.draft = Some(d);
                }
                return true;
            }
        }
        let Some(d) = &self.draft else { return false };
        if self.host.is_none() {
            return false;
        }
        if let Some(json) = text.strip_prefix(PREFIX) {
            if let Ok((revision, action)) = serde_json::from_str::<(u32, Action)>(json) {
                if revision == d.revision || matches!(action, Action::Hello) {
                    self.apply_draft(pid, action);
                }
            }
            return true;
        }
        if let Some(action) = command(text, self.communism()) {
            self.apply_draft(pid, action);
            return true;
        }
        false
    }

    fn request(&mut self, action: Action) {
        if let Some(c) = &mut self.client {
            let revision = self.draft.as_ref().map_or(0, |d| d.revision);
            let json = serde_json::to_string(&(revision, action)).unwrap();
            c.chat_to(vec![HOST_PID], Chat::Lobby(format!("{PREFIX}{json}")));
        } else {
            self.apply_draft(self.me, action);
        }
    }

    // Use the standard slot request so legacy clients can set their own handicap too.
    pub(super) fn draft_handicap(&mut self, pid: u8, percent: u8) {
        if self.counting_down() || !(50..=100).contains(&percent) || !percent.is_multiple_of(10) {
            return;
        }
        if let Some(client) = &mut self.client {
            client.chat(Chat::Handicap(percent));
            return;
        }
        let Some(slot) = self.setup.slot_of(pid) else { return };
        if slot.handicap == ((100 - percent) / 10) as usize {
            return;
        }
        self.choice(pid, Chat::Handicap(percent));
        if let Some(d) = self.draft.as_mut() {
            if d.review {
                d.reset(true);
            } else {
                d.votes.retain(|&p| p != pid);
            }
        }
        self.send_setup();
        self.send_draft();
    }

    fn apply_draft(&mut self, pid: u8, action: Action) {
        if self.counting_down() {
            return;
        }
        let Some(h) = self.host.as_mut() else { return };
        if !matches!(action, Action::Hello) && !h.slots.slots.iter().any(|s| s.pid == pid && s.download == 100) {
            return;
        }
        if let Action::Communism(on) = action {
            if self.communism() != on {
                self.set_communism(on);
                self.tell_communism(&self.others());
                let d = self.draft.as_mut().unwrap();
                d.reset(d.review);
                self.send_draft();
            }
            return;
        }
        let d = self.draft.as_mut().unwrap();
        let revision = d.revision;
        let start = d.apply(&mut self.setup, pid, action);
        if revision != d.revision {
            let text = if d.review {
                "Review positions. /move N to move or swap, /veto to bid again, /continue to accept."
            } else {
                "Vetoed. Edit your bids and choose Ready again."
            };
            self.chat.push(text.into());
            let to = self.others();
            self.host.as_mut().unwrap().chat(&to, Chat::Lobby(text.into()));
            self.send_setup();
        }
        self.send_draft();
        if start {
            self.start_draft();
        }
    }

    /// Starts the game if everyone has accepted the positions, or says why not.
    pub(super) fn start_draft(&mut self) {
        if let Some(error) = self.begin_start() {
            self.chat.extend(error.split("|n").map(String::from));
        }
    }

    pub(super) fn draft_approved(&self) -> bool {
        self.draft.as_ref().is_none_or(|d| d.review && self.people().iter().all(|p| d.votes.contains(&p.0)))
    }

    pub(super) fn draft_command(&mut self, text: &str) -> bool {
        if let Some(action) = command(text, self.communism()) {
            self.request(action);
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rank_maximal_with_partial_and_empty_ballots() {
        // Giving 0 to the first bidder would cost the second choice.
        assert_eq!(
            assign(&[0, 1, 2], &[&[0, 1], &[0], &[]], |n| {
                assert_eq!(n, 1);
                0
            }),
            [1, 0, 2]
        );
        let outcomes: std::collections::HashSet<_> = (0..6)
            .map(|k| {
                assign(&[1, 4, 5], &[&[], &[]], |n| {
                    assert_eq!(n, 6);
                    k
                })
            })
            .collect();
        assert_eq!(outcomes.len(), 6);
        for k in 0..2 {
            assert_eq!(
                assign(&[0, 1], &[&[0, 1], &[0, 1]], |n| {
                    assert_eq!(n, 2);
                    k
                })[0],
                k as usize
            );
        }
        let all = assign(&(0..12).collect::<Vec<_>>(), &[&[] as &[usize]; 12], |n| {
            assert_eq!(n, 479001600);
            n - 1
        });
        assert_eq!(all, (0..12).rev().collect::<Vec<_>>());
    }

    #[test]
    fn only_humans_bid_and_only_unanimous_review_can_start() {
        let mut setup = Setup::default();
        for (i, holder) in [Holder::Human(1), Holder::Human(2), Holder::Open, Holder::Computer(1), Holder::Open].into_iter().enumerate() {
            setup.slots.push(NetSlot {
                player: i as u8,
                holder,
                name: format!("p{i}"),
                race: 1,
                team: if i == 4 { OBSERVERS } else { 0 },
                color: i as i32,
                handicap: 0,
                locked: i == 3,
            });
        }
        let mut d = Draft::default();
        d.apply(&mut setup, 1, Action::Bid(vec![2, 2]));
        d.apply(&mut setup, 1, Action::Toggle(3));
        d.apply(&mut setup, 1, Action::Toggle(4));
        assert!(d.ballot(1).is_empty());
        d.apply(&mut setup, 1, Action::Ready);
        d.apply(&mut setup, 1, Action::Toggle(2));
        assert!(d.votes.is_empty());
        d.apply(&mut setup, 2, Action::Ready);
        assert!(!d.review);
        assert!(!d.apply(&mut setup, 1, Action::Ready));
        assert!(d.review && d.votes.is_empty());
        assert_eq!(setup.slot_of(1).unwrap().player, 2);
        assert!(!d.apply(&mut setup, 1, Action::Continue));
        d.apply(&mut setup, 2, Action::Move(2));
        assert_eq!(setup.slot_of(2).unwrap().name, "p1");
        assert!(d.votes.is_empty());
        d.apply(&mut setup, 1, Action::Veto);
        assert!(!d.review);
        assert_eq!(d.ballot(1), [2]);
        assert!(!d.apply(&mut setup, 1, Action::Continue));
        d.apply(&mut setup, 1, Action::Ready);
        d.apply(&mut setup, 2, Action::Ready);
        assert!(!d.apply(&mut setup, 2, Action::Continue));
        assert!(d.apply(&mut setup, 1, Action::Continue));
        assert_eq!(setup.slots[3].holder, Holder::Computer(1));
    }

    #[test]
    fn departing_players_lose_their_ballot_and_membership() {
        let mut lan = Lan::new(Path::new("."), "Alice".into(), Default::default());
        lan.draft = Some(Draft {
            revision: 4,
            review: true,
            votes: vec![1, 2],
            ranks: BTreeMap::from([(1, vec![3]), (2, vec![4])]),
            clients: vec![2],
            ..Default::default()
        });
        lan.roster_change(2, false);
        let d = lan.draft.unwrap();
        assert!(!d.review);
        assert!(d.clients.is_empty() && d.votes.is_empty());
        assert_eq!(d.revision, 5);
        assert_eq!(d.ballot(1), [3]);
        assert_eq!(d.bidder_masks()[4], 0);
        assert!(d.ballot(2).is_empty());
    }

    #[test]
    fn a_join_leaves_the_others_ready() {
        let none = crate::gamecheck::Fingerprint::default();
        let (mut host, player) = crate::lan::tests::lobby(none.clone(), Some(none));
        let guest = host.others()[0];
        // While bidding: who was ready stays so, who was not stays not.
        host.draft = Some(Draft { revision: 4, votes: vec![HOST_PID], ..Default::default() });
        host.roster_change(9, true);
        let d = host.draft.as_mut().unwrap();
        assert_eq!((d.revision, d.review, &d.votes), (4, false, &vec![HOST_PID]));
        // During review: bidding again, with everyone but the newcomer ready.
        d.reset(true);
        let revision = d.revision;
        host.roster_change(9, true);
        let d = host.draft.as_ref().unwrap();
        assert!(!d.review && d.revision != revision);
        assert_eq!(d.votes, [HOST_PID, guest]);
        // A newcomer given a number that was ready is not.
        host.roster_change(guest, true);
        assert_eq!(host.draft.as_ref().unwrap().votes, [HOST_PID]);
        drop(host);
        drop(player);
    }

    #[test]
    fn a_refused_draft_starts_once_the_host_ignores_the_check() {
        let print = crate::gamecheck::Fingerprint { tables: 1, ..Default::default() };
        let (mut host, player) = crate::lan::tests::lobby(print.clone(), Some(crate::gamecheck::Fingerprint { tables: 2, ..print }));
        let votes = host.people().iter().map(|p| p.0).collect();
        host.draft = Some(Draft { review: true, votes, ..Default::default() });
        host.start_draft();
        assert!(!host.counting_down());
        assert!(host.chat.iter().any(|l| l == "Type /ignorecheck to start anyway."), "{:?}", host.chat);
        host.say("/ignorecheck");
        assert!(host.counting_down());
        drop(host);
        drop(player);
    }

    #[test]
    #[ignore = "set MAFA_MAP to a local Mafarazzo TD map"]
    fn loopback_lobby() {
        join_lobby(false);
        join_lobby(true);
    }

    fn join_lobby(ranked: bool) {
        let map = PathBuf::from(std::env::var_os("MAFA_MAP").unwrap());
        let dir = map.parent().unwrap();
        let mut host = Lan::new(dir, "Alice".into(), Default::default());
        host.port = 0;
        host.host_game(&map, &crate::skirmish::summarize_path(&map).unwrap(), "Lobby", true, 2, 0x648, &w3_mpq::Chain::new()).unwrap();
        assert!(host.drafting());
        if !ranked {
            // Simulate a pre-ballot host. It knows only ordinary lobby messages.
            host.draft = None;
        }
        let info = &host.host.as_ref().unwrap().info;
        let mut guest = Lan::new(dir, "Bob".into(), Default::default());
        guest.client = Some(Box::new(Client::join("127.0.0.1:0".parse().unwrap(), info, "Bob", 0).unwrap()));
        guest.joined = Some(info.clone());
        guest.setup.flags = host.setup.flags;
        guest.setup.speed = host.setup.speed;
        let db = FrameDb::default();
        let pump = |h: &mut Lan, c: &mut Lan, done: fn(&Lan, &Lan) -> bool| {
            let now = Instant::now();
            while !done(h, c) {
                h.host_update(&db);
                c.client_update(&db);
                assert!(now.elapsed() < Duration::from_secs(5), "host {:?}, guest {:?}", h.chat, c.chat);
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        let summary = crate::skirmish::summarize_path(&map).unwrap();
        if !ranked {
            pump(&mut host, &mut guest, |_, c| c.local_map.is_some() && c.setup.slot_of(c.me).is_some());
            assert!(guest.map_lobby() && !guest.drafting());
            let mut draws = Vec::new();
            guest.draw_draft(&db, Some(&summary), (0., 0.), &mut draws);
            assert!(draws.iter().any(|d| matches!(d,Draw::Text{text,..} if text.contains("Standard host"))));
            assert!(!draws.iter().any(|d| matches!(d,Draw::Text{text,..} if text=="Ready")));
            // Click the upper-left lane, player eight.
            guest.draft_click(&db, Some(&summary), 0.41, 0.36);
            pump(&mut host, &mut guest, |_, c| c.setup.slot_of(c.me).is_some_and(|s| s.player == 7));
            assert_eq!(guest.setup.slots, host.setup.slots);
            host.leave();
            return;
        }
        pump(&mut host, &mut guest, |_, c| c.drafting() && c.local_map.is_some());
        guest.draft_click(&db, Some(&summary), 0.1, 0.5);
        pump(&mut host, &mut guest, |h, c| {
            h.communism() && c.communism() && h.draft.as_ref().unwrap().revision == c.draft.as_ref().unwrap().revision
        });
        // A guest can change sharing. Both the lobby and the recorded stat must agree.
        assert_eq!(guest.joined.as_ref().unwrap().stat.settings, host.host.as_ref().unwrap().info.stat.settings);
        // Open the guest's own percentage menu and choose 70%.
        guest.draft_click(&db, Some(&summary), 0.16, 0.455);
        assert!(guest.handicap_open);
        guest.draft_click(&db, Some(&summary), 0.16, 0.370);
        pump(&mut host, &mut guest, |_, c| c.setup.slot_of(c.me).unwrap().handicap == 3);
        host.say("/bid 4");
        guest.say("/bid 7 4");
        pump(&mut host, &mut guest, |_, c| c.draft.as_ref().unwrap().bidders.is_some_and(|m| m[3] == 0b110));
        let view = guest.draft.as_ref().unwrap();
        assert_eq!(view.bidders.unwrap()[6], 1 << guest.me);
        assert!(view.ballot(HOST_PID).is_empty());
        let mut draws = Vec::new();
        guest.draw_draft(&db, Some(&summary), (0.362, 0.225), &mut draws);
        for name in ["Alice", "Bob (you)", "2 bidders"] {
            assert!(draws.iter().any(|d| matches!(d, Draw::Text { text, .. } if text == name)), "{name}");
        }
        host.say("/bid");
        pump(&mut host, &mut guest, |_, c| c.draft.as_ref().unwrap().bidders.unwrap()[3] == 1 << c.me);
        host.say("/bid 4");
        guest.say("/ready");
        host.say("/ready");
        pump(&mut host, &mut guest, |_, c| c.draft.as_ref().unwrap().review);
        assert_eq!(guest.setup.slot_of(1).unwrap().player, 3);
        assert_eq!(guest.setup.slot_of(2).unwrap().player, 6);
        assert_eq!(guest.setup.slot_of(2).unwrap().handicap, 3);
        assert!(guest.draft.as_ref().unwrap().ballot(1).is_empty());
        assert!(!host.counting_down());
        host.say("/continue");
        let old = guest.draft.as_ref().unwrap().revision;
        guest.say("/move 4");
        pump(&mut host, &mut guest, |_, c| c.setup.slot_of(2).unwrap().player == 3 && c.draft.as_ref().unwrap().votes.is_empty());
        assert_eq!(host.setup.slots, guest.setup.slots);
        assert_eq!(host.setup.slot_of(2).unwrap().handicap, 3);
        assert_eq!(host.setup.slot_of(1).unwrap().handicap, 0);
        assert!(host.draft_message(guest.me, &format!("{PREFIX}[{old},\"Continue\"]")));
        assert!(host.draft.as_ref().unwrap().votes.is_empty());
        assert!(host.host.as_ref().unwrap().slots.slots.iter().filter(|s| s.pid != 0).all(|s| s.download == 100));
        guest.say("/veto");
        pump(&mut host, &mut guest, |_, c| !c.draft.as_ref().unwrap().review);
        host.say("/ready");
        guest.say("/ready");
        pump(&mut host, &mut guest, |_, c| c.draft.as_ref().unwrap().review);
        guest.say("/continue");
        pump(&mut host, &mut guest, |h, _| h.draft.as_ref().unwrap().votes.len() == 1);
        assert!(!host.counting_down());
        host.say("/continue");
        pump(&mut host, &mut guest, |h, c| h.counting_down() && c.counting_down());
        let Some(Event::Start(_, _, mut role, _, flags)) = host.tick_countdown(&db, 6.) else { panic!("missing game start") };
        assert_ne!(flags & w3_game::communism::COMMUNISM, 0);
        // A leave sent right behind CountdownEnd belongs to the game, even when both
        // packets were read by the lobby's last poll.
        if let net::Link::Host(h) = &mut role.link {
            h.broadcast(&w3_net::Packet::PlayerLeft { pid: HOST_PID, reason: leave::LOST });
        }
        drop(role);
        std::thread::sleep(Duration::from_millis(15));
        let now = Instant::now();
        loop {
            if let Some(Event::Start(_, _, mut role, _, client_flags)) = guest.client_update(&db) {
                assert_eq!(flags, client_flags);
                let net::Link::Client(c) = &mut role.link else { panic!("missing client") };
                assert!(c.poll().contains(&client::Event::PlayerLeft { pid: HOST_PID, reason: leave::LOST }));
                break;
            }
            assert!(now.elapsed() < Duration::from_secs(2));
        }
        crate::tddash::close_lobby();
    }
}
