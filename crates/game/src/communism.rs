//! Communism mode (rustcraft3's own, a lobby's flag `COMMUNISM`): the human players'
//! income is divided evenly among them.  Each player's gold and lumber stay their own:
//! what one has, only they spend, and what they are given back is theirs.
//!
//! Income is what the engine pays for play (bounties, gathering, Pillage, Transmute,
//! coins and lumber bundles: `World::earn`) and what a script gives by Blizzard.j's
//! adjustment (AdjustPlayerStateBJ: `World::script_income`).  Not income, and so the
//! player's own: refunds, items sold, resources another player sends, cheats, what a
//! script sets (SetPlayerStateBJ, or the native outright: the map's starting gold, and
//! its 1000 lumber for each player each level), and what a script gives a player in
//! answer to an event of a unit of theirs (Mafarazzo TD's towers sold).
//!
//! One who leaves gives what they hold to the others (`World::divide_account`), who
//! share what their units earn from then on; what a script gives them stays theirs, so
//! a level's bonus is to each who plays what it was.
//!
//! Whoever earns holds the income until it is divided (`World::divide_income`), after
//! every command carried out and every step of the game, so a script reads back what it
//! gave.  It runs in the simulation, so every computer of a game, and its replay,
//! divides alike.

use crate::types::{map_control, player_state, slot_state};
use crate::world::World;
use w3_jass::Vm;

/// The lobby's settings flag for the mode: above the original's (whose highest,
/// referees, is 0x400000) and within the 24 bits its settings word carries.
pub const COMMUNISM: u32 = 0x800000;

/// The resources divided, in the order `World::income` keeps them.
pub const DIVIDED: [i32; 2] = [player_state::RESOURCE_GOLD, player_state::RESOURCE_LUMBER];

/// Color of another player's income popup in communism mode (neutral grey; own kills
/// keep the engine's gold Bounty color).
pub const OTHER_INCOME_COLOR: [u8; 3] = [180, 180, 180];

/// Formats one player's share of `amount` divided among `n` players: whole numbers as
/// `+N`, fractions rounded to cents as `+N.CC`.
pub fn format_share(amount: i32, n: i32) -> String {
    let n = n.max(1) as i64;
    let cents = (amount as i64 * 100 + n / 2) / n;
    if cents % 100 == 0 {
        format!("+{}", cents / 100)
    } else {
        format!("+{}.{:02}", cents / 100, cents % 100)
    }
}

impl World {
    /// Floating income text (`+N`, or `+N.CC` when fractional in communism mode) that
    /// the local player sees when `earner` earns `amount`, and whether it was earned by
    /// another player (shown grey).
    pub fn income_popup(&self, earner: u8, amount: i32) -> Option<(String, bool)> {
        if self.communism {
            let members = self.income_members();
            if !members.is_empty() && (members.contains(&earner) || self.has_left(earner)) {
                return members.contains(&self.local_player).then(|| (format_share(amount, members.len() as i32), earner != self.local_player));
            }
        }
        (earner == self.local_player).then(|| (format!("+{amount}"), false))
    }

    /// The players who share income: the human players playing.
    fn income_members(&self) -> Vec<u8> {
        (0..self.players.len().min(crate::types::PLAYER_COUNT) as u8).filter(|&p| self.players[p as usize].controller == map_control::USER && self.players[p as usize].slot_state == slot_state::PLAYING).collect()
    }

    /// Whether a player is a human who left.
    fn has_left(&self, player: u8) -> bool {
        self.players.get(player as usize).is_some_and(|p| p.controller == map_control::USER && p.slot_state == slot_state::LEFT)
    }

    /// Pays a player gold and lumber as income.
    pub fn earn(&mut self, player: u8, gold: i32, lumber: i32) {
        let Some(p) = self.players.get_mut(player as usize) else { return };
        for (state, amount) in DIVIDED.into_iter().zip([gold, lumber]) {
            *p.state.entry(state).or_insert(0) += amount;
        }
        self.note_income(player, [gold, lumber]);
    }

    /// Counts as income what a player was paid, to be divided.
    fn note_income(&mut self, player: u8, amounts: [i32; 2]) {
        if self.communism && amounts.iter().any(|&a| a > 0) {
            let income = self.income.entry(player).or_default();
            for (i, a) in income.iter_mut().zip(amounts) {
                *i += a.max(0);
            }
        }
    }

    /// A script is about to set a player's state to `value`: a gain is income if
    /// Blizzard.j's adjustment makes it (not its setting, which adjusts by the setting
    /// less what is held), unless it answers an event of the player's own unit.
    pub fn script_income(&mut self, vm: &Vm, player: u8, state: i32, value: i32) {
        let Some(k) = DIVIDED.iter().position(|&s| s == state).filter(|_| self.communism) else { return };
        if !vm.called_by(0, "AdjustPlayerStateSimpleBJ") || vm.called_by(2, "SetPlayerStateBJ") {
            return;
        }
        if self.unit(self.ctx.unit).is_some_and(|u| u.owner == player) || self.has_left(player) {
            return;
        }
        let mut gain = [0; 2];
        gain[k] = value - self.players[player as usize].get_state(state);
        self.note_income(player, gain);
    }

    /// Divides the income since the last division evenly among the human players.  What
    /// does not divide is kept for the next, so no one gains by their place; one who
    /// spent some of theirs meanwhile gives up only what they still hold.  The income of
    /// one who left is divided too; a computer's stays its own.
    pub fn divide_income(&mut self) {
        if self.income.is_empty() {
            return;
        }
        let income = std::mem::take(&mut self.income);
        let members = self.income_members();
        if members.is_empty() {
            return;
        }
        let n = members.len() as i32;
        for (k, &state) in DIVIDED.iter().enumerate() {
            let mut sum = self.income_left[k];
            for (&p, earned) in &income {
                if !members.contains(&p) && !self.has_left(p) {
                    continue;
                }
                let held = self.players[p as usize].state.entry(state).or_insert(0);
                let taken = earned[k].min(*held).max(0);
                *held -= taken;
                sum += taken;
            }
            for &p in &members {
                let held = self.players[p as usize].state.entry(state).or_insert(0);
                *held = (*held + sum / n).min(1_000_000);
            }
            self.income_left[k] = sum % n;
        }
    }

    /// Divides all the gold and lumber of a player who left among those still playing
    /// (if none is, it stays theirs).
    pub fn divide_account(&mut self, player: u8) {
        if !self.communism || !self.has_left(player) {
            return;
        }
        let held = DIVIDED.map(|s| self.players[player as usize].get_state(s));
        self.income.insert(player, held);
        self.divide_income();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    const GOLD: i32 = player_state::RESOURCE_GOLD;
    const LUMBER: i32 = player_state::RESOURCE_LUMBER;

    fn world(humans: &[usize]) -> World {
        let mut w = World::new(Arc::new(w3_mpq::Chain::new()), crate::objects::ObjectDb::default());
        for &p in humans {
            w.players[p].controller = map_control::USER;
            w.players[p].slot_state = slot_state::PLAYING;
        }
        w.communism = true;
        w
    }

    fn put(w: &mut World, p: usize, s: i32, v: i32) {
        w.players[p].state.insert(s, v);
    }

    fn get<const N: usize>(w: &World, players: [usize; N], s: i32) -> [i32; N] {
        players.map(|p| w.players[p].get_state(s))
    }

    #[test]
    fn income_is_divided_and_what_each_holds_is_their_own() {
        let mut w = world(&[0, 1, 2]);
        for (p, g) in [(0, 50), (1, 100), (2, 0), (11, 999)] {
            put(&mut w, p, GOLD, g);
        }
        w.divide_income();
        assert_eq!(get(&w, [0, 1, 2, 11], GOLD), [50, 100, 0, 999]);
        // A bounty of 30 gold and 6 lumber to one is 10 and 2 to each; a computer's its own.
        w.earn(2, 30, 6);
        w.earn(11, 1, 0);
        w.divide_income();
        assert_eq!(get(&w, [0, 1, 2, 11], GOLD), [60, 110, 10, 1000]);
        assert_eq!(get(&w, [0, 1, 2], LUMBER), [2, 2, 2]);
        // One's spending, and a refund, touch no one else's.
        put(&mut w, 1, GOLD, 40);
        w.divide_income();
        assert_eq!(get(&w, [0, 1, 2], GOLD), [60, 40, 10]);
    }

    #[test]
    fn one_who_leaves_gives_the_others_their_account_and_income() {
        let mut w = world(&[0, 1, 2]);
        put(&mut w, 2, GOLD, 100);
        put(&mut w, 2, LUMBER, 40);
        w.players[2].slot_state = slot_state::LEFT;
        w.divide_account(2);
        assert_eq!(get(&w, [0, 1, 2], GOLD), [50, 50, 0]);
        assert_eq!(get(&w, [0, 1, 2], LUMBER), [20, 20, 0]);
        // Their towers' bounties go to the others, whose own are divided without them.
        w.earn(2, 10, 0);
        w.earn(0, 4, 0);
        w.divide_income();
        assert_eq!(get(&w, [0, 1, 2], GOLD), [57, 57, 0]);
        // A level's bonus to each is what it was: theirs is not the others'.
        run_script(
            &mut w,
            "call AdjustPlayerStateBJ(100, Player(0), ConvertPlayerState(1))\n\
             call AdjustPlayerStateBJ(100, Player(1), ConvertPlayerState(1))\n\
             call AdjustPlayerStateBJ(100, Player(2), ConvertPlayerState(1))",
        );
        assert_eq!(get(&w, [0, 1, 2], GOLD), [157, 157, 100]);
        // The last to leave keeps what they hold.
        for p in [0, 1] {
            w.players[p].slot_state = slot_state::LEFT;
            w.divide_account(p as u8);
        }
        assert_eq!(get(&w, [0, 1], GOLD), [0, 314]);
    }

    #[test]
    fn without_the_mode_one_who_leaves_keeps_their_account() {
        let mut w = world(&[0, 1]);
        w.communism = false;
        put(&mut w, 1, GOLD, 100);
        w.players[1].slot_state = slot_state::LEFT;
        w.divide_account(1);
        assert_eq!(get(&w, [0, 1], GOLD), [0, 100]);
    }

    #[test]
    fn what_does_not_divide_waits_for_the_next_income() {
        let mut w = world(&[0, 1, 2]);
        w.earn(0, 2, 0);
        w.divide_income();
        assert_eq!(get(&w, [0, 1, 2], GOLD), [0, 0, 0]);
        w.earn(1, 2, 0);
        w.divide_income();
        assert_eq!(get(&w, [0, 1, 2], GOLD), [1, 1, 1]);
        assert_eq!(w.income_left, [1, 0]);
    }

    #[test]
    fn income_already_spent_is_not_taken_back() {
        let mut w = world(&[0, 1]);
        w.earn(0, 100, 0);
        put(&mut w, 0, GOLD, 40);
        w.divide_income();
        assert_eq!(get(&w, [0, 1], GOLD), [20, 20]);
    }

    #[test]
    fn without_the_mode_income_is_each_ones_own() {
        let mut w = world(&[0, 1]);
        w.communism = false;
        w.earn(0, 10, 0);
        w.divide_income();
        assert_eq!(get(&w, [0, 1], GOLD), [10, 0]);
    }

    /// Runs a script's `test` with Blizzard.j's own functions for resources.
    fn run_script(w: &mut World, body: &str) {
        let src = format!(
            "type handle_ extends handle\ntype player extends handle\ntype playerstate extends handle\n\
             constant native Player takes integer n returns player\n\
             constant native ConvertPlayerState takes integer i returns playerstate\n\
             constant native GetPlayerState takes player p, playerstate s returns integer\n\
             native SetPlayerState takes player p, playerstate s, integer v returns nothing\n\
             function AdjustPlayerStateSimpleBJ takes player p, playerstate s, integer d returns nothing\n\
             call SetPlayerState(p, s, GetPlayerState(p, s) + d)\nendfunction\n\
             function AdjustPlayerStateBJ takes integer d, player p, playerstate s returns nothing\n\
             call AdjustPlayerStateSimpleBJ(p, s, d)\nendfunction\n\
             function SetPlayerStateBJ takes player p, playerstate s, integer v returns nothing\n\
             local integer old = GetPlayerState(p, s)\n\
             call AdjustPlayerStateBJ(v - old, p, s)\nendfunction\n\
             function test takes nothing returns nothing\n{body}\nendfunction\n"
        );
        let module = w3_jass::compile([("test.j", &*src)]).unwrap();
        let f = module.function_index["test"];
        let mut vm = Vm::new(module);
        w.bind_natives(&vm);
        let end = vm.call(w, f, &[]);
        assert!(matches!(end, w3_jass::Outcome::Finished(_)), "{end:?}");
        w.divide_income();
    }

    #[test]
    fn a_scripts_adjustments_are_income_and_its_settings_are_not() {
        let mut w = world(&[0, 1]);
        put(&mut w, 0, LUMBER, 400);
        put(&mut w, 1, LUMBER, 900);
        // The map's start and level end: each set 50 gold and 1000 lumber, and the first
        // player given 100 more.
        run_script(
            &mut w,
            "call SetPlayerStateBJ(Player(0), ConvertPlayerState(1), 50)\n\
             call SetPlayerStateBJ(Player(1), ConvertPlayerState(1), 50)\n\
             call SetPlayerStateBJ(Player(0), ConvertPlayerState(2), 1000)\n\
             call SetPlayerStateBJ(Player(1), ConvertPlayerState(2), 1000)\n\
             call AdjustPlayerStateBJ(100, Player(0), ConvertPlayerState(1))",
        );
        assert_eq!(get(&w, [0, 1], GOLD), [100, 100]);
        assert_eq!(get(&w, [0, 1], LUMBER), [1000, 1000]);
        // A charge is the player's own, as is a native setting.
        run_script(&mut w, "call AdjustPlayerStateBJ(-30, Player(0), ConvertPlayerState(1))\ncall SetPlayerState(Player(1), ConvertPlayerState(1), 500)");
        assert_eq!(get(&w, [0, 1], GOLD), [70, 500]);
    }

    #[test]
    fn a_tower_sold_pays_its_owner_alone() {
        let mut w = world(&[0, 1]);
        let id = crate::objects::id_from_str("ht00");
        w.objects.units.objects.insert(id, crate::objects::Object { id, ..Default::default() });
        w.ctx.unit = crate::natives::units::create_unit(&mut w, 0, id, 0.0, 0.0, 0.0);
        run_script(&mut w, "call AdjustPlayerStateBJ(80, Player(0), ConvertPlayerState(1))");
        assert_eq!(get(&w, [0, 1], GOLD), [80, 0]);
        // Another's unit (a runner killed) pays income.
        run_script(&mut w, "call AdjustPlayerStateBJ(80, Player(1), ConvertPlayerState(1))");
        assert_eq!(get(&w, [0, 1], GOLD), [120, 40]);
    }

    #[test]
    fn shares_format_whole_numbers_and_cents() {
        assert_eq!(format_share(3, 1), "+3");
        assert_eq!(format_share(4, 2), "+2");
        assert_eq!(format_share(3, 2), "+1.50");
        assert_eq!(format_share(1, 2), "+0.50");
        assert_eq!(format_share(1, 3), "+0.33");
        assert_eq!(format_share(2, 3), "+0.67");
        assert_eq!(format_share(3, 3), "+1");
        assert_eq!(format_share(5, 3), "+1.67");
        assert_eq!(format_share(1, 4), "+0.25");
        assert_eq!(format_share(1, 8), "+0.13");
    }

    #[test]
    fn bounty_popups_show_each_players_share_gold_for_own_grey_for_others() {
        let mut w = world(&[0, 1, 2]);
        w.local_player = 0;
        w.misc.sections.entry("misc".into()).or_default().insert("bountytextcolor".into(), "255,255,220,0".into());
        let gold_color = [255, 220, 0, 255];
        let grey_color = [OTHER_INCOME_COLOR[0], OTHER_INCOME_COLOR[1], OTHER_INCOME_COLOR[2], 255];

        let tower = crate::objects::id_from_str("ht00");
        w.objects.units.objects.insert(tower, crate::objects::Object { id: tower, ..Default::default() });
        let creep = crate::objects::id_from_str("n000");
        let mut creep_obj = crate::objects::Object { id: creep, ..Default::default() };
        creep_obj.fields.insert("bountyplus".into(), "1".into());
        w.objects.units.objects.insert(creep, creep_obj);
        w.players[11].state.insert(player_state::GIVES_BOUNTY, 1);

        let k0 = crate::natives::units::create_unit(&mut w, 0, tower, 0.0, 0.0, 0.0);
        let k1 = crate::natives::units::create_unit(&mut w, 1, tower, 0.0, 0.0, 0.0);
        let k2 = crate::natives::units::create_unit(&mut w, 2, tower, 0.0, 0.0, 0.0);
        let comp = crate::natives::units::create_unit(&mut w, 10, tower, 0.0, 0.0, 0.0);
        let v = crate::natives::units::create_unit(&mut w, 11, creep, 10.0, 20.0, 0.0);

        // Own kill of a 1-gold creep with 3 players: gold "+0.33".
        w.grant_bounty(v, k0);
        assert_eq!(w.local_text_tags.len(), 1);
        assert_eq!(w.local_text_tags[0].text, "+0.33");
        assert_eq!(w.local_text_tags[0].color, gold_color);

        // Another user's kill of a 3-gold creep with 3 players: grey "+1".
        w.local_text_tags.clear();
        w.objects.units.objects.get_mut(&creep).unwrap().fields.insert("bountyplus".into(), "3".into());
        w.grant_bounty(v, k1);
        assert_eq!(w.local_text_tags.len(), 1);
        assert_eq!(w.local_text_tags[0].text, "+1");
        assert_eq!(w.local_text_tags[0].color, grey_color);

        // Player 2 leaves: their tower's kill of a 3-gold creep splits among 2 -> grey "+1.50".
        w.local_text_tags.clear();
        w.players[2].slot_state = slot_state::LEFT;
        w.grant_bounty(v, k2);
        assert_eq!(w.local_text_tags.len(), 1);
        assert_eq!(w.local_text_tags[0].text, "+1.50");
        assert_eq!(w.local_text_tags[0].color, grey_color);

        // Gathering popups follow the same rule (gold for own, grey for others).
        w.local_text_tags.clear();
        w.misc.sections.entry("misc".into()).or_default().insert("goldtextcolor".into(), "255,255,220,0".into());
        w.gather(0, k0, 10, 0, 0.0);
        w.gather(1, k1, 5, 0, 0.0);
        assert_eq!(w.local_text_tags.len(), 2);
        assert_eq!((w.local_text_tags[0].text.as_str(), w.local_text_tags[0].color), ("+5", gold_color));
        assert_eq!((w.local_text_tags[1].text.as_str(), w.local_text_tags[1].color), ("+2.50", grey_color));

        // A computer's kill is not shared, so humans see no popup.
        w.local_text_tags.clear();
        w.grant_bounty(v, comp);
        assert!(w.local_text_tags.is_empty());

        // Without communism mode, only own kills show the full bounty in gold.
        w.communism = false;
        w.grant_bounty(v, k1);
        assert!(w.local_text_tags.is_empty());
        w.grant_bounty(v, k0);
        assert_eq!(w.local_text_tags.len(), 1);
        assert_eq!(w.local_text_tags[0].text, "+3");
        assert_eq!(w.local_text_tags[0].color, gold_color);
    }
}
