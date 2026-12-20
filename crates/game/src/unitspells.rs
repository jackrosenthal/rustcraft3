//! Unit spells, each from its AbilityData fields (named as in AbilityMetaData): Raise
//! Dead, Curse, Faerie Fire, Dispel and Abolish Magic, Devour Magic, Purge, Lightning
//! Shield, Polymorph, Invisibility, Cripple, Unholy Frenzy, Anti-magic Shell, Possession,
//! Cyclone, Roar, Rejuvenation, Taunt, Berserk, Absorb Mana, and Ancestral Spirit.

use w3_jass::Vm;

use crate::objects::{Id, id_from_str};
use crate::types::*;
use crate::world::World;
use crate::codes;

impl World {
    fn level_str(&self, a: Id, field: &str, lvl: u32) -> String {
        self.objects.abilities.get(a).map(|o| o.level_str(field, lvl)).unwrap_or_default().trim().to_string()
    }

    pub(crate) fn first_buff(&self, a: Id, lvl: u32) -> Id {
        let listed = self.level_str(a, "BuffID", lvl);
        let first = listed.split(',').next().unwrap_or("").trim();
        if first.is_empty() || first == "_" {
            return crate::ability::default_buff(&self.ability_code(a)).map_or([0; 4], id_from_str);
        }
        id_from_str(first)
    }

    /// Whether a unit was summoned (it has a timed life or the Summoned classification).
    pub fn is_summoned(&self, h: u32) -> bool {
        self.unit(h).is_some_and(|u| u.timed_life.is_some() || self.objects.units.get(u.type_id).is_some_and(|o| o.str("type").to_ascii_lowercase().contains("summoned")))
    }

    /// Removes the buffs a dispel takes (FUN_6f48eb10): magic ones, helpful and harmful,
    /// or when `smart` the harmful ones from an ally of the caster and the helpful ones
    /// from an enemy (FUN_6f54c890's remove-positive and remove-negative).  Summoned
    /// units take `summon_damage`.
    pub(crate) fn dispel_pub(&mut self, vm: &mut Vm, caster: u32, target: u32, summon_damage: f32, smart: bool) -> usize {
        self.dispel(vm, caster, target, summon_damage, smart)
    }

    fn dispel(&mut self, vm: &mut Vm, caster: u32, target: u32, summon_damage: f32, smart: bool) -> usize {
        let Some(owner) = self.unit(caster).map(|u| u.owner) else { return 0 };
        let Some(tu) = self.unit(target) else { return 0 };
        let friend = crate::natives::players::is_ally(self, owner, tu.owner);
        let towner = tu.owner;
        let removable: Vec<bool> = tu
            .buffs
            .iter()
            .map(|b| {
                // Magic buffs, neither auras nor timed lives (FUN_6f54c890).
                let f = crate::bufftable::Filter { positive: !smart || !friend, negative: !smart || friend, magic: true, ..Default::default() };
                self.buff_removable(b, towner, f)
            })
            .collect();
        let mut gone = Vec::new();
        let u = self.unit_mut(target).unwrap();
        let mut k = 0;
        u.buffs.retain(|b| {
            let r = removable[k];
            k += 1;
            if r {
                gone.push(b.effect);
            }
            !r
        });
        let n = gone.len();
        for e in gone {
            if let Some(Obj::Effect(x)) = self.handles.get_mut(e) {
                x.destroyed = true;
            }
        }
        if summon_damage > 0.0 && !friend && self.is_summoned(target) {
            self.spell_damage(vm, caster, target, summon_damage);
        }
        n
    }

    pub(crate) fn unit_spell_effect(&mut self, vm: &mut Vm, h: u32, a: Id, lvl: u32, code: &str, target: u32, (x, y): (f32, f32)) -> bool {
        let d = |w: &World, f: &str| w.data(a, f, lvl);
        let owner = self.unit(h).map_or(0, |u| u.owner);
        let buff = self.first_buff(a, lvl);
        let dur = if self.hero_duration(target) { d(self, "HeroDur") } else { d(self, "Dur") };
        let (tx, ty) = self.widget_pos(target).unwrap_or((x, y));
        match code {
            // Raise Dead: DataA units of DataC and DataB of DataD from the nearest corpse,
            // which is used up; they last Dur.
            // Raise Dead: from its corpse (measured: the original refuses the order without
            // a target, and takes it at a corpse), or the nearest within Area.
            codes::ability::RAISE_DEAD => {
                let (cx, cy) = self.unit(h).map(|u| (u.x, u.y)).unwrap_or((x, y));
                let aimed = self.unit(target).filter(|t| t.dead && !t.hidden && self.corpse_ready(t)).map(|_| target);
                let Some(corpse) = aimed.or_else(|| self.corpses_in(cx, cy, d(self, "Area")).first().copied()) else { return true };
                let (px, py) = self.unit(corpse).map(|u| (u.x, u.y)).unwrap();
                crate::natives::units::remove_unit(self, corpse);
                let life = d(self, "Dur") + self.unit(h).map_or(0.0, |u| self.upgrade_ability_bonus(u.owner, u.type_id, codes::upgrade::RAISE_DEAD_DURATION, codes::ability::RAISE_DEAD));
                for (n, t) in [(d(self, "DataA") as i32, self.level_str(a, "DataC", lvl)), (d(self, "DataB") as i32, self.level_str(a, "DataD", lvl))] {
                    if n > 0 && !t.is_empty() {
                        self.summon(h, owner, id_from_str(&t), n, px, py, life);
                    }
                }
            }
            // Curse: the target misses DataA of its attacks.
            codes::ability::CURSE => self.apply_buff(target, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: dur, miss_chance: d(self, "DataA"), ..Default::default() }),
            // Faerie Fire: DataA less armor.
            codes::ability::FAERIE_FIRE => self.apply_buff(target, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: dur, armor: -d(self, "DataA"), ..Default::default() }),
            // Abolish Magic: one target, only its side's harmful buffs or the other side's
            // helpful ones when DataC is set under AbolishMagicDispelSmart (otherwise when
            // autocast), all of them otherwise (CAbilityAutoDispelMagic::vf265).
            codes::ability::ABOLISH_MAGIC => {
                let smart = if self.misc_f32("AbolishMagicDispelSmart", 1.0) != 0.0 {
                    d(self, "DataC") != 0.0
                } else {
                    self.unit(h).is_some_and(|u| u.autocast.contains(&a))
                };
                self.dispel(vm, h, target, d(self, "DataB"), smart);
            }
            // Dispel Magic: every buff on everyone within Area (FUN_6f54c780).
            codes::ability::DISPEL_MAGIC => {
                for t in self.units_in_pub(x, y, d(self, "Area")) {
                    self.dispel(vm, h, t, d(self, "DataB"), false);
                }
            }
            // Devour Magic: dispels within Area; the caster gains DataA life and DataB mana
            // per unit and DataC and DataD per buff.
            codes::ability::DEVOUR_MAGIC => {
                let (mut units, mut buffs) = (0, 0);
                for t in self.units_in_pub(x, y, d(self, "Area")) {
                    let n = self.dispel(vm, h, t, d(self, "DataE"), false);
                    if n > 0 {
                        units += 1;
                        buffs += n;
                    }
                }
                let (life, mana) = (d(self, "DataA") * units as f32 + d(self, "DataC") * buffs as f32, d(self, "DataB") * units as f32 + d(self, "DataD") * buffs as f32);
                if let Some(u) = self.unit_mut(h) {
                    u.life = (u.life + life).min(u.max_life);
                    u.mana = (u.mana + mana).min(u.max_mana);
                }
            }
            // Purge: dispels and stops the target, its speed returning over Dur.
            // The Orb of Lightning's purge (CAbilityLightningPurge) is Purge's.
            codes::ability::PURGE | codes::ability::LIGHTNING_PURGE => {
                self.dispel(vm, h, target, d(self, "DataC"), false);
                self.apply_buff(target, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: dur, move_factor: -1.0, decaying: dur, ..Default::default() });
            }
            // Lightning Shield: DataA damage a second to units within Area of the target.
            codes::ability::LIGHTNING_SHIELD => self.apply_buff(target, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: dur, area_dps: d(self, "DataA"), area: d(self, "Area"), ..Default::default() }),
            // Polymorph: the target becomes a critter (DataB ground, DataC air, DataD
            // amphibious, DataE water) for Dur.
            codes::ability::POLYMORPH => {
                let kind = self.move_kind(target);
                let field = match kind {
                    crate::pathing::Move::Fly => "DataC",
                    crate::pathing::Move::Amphibious => "DataD",
                    crate::pathing::Move::Float => "DataE",
                    _ => "DataB",
                };
                let to = id_from_str(&self.level_str(a, field, lvl));
                // The unit stays what it was, shown as the critter and moving at its
                // speed, unable to attack or cast (measured: a polymorphed footman
                // still reads as a footman with its own life and armor, at speed 100).
                if let Some(speed) = self.objects.units.get(to).map(|o| o.real("spd")) {
                    self.apply_buff(target, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: dur, shown_as: Some(to), move_set: speed, disarm: 3, silence: true, ..Default::default() });
                }
            }
            // Invisibility.
            codes::ability::INVISIBILITY => self.apply_buff(target, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: dur, invisible: true, ..Default::default() }),
            // Cripple: DataA less movement, DataB less attack speed, DataC less damage.
            codes::ability::CRIPPLE => self.apply_buff(target, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: dur, move_factor: -d(self, "DataA"), attack_factor: -d(self, "DataB"), damage_factor: -d(self, "DataC"), ..Default::default() }),
            // Unholy Frenzy: DataA attack speed and DataB damage a second.
            // Its damage strikes once a second, the first at once (measured: a footman
            // frenzied at 0.50 seconds takes 4 at 0.51 and each second after).
            codes::ability::UNHOLY_FRENZY => self.apply_buff(target, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: dur, attack_factor: d(self, "DataA"), dps: d(self, "DataB"), dps_every: 1.0, dps_next: 0.0, ..Default::default() }),
            // Anti-magic Shell: immune to magic.
            codes::ability::ANTI_MAGIC_SHIELD => self.apply_buff(target, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: dur, magic_immune: true, ..Default::default() }),
            // Possession: the target becomes the caster's and the caster is spent.
            codes::ability::POSSESSION => {
                if let Some(u) = self.unit_mut(target) {
                    u.owner = owner;
                    u.action = Action::Idle;
                }
                crate::natives::units::remove_unit(self, h);
            }
            // Cyclone: lifted, helpless and untouchable, for Dur, under the second of its
            // buffs when DataA is set and [Misc] CycloneStasis is not, else the first
            // (CAbilityCyclone::vf265; measured: a footman cycloned by a druid or a Wand
            // of the Wind has Bcy2, not Bcyc).
            codes::ability::CYCLONE => {
                let ids = self.objects.abilities.get(a).map(|o| o.level_str("BuffID", lvl)).unwrap_or_default();
                let second = self.data(a, "DataA", lvl) != 0.0 && self.misc_f32("CycloneStasis", 0.0) == 0.0;
                let id = ids.split(',').nth(if second { 1 } else { 0 }).map(|b| crate::objects::id_from_str(b.trim())).unwrap_or(buff);
                self.apply_buff(target, Buff { id, ability: a, level: lvl, caster: h, remaining: dur, stun: true, invulnerable: true, ..Default::default() })
            }
            // Roar: DataA more damage for allies within Area.
            codes::ability::ROAR => {
                let (cx, cy) = self.unit(h).map(|u| (u.x, u.y)).unwrap_or((x, y));
                for t in self.allies_in_pub(owner, cx, cy, d(self, "Area")) {
                    self.apply_buff(t, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: dur, damage_factor: d(self, "DataA"), armor: d(self, "DataB"), life_regen: d(self, "DataC"), mana_regen: d(self, "DataD"), ..Default::default() });
                }
            }
            // Rejuvenation: DataA life and DataB mana over Dur.
            // Rejuvenation: DataA life over Dur, once a second from a second after
            // (measured: chunks of about 34 at 1.7 seconds after the order, 1.0 after the
            // cast, and each second after), and DataB mana.
            codes::ability::REJUVINATION => {
                let t = dur.max(0.01);
                self.apply_buff(target, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: dur, dps: -d(self, "DataA") / t, dps_every: 1.0, dps_next: 1.0, mana_regen: d(self, "DataB") / t, ethereal_heal: true, ..Default::default() });
            }
            // Taunt: enemies within Area (at most DataC when set) attack the caster.
            codes::ability::TAUNT => {
                let (cx, cy) = self.unit(h).map(|u| (u.x, u.y)).unwrap_or((x, y));
                let max = d(self, "DataC") as usize;
                let mut n = 0;
                for t in self.enemies_in(owner, cx, cy, d(self, "Area")) {
                    if max > 0 && n >= max {
                        break;
                    }
                    if let Some(u) = self.unit_mut(t) {
                        if !u.is_building {
                            u.action = Action::Attack { target: h };
                            n += 1;
                        }
                    }
                }
            }
            // Berserk: DataA movement, DataB attack speed, and DataC more damage taken.
            codes::ability::BESERK => self.apply_buff(h, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: dur, move_factor: d(self, "DataA"), attack_factor: d(self, "DataB"), damage_taken: d(self, "DataC"), ..Default::default() }),
            // Absorb Mana: the caster takes the target's mana (up to DataB) and life (DataA).
            codes::ability::ABSORB_MANA => {
                let (tl, tm) = self.unit(target).map(|u| (u.life, u.mana)).unwrap_or_default();
                let mana = tm.min(d(self, "DataB"));
                let life = tl.min(d(self, "DataA"));
                if let Some(u) = self.unit_mut(target) {
                    u.mana -= mana;
                }
                if let Some(u) = self.unit_mut(h) {
                    u.mana = (u.mana + mana).min(u.max_mana);
                    u.life = (u.life + life).min(u.max_life);
                }
            }
            // Ancestral Spirit: a dead unit of the caster's type rises with DataA of its
            // life and DataB of its mana.
            codes::ability::ANCESTRAL_SPIRIT => {
                let Some(t) = self.unit(target).filter(|t| t.dead).map(|t| t.handle) else { return true };
                let (lf, mf) = (d(self, "DataA"), d(self, "DataB"));
                if let Some(u) = self.unit_mut(t) {
                    u.dead = false;
                    u.extra.decaying = false;
                    u.life = u.max_life * lf;
                    u.mana = u.max_mana * mf;
                    u.action = Action::Idle;
                    crate::sim::set_anim(u, "stand");
                }
            }
            // Sentinel: an owl perches on the tree, DataC above it, seeing DataB around,
            // until the tree falls; the caster keeps at most DataD.
            codes::ability::SENTINEL | codes::ability::SENTINEL_NO_RESEARCH => {
                if !self.is_tree_pub(target) {
                    return true;
                }
                let (px, py) = self.widget_pos(target).unwrap_or((x, y));
                let z = self.ground_z(px, py) + d(self, "DataC");
                let model = self.profile_art(a, "Missileart");
                let e = self.handles.insert_unseen(Obj::Effect(Effect { model, x: px, y: py, z, target: None, destroyed: false, facing: 0.0 }));
                let max = d(self, "DataD").max(1.0) as usize;
                let mine: Vec<usize> = self.sentinels.iter().enumerate().filter(|(_, s)| s.caster == h).map(|(i, _)| i).collect();
                if mine.len() >= max {
                    let old = self.sentinels.remove(mine[0]);
                    if let Some(Obj::Effect(x)) = self.handles.get_mut(old.effect) {
                        x.destroyed = true;
                    }
                }
                self.sentinels.push(crate::world::Sentinel { caster: h, owner, tree: target, radius: d(self, "DataB"), effect: e });
            }
            // Wards: Healing Ward, Sentry Ward, and Stasis Trap place their UnitID at the
            // point for Dur.
            codes::ability::HEALING_WARD | codes::ability::SENTRY_WARD | codes::ability::STASIS_TRAP => {
                let unit = id_from_str(&self.level_str(a, "UnitID", lvl));
                let wards = self.summon(h, owner, unit, 1, x, y, d(self, "Dur"));
                if code == codes::ability::STASIS_TRAP {
                    let now = self.time;
                    for w in wards {
                        if let Some(u) = self.unit_mut(w) {
                            u.extra.trap = Some((a, lvl, now));
                        }
                    }
                }
            }
            // Unsummon: an owned structure is taken down, returning DataA of its cost.
            codes::ability::UNSUMMON => {
                let Some(t) = self.unit(target).filter(|t| t.is_building && t.owner == owner) else { return true };
                let ratio = d(self, "DataA");
                let frac = if t.max_life > 0.0 { t.life / t.max_life } else { 1.0 };
                let (gold, lumber) = self.objects.units.get(t.type_id).map_or((0.0, 0.0), |o| (o.real("goldcost"), o.real("lumbercost")));
                let p = &mut self.players[owner as usize];
                *p.state.entry(player_state::RESOURCE_GOLD).or_insert(0) += (gold * ratio * frac) as i32;
                *p.state.entry(player_state::RESOURCE_LUMBER).or_insert(0) += (lumber * ratio * frac) as i32;
                crate::natives::units::kill_unit(self, vm, target, 0);
            }
            // Cannibalize: a corpse within reach heals DataA a second, up to DataB.
            codes::ability::CANNIBALIZE => {
                let (cx, cy) = self.unit(h).map(|u| (u.x, u.y)).unwrap_or((x, y));
                let Some(&corpse) = self.corpses_in(cx, cy, d(self, "Rng") + 64.0).first() else { return true };
                crate::natives::units::remove_unit(self, corpse);
                let rate = d(self, "DataA").max(0.01);
                let missing = self.unit(h).map_or(0.0, |u| u.max_life - u.life);
                let time = (missing.min(d(self, "DataB")) / rate).min(d(self, "Dur").max(0.0));
                self.apply_buff(h, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: time, life_regen: rate, ..Default::default() });
                // It eats as a channel: the order holds while it heals, and another
                // order (a move, an attack) ends the meal and its healing (the port's
                // ghoul went idle at once, healing on wherever it went).
                if let Some(u) = self.unit_mut(h) {
                    crate::sim::set_anim(u, "stand channel");
                    u.channel = Some(Channel { ability: a, level: lvl, target: 0, x: cx, y: cy, elapsed: 0.0, duration: time, interval: time + 1.0, next: time + 1.0, waves: 0, link: 0, held: [0; 4], lanes: 0, ai_fails: 0, strikes: Vec::new(), struck: Vec::new() });
                }
            }
            _ => return false,
        }
        let _ = (tx, ty);
        true
    }

    /// Sacrifice: an acolyte at a sacrificial pit (Asac) becomes a shade there.
    pub fn sacrifice(&mut self, acolyte: u32, pit: u32) -> bool {
        if self.ability_with_code(pit, codes::ability::SACRIFICE_SACRIFICIAL_PIT).is_none() || self.unit(acolyte).is_none_or(|u| u.dead) {
            return false;
        }
        let (owner, x, y) = self.unit(pit).map(|p| (p.owner, p.x, p.y)).unwrap();
        if self.unit(acolyte).is_none_or(|u| u.owner != owner) {
            return false;
        }
        crate::natives::units::remove_unit(self, acolyte);
        let shade = crate::natives::units::create_unit(self, owner, *codes::unit::id::SHADE, x, y, 270.0);
        if shade != 0 {
            let r = self.unit(shade).map_or(16.0, |u| u.collision);
            let (sx, sy) = self.spawn_point_pub(pit, r);
            if let Some(u) = self.unit_mut(shade) {
                u.x = sx;
                u.y = sy;
            }
        }
        true
    }

    /// Defend (Adef): on, the unit takes DataA of piercing damage and moves at DataC
    /// less speed.
    pub fn defend_order(&mut self, h: u32, on: bool) -> bool {
        let Some((a, lvl)) = self.ability_with_code(h, codes::ability::DEFEND) else { return false };
        let buff = self.first_buff(a, lvl);
        if let Some(u) = self.unit_mut(h) {
            u.buffs.retain(|b| b.ability != a);
        }
        if on {
            let (taken, slow) = (self.data(a, "DataA", lvl), self.data(a, "DataC", lvl));
            self.apply_buff(h, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: f32::INFINITY, pierce_taken: taken, move_factor: -slow, ..Default::default() });
        }
        true
    }

    /// Defend's deflection (CAbilityDefend::vf91, FUN_6f5d1920): under DefendDeflection,
    /// an attack missile reaching a defending unit has a DataF% chance (by pseudo-random
    /// distribution) to go back at its source when the unit would take other than all of
    /// it, DataG for Piercing attacks and DataH for Spells and Magic ones; a structure's
    /// attacks only where DataI is set.  Returns the share the defender still takes.
    pub(crate) fn defend_deflects(&mut self, defender: u32, source: u32, attack_type: &str) -> Option<f32> {
        if self.misc_f32("DefendDeflection", 0.0) == 0.0 {
            return None;
        }
        let (a, lvl) = self.ability_with_code(defender, codes::ability::DEFEND)?;
        if !self.unit(defender)?.buffs.iter().any(|b| b.ability == a) {
            return None;
        }
        let taken = match attack_type.to_ascii_lowercase().as_str() {
            "pierce" => self.data(a, "DataG", lvl),
            "spells" | "magic" => self.data(a, "DataH", lvl),
            _ => return None,
        };
        if taken == 1.0 || !self.prd_roll(defender, a, self.data(a, "DataF", lvl)) {
            return None;
        }
        if self.unit(source).is_none_or(|u| u.dead || (u.is_building && self.data(a, "DataI", lvl) == 0.0)) {
            return None;
        }
        log::debug!("defend: {defender} deflects an attack from {source}");
        Some(taken)
    }

    /// Stasis traps arm after DataA seconds; then an enemy within DataB sets them off,
    /// stunning enemies within DataC for DataD.  Shadowmeld hides idle units at night.
    pub fn update_traps(&mut self, vm: &mut Vm) {
        let traps: Vec<(u32, Id, u32, f32)> = self.unit_order.iter().filter_map(|&h| self.unit(h).filter(|u| !u.dead).and_then(|u| u.extra.trap.map(|(a, l, t)| (h, a, l, t)))).collect();
        for (h, a, lvl, placed) in traps {
            if self.time - placed < self.data(a, "DataA", lvl) {
                continue;
            }
            let (owner, x, y) = self.unit(h).map(|u| (u.owner, u.x, u.y)).unwrap();
            if self.enemies_in(owner, x, y, self.data(a, "DataB", lvl)).is_empty() {
                continue;
            }
            let buff = self.first_buff(a, lvl);
            for t in self.enemies_in(owner, x, y, self.data(a, "DataC", lvl)) {
                let dur = if self.hero_duration(t) { self.data(a, "HeroDur", lvl).min(self.data(a, "DataD", lvl)) } else { self.data(a, "DataD", lvl) };
                self.apply_buff(t, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: dur, stun: true, ..Default::default() });
            }
            crate::natives::units::kill_unit(self, vm, h, 0);
        }
        // Shadowmeld (Ashm): at night a unit that has never acted hides at once; one that
        // has hides DataA after it stands still, or after DataC from when it began to act
        // if later (measured: an archer made at night hides at once; ordered to move at
        // 1.00, it hides at 3.02 having stopped at 1.34, and at 3.64 having stopped at
        // 2.12).
        let night = !(6.0..18.0).contains(&self.time_of_day);
        let melders: Vec<(u32, Id, u32)> = self.unit_order.iter().filter_map(|&h| self.ability_with_code(h, codes::ability::SHADOW_MELD).map(|(a, l)| (h, a, l))).collect();
        for (h, a, lvl) in melders {
            let Some(u) = self.unit(h) else { continue };
            let idle = matches!(u.action, Action::Idle | Action::Hold) && u.swing.is_none() && u.casting.is_none();
            let hidden = u.buffs.iter().any(|b| b.ability == a);
            if night && idle {
                let (fade, act) = (self.data(a, "DataA", lvl), self.data(a, "DataC", lvl));
                let ready = match (u.extra.meld_fade_until, u.extra.meld_active_since) {
                    (Some(until), _) => self.time >= until,
                    (None, None) => true,
                    (None, Some(began)) => self.time - u.extra.still_since.max(began + act) >= fade,
                };
                self.unit_mut(h).unwrap().extra.meld_acting = false;
                if ready {
                    self.unit_mut(h).unwrap().extra.meld_fade_until = None;
                }
                if !hidden && ready {
                    let buff = self.first_buff(a, lvl);
                    self.apply_buff(h, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: f32::INFINITY, invisible: true, ..Default::default() });
                }
            } else {
                let now = self.time;
                if let Some(u) = self.unit_mut(h) {
                    if !u.extra.meld_acting {
                        u.extra.meld_acting = true;
                        u.extra.meld_active_since = Some(now);
                    }
                    u.extra.meld_fade_until = None;
                    u.extra.still_since = now;
                    if hidden {
                        u.buffs.retain(|b| b.ability != a);
                    }
                }
            }
        }
    }

    /// Area buffs: Lightning Shield's damage around the shielded unit, and Purge's slow
    /// wearing off.  The shield's damage is a buff on each unit near, striking half a
    /// second's as it goes on and each half second after, so a paused unit is struck
    /// once (measured: a footman beside a shielded grunt takes 10 at 0.61 seconds and
    /// every 0.5 after; paused, once).
    pub fn update_area_buffs(&mut self, vm: &mut Vm, _dt: f32) {
        const EVERY: f32 = 0.5;
        let mut near = Vec::new();
        for &h in &self.unit_order {
            let Some(u) = self.unit(h).filter(|u| !u.dead) else { continue };
            for b in &u.buffs {
                // Its damage is its bearer's (measured: footmen beside a shielded grunt
                // take 10 every half second from the grunt).
                if b.area_dps > 0.0 {
                    for t in self.units_touching(u.x, u.y, b.area) {
                        if t != h {
                            near.push((h, b.ability, b.level, t, b.area_dps));
                        }
                    }
                }
            }
        }
        for (src, a, lvl, t, dps) in near {
            // Kept on while within Area; a new one strikes at once.
            let held = self.unit_mut(t).and_then(|tu| tu.buffs.iter_mut().find(|b| b.ability == a && b.caster == src && b.dps > 0.0).map(|b| b.remaining = b.remaining.max(EVERY)));
            if held.is_none() {
                self.apply_buff(t, Buff { id: [0; 4], ability: a, level: lvl, caster: src, remaining: EVERY, dps, dps_every: EVERY, dps_next: EVERY, ..Default::default() });
                self.spell_damage(vm, src, t, dps * EVERY);
            }
        }
        // Purge's slow: the target stands still for its pause (DataD, DataE on Heroes),
        // then its speed comes back in DataA steps over Dur (measured: a footman
        // purged stands 3 seconds, then walks at the least speed, 150, then at 162 nine
        // seconds after, 216 twelve after: three-fifths and four-fifths of its 270).
        let mut purged: Vec<(u32, usize, f32)> = Vec::new();
        for &h in &self.unit_order {
            let Some(u) = self.unit(h) else { continue };
            for (k, b) in u.buffs.iter().enumerate().filter(|(_, b)| b.decaying > 0.0) {
                let since = b.decaying - b.remaining;
                let pause = self.data(b.ability, if u.is_hero { "DataE" } else { "DataD" }, b.level);
                let steps = self.data(b.ability, "DataA", b.level).floor();
                let back = if since < pause {
                    0.0
                } else if steps >= 1.0 {
                    (since / (b.decaying / steps)).floor() / steps
                } else {
                    since / b.decaying
                };
                purged.push((h, k, -(1.0 - back).clamp(0.0, 1.0)));
            }
        }
        for (h, k, f) in purged {
            if let Some(b) = self.unit_mut(h).and_then(|u| u.buffs.get_mut(k)) {
                b.move_factor = f;
            }
        }
    }
}
