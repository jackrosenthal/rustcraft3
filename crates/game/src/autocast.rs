//! Autocast: abilities a unit casts on its own while their autocast is on (orderon /
//! orderoff, the right-click toggle).  Each moment each idle or fighting unit looks
//! for a target its spell suits: the most hurt living ally for Heal, an ally in combat
//! without the buff for Inner Fire, Bloodlust, and Frost Armor, an enemy attacking
//! without the buff for Slow, Curse, Faerie Fire, and Web (flyers), a corpse for Raise
//! Dead, an enemy summon for Abolish Magic, and a buff to take for Spell Steal.  The
//! interrupted order resumes after.

use crate::objects::Id;
use crate::types::*;
use crate::world::World;
use crate::codes;

/// Ability codes with autocast, by what they look for.
const HEAL: [&str; 2] = [codes::ability::HEAL, codes::ability::HEAL_CREEP_NORMAL];
const ALLY_BUFF: [&str; 4] = [codes::ability::INNER_FIRE, codes::ability::BLOODLUST, codes::ability::LICH_FROST_ARMOR_AUTOCAST, codes::ability::LICH_FROST_ARMOR];
const ENEMY_DEBUFF: [&str; 4] = [codes::ability::SLOW, codes::ability::CURSE, codes::ability::FAERIE_FIRE, codes::ability::WEB];
/// The life short of its maximum a computer's structure must be for its AI to repair it
/// (`DAT_6fd3c76c`, `FUN_6f9c3920`).
const AI_REPAIR_MARGIN: f32 = 10.0;

impl World {
    /// Turns a unit's autocast on or off by an ability's orderon / orderoff name.
    pub fn autocast_order(&mut self, h: u32, name: &str) -> bool {
        let Some(u) = self.unit(h) else { return false };
        let hit = u.abilities.iter().find_map(|&(a, _)| {
            let (on, off) = self.autocast_orders(a)?;
            if on.eq_ignore_ascii_case(name) {
                Some((a, true))
            } else if off.eq_ignore_ascii_case(name) {
                Some((a, false))
            } else {
                None
            }
        });
        let Some((a, on)) = hit else { return false };
        let u = self.unit_mut(h).unwrap();
        u.autocast.retain(|&x| x != a);
        if on {
            u.autocast.push(a);
        }
        true
    }

    fn in_combat(&self, h: u32) -> bool {
        self.unit(h).is_some_and(|u| matches!(u.action, Action::Attack { .. }) || u.swing.is_some() || self.time - u.extra.last_attacked < 3.0)
    }

    fn has_buff_of(&self, h: u32, a: Id) -> bool {
        self.unit(h).is_some_and(|u| u.buffs.iter().any(|b| b.ability == a))
    }

    fn autocast_target(&self, h: u32, a: Id, lvl: u32) -> Option<u32> {
        let u = self.unit(h)?;
        let code = self.ability_code(a);
        let range = self.data(a, "Rng", lvl).max(0.0) + u.collision;
        let near = |t: &Unit| (t.x - u.x).hypot(t.y - u.y) <= range;
        let alive = |t: &Unit| !t.dead && !t.hidden && !t.is_building;
        // Only one the spell may take: its targets, `World::cast_target_error`, which
        // leave out the invulnerable; nor one immune to it, `World::immunity_error`.
        // (Asked last, as the dearest.)
        let takes = |t: &Unit| self.cast_target_error(h, a, t.handle).is_none() && self.immunity_error(h, a, t.handle).is_none();
        let ally = |t: &Unit| crate::natives::players::is_ally(self, u.owner, t.owner);
        let organic = |t: &Unit| self.objects.units.get(t.type_id).is_none_or(|o| !o.str("type").to_ascii_lowercase().contains("mechanical"));
        let units = || self.unit_order.iter().filter_map(|&t| self.unit(t));
        let immune = |t: &Unit| self.is_magic_immune(t.handle);
        if HEAL.contains(&code.as_str()) {
            // Any one a point or more short (measured: a Priest heals footmen 1.6, 2.1,
            // and 3 short, and its own 12 short, Heal's DataA 25; not one 1 short), the
            // least whole first, a Spell Breaker too, but none whose life burns down
            // (measured: the Phoenix, regenHP -25, left half burnt while a Water
            // Elemental beside it is healed).
            let burns = |t: &Unit| self.objects.units.get(t.type_id).is_some_and(|o| o.real("regenHP") < 0.0);
            return units()
                .filter(|t| alive(t) && ally(t) && near(t) && organic(t) && !burns(t) && t.max_life - t.life >= 1.0 && takes(t))
                .min_by(|x, y| (x.life / x.max_life).total_cmp(&(y.life / y.max_life)))
                .map(|t| t.handle);
        }
        // (Not one immune to magic: Inner Fire is refused one.)
        if ALLY_BUFF.contains(&code.as_str()) {
            return units().find(|t| alive(t) && ally(t) && near(t) && !immune(t) && self.in_combat(t.handle) && !self.has_buff_of(t.handle, a) && takes(t)).map(|t| t.handle);
        }
        // An enemy fighting itself (measured: a Sorceress slows a footman attacking her but
        // not one on hold position she attacks).
        if ENEMY_DEBUFF.contains(&code.as_str()) {
            let air_only = code == codes::ability::WEB;
            return units()
                .find(|t| {
                    alive(t) && !ally(t) && near(t) && !self.has_buff_of(t.handle, a) && !self.is_magic_immune(t.handle) && self.attacking(t.handle) && (!air_only || self.move_kind(t.handle) == crate::pathing::Move::Fly) && takes(t)
                })
                .map(|t| t.handle);
        }
        match code.as_str() {
            // Repair on autocast: the nearest damaged structure or machine in sight.  A
            // computer's repairs are its AI's (`FUN_6f9c3920`), which takes a structure
            // only under its maximum life less 10 (`DAT_6fd3c76c`, set to 10 as the game
            // loads, 0x6f001ac0; read: Twisted Meadows' human computer's first farm, done
            // 0.001 short of its 500, never repaired, its builder standing at the hall
            // after its drop at 57.4).  Provisional: the AI's other tests and its timing,
            // the autocast standing in for them.
            codes::ability::REPAIR_ORC | codes::ability::RESTORATION | codes::ability::RENEW => units()
                .filter(|t| (t.x - u.x).hypot(t.y - u.y) <= u.acquire_range.max(500.0) && self.can_repair(h, t.handle))
                .filter(|t| !self.players.get(u.owner as usize).is_some_and(|p| p.controller == map_control::COMPUTER) || t.life < t.max_life - AI_REPAIR_MARGIN)
                .min_by(|x, y| (x.x - u.x).hypot(x.y - u.y).total_cmp(&(y.x - u.x).hypot(y.y - u.y)))
                .map(|t| t.handle),
            codes::ability::RAISE_DEAD => self.corpses_in(u.x, u.y, self.data(a, "Area", lvl)).first().copied(),
            // Carrion Scarabs: the nearest corpse in range, in a fight.
            codes::ability::CRYPT_LORD_CARRION_SCARABS => self.in_combat(h).then(|| self.corpses_in(u.x, u.y, self.data(a, "Rng", lvl)).first().copied()).flatten(),
            codes::ability::ABOLISH_MAGIC => units().find(|t| alive(t) && !ally(t) && near(t) && self.is_summoned(t.handle) && takes(t)).map(|t| t.handle),
            // A Moon Well's Replenish: while it holds DataC mana, the friend within Area
            // short of the most of its life or mana, by fraction (measured: with its
            // autocast turned on, a well beside archers at 230 and 240 of 245 and a
            // Druid of the Talon at 195 of 200 mana fills the first, then the druid,
            // then the other, half a second apart).
            codes::ability::MANA_BATTERY => {
                if u.mana < self.data(a, "DataC", lvl).max(1.0) {
                    return None;
                }
                let area = self.data(a, "Area", lvl) + u.collision;
                let short = |t: &Unit| ((t.max_life - t.life) / t.max_life.max(1.0)).max(if t.max_mana > 0.0 { (t.max_mana - t.mana) / t.max_mana } else { 0.0 });
                units()
                    .filter(|t| alive(t) && ally(t) && (t.x - u.x).hypot(t.y - u.y) <= area && short(t) > 0.0 && takes(t))
                    .max_by(|x, y| short(x).total_cmp(&short(y)))
                    .map(|t| t.handle)
            }
            // Spell Steal: one it can take a buff from for someone else, whether
            // fighting or not (measured: a Spell Breaker takes Inner Fire from an enemy
            // footman 1.6 seconds after it is cast, and an enemy's Slow from a footman of
            // its own 2.8 seconds after).
            codes::ability::SPELL_STEAL => units()
                .find(|t| alive(t) && near(t) && self.cast_target_error(h, a, t.handle).is_none() && self.steal_choice(h, a, lvl, t.handle).is_some_and(|c| c.1.is_some()))
                .map(|t| t.handle),
            // Frenzy: the caster itself, in a fight, without it.
            codes::ability::FRENZY => (self.in_combat(h) && !self.has_buff_of(h, a)).then_some(h),
            _ => None,
        }
    }

    /// A computer's or creep's unit with Cannibalize eats a corpse on its own
    /// (CAbilityCannibalize: its 2 second timer, and its going idle, both to
    /// FUN_6f608370): able to cast, not moving or eating already, and at half its life
    /// or less; on the timer, only at a quarter or less, unarmed, or not attacking.  It
    /// goes for the nearest corpse within 800 whose death has played (measured: a creep
    /// ghoul at 120 of 340 goes to eat corpses 200 to 800 away, but not 850, beginning
    /// between 3 and 4 seconds after it is made, near a footman killed at 0.3).
    pub fn update_cannibalize(&mut self, dt: f32) {
        let units: Vec<u32> = self.unit_order.iter().copied().filter(|&h| self.unit(h).is_some_and(|u| !u.dead && !u.hidden && u.owner >= PLAYER_NEUTRAL_AGGRESSIVE || self.unit(h).is_some_and(|u| !u.dead && !u.hidden && self.players.get(u.owner as usize).is_some_and(|p| p.controller == map_control::COMPUTER)))).collect();
        for h in units {
            let Some((a, lvl)) = self.ability_with_code(h, codes::ability::CANNIBALIZE) else { continue };
            let Some(u) = self.unit_mut(h) else { continue };
            let idle = matches!(u.action, Action::Idle);
            let became_idle = idle && !u.extra.was_idle;
            u.extra.was_idle = idle;
            let wait = u.extra.cannibal_wait.get_or_insert(2.0);
            *wait -= dt;
            let timed = *wait <= 0.0;
            if timed {
                *wait += 2.0;
            }
            if !timed && !became_idle {
                continue;
            }
            let Some(u) = self.unit(h) else { continue };
            let moving = u.order.id == crate::natives::basic::order_id("move");
            let eating = matches!(u.action, Action::Cast { ability, .. } if ability == a) || u.buffs.iter().any(|b| b.ability == a);
            let frac = u.life / u.max_life.max(1.0);
            if moving || eating || frac > 0.5 || lvl == 0 || self.can_cast(h, a).is_err() {
                continue;
            }
            let fighting = matches!(u.action, Action::Attack { .. }) || u.swing.is_some();
            if timed && !became_idle && !(frac <= 0.25 || crate::sim::unit_weapons(self, u).is_empty() || !fighting) {
                continue;
            }
            let (x, y) = (u.x, u.y);
            let Some(corpse) = self.corpses_in(x, y, 800.0).into_iter().min_by(|&p, &q| {
                let d = |c: u32| self.widget_pos(c).map_or(f32::MAX, |(cx, cy)| (cx - x).hypot(cy - y));
                d(p).total_cmp(&d(q))
            }) else { continue };
            let Some((cx, cy)) = self.widget_pos(corpse) else { continue };
            let u = self.unit_mut(h).unwrap();
            u.action = Action::Cast { ability: a, target: corpse, x: cx, y: cy };
            u.order = Order { id: crate::natives::basic::order_id("cannibalize"), target_x: cx, target_y: cy, target: corpse };
            u.path.clear();
        }
    }

    /// Each moment (measured: a Priest heals at 0.54 seconds after it is made, its cast
    /// point 0.5, and again 0.02 to 0.04 seconds after each cooldown runs out).
    pub fn update_autocast(&mut self, _dt: f32) {
        // The auto-target spells' checks fall due (`Tags::autotarget_due`).
        let now = self.time;
        let mut due: Vec<usize> = (0..self.tags.autotarget_due.len()).filter(|&k| self.tags.autotarget_due[k] <= now).collect();
        due.sort_by(|&a, &b| self.tags.autotarget_due[a].total_cmp(&self.tags.autotarget_due[b]));
        for k in due {
            let n = self.tags.start_timer("42f8b0");
            self.tags.autotarget_due[k] += 3.0;
            if let (Some(&key), Some(saved)) = (self.tags.autotarget_info.get(k), self.tags.autotarget_saved.get_mut(k)) {
                *saved = f32::from_bits(crate::efloat::add(saved.to_bits(), 3f32.to_bits()));
                let due = *saved;
                self.tags.autotarget_timers.insert(key, (n, due, 3.0));
            }
        }
        // Illusions autocast only under [Misc] IllusionsGetAutocast (0 in the game's data).
        let illusions_cast = self.misc_f32("IllusionsGetAutocast", 0.0) != 0.0;
        let casters: Vec<u32> = self.unit_order.iter().copied().filter(|&h| self.unit(h).is_some_and(|u| !u.dead && !u.hidden && !u.autocast.is_empty() && u.casting.is_none() && (illusions_cast || u.extra.illusion.is_none()) && matches!(u.action, Action::Idle | Action::Attack { .. } | Action::AttackMove { .. } | Action::Hold))).collect();
        for h in casters {
            let list = self.unit(h).map(|u| u.autocast.clone()).unwrap_or_default();
            for a in list {
                let lvl = self.ability_level(h, a);
                if lvl == 0 || self.can_cast(h, a).is_err() {
                    continue;
                }
                let Some(target) = self.autocast_target(h, a, lvl) else { continue };
                if matches!(self.ability_code_str(a), codes::ability::REPAIR_ORC | codes::ability::RESTORATION | codes::ability::RENEW) {
                    if matches!(self.unit(h).map(|u| &u.action), Some(Action::Idle)) {
                        self.unit_mut(h).unwrap().action = Action::Repair { target };
                    }
                    break;
                }
                let target = if target == h && self.targeting(a) == crate::ability::Targeting::None { 0 } else { target };
                let (x, y) = self.widget_pos(target).or_else(|| self.unit(h).map(|u| (u.x, u.y))).unwrap_or_default();
                let u = self.unit_mut(h).unwrap();
                u.extra.resume = Some(u.action.clone());
                u.action = Action::Cast { ability: a, target, x, y };
                // The autocast is an order the unit gives itself: its issued-order event
                // fires (measured: a Shaman's autocast Bloodlust shows as an issued
                // target order, then its spell).
                let order = crate::natives::basic::order_id(&self.order_string(a));
                if order != 0 {
                    let point = target == 0 && self.targeting(a) != crate::ability::Targeting::None;
                    let ctx = self.order_event(h, order, if point { x } else { 0.0 }, if point { y } else { 0.0 }, target);
                    self.queue_unit_event(h, ctx.0, ctx.1, ctx.2);
                }
                break;
            }
        }
    }
}
