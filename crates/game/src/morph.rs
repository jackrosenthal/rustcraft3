//! Morphs (Bear Form, Raven Form, Stone Form, Burrow, Metamorphosis, Chemical Rage,
//! Robo-Goblin, Ethereal and Corporeal Form, Destroyer Form): a unit of the ability's
//! DataA type turns into its UnitID type and back, taking Dur seconds to change; a hero's
//! form with a HeroDur turns back when that runs out.

use crate::objects::{Id, id_from_str};
use crate::types::*;
use crate::world::World;
use crate::codes;

const MORPHS: [&str; 11] = [codes::ability::BEARFORM, codes::ability::RAVEN_FORM_DRUID, codes::ability::STONE_FORM, codes::ability::BURROW, codes::ability::DEMON_HUNTER_METAMORPHOSIS, codes::ability::ALCHEMIST_CHEMICAL_RAGE, codes::ability::TINKERER_ROBO_GOBLIN_LEVEL_0, codes::ability::CORPOREAL_FORM, codes::ability::ETHEREAL_FORM, codes::ability::AVENGER_FORM, codes::ability::SUBMERGE_MYRMIDON];

impl World {
    /// The morph ability a unit has whose order or unorder is `name`, and the type it
    /// turns into.
    /// Whether an ability is a form change (`morph_order`'s).
    pub(crate) fn is_morph(&self, a: Id) -> bool {
        MORPHS.contains(&self.ability_code_str(a))
    }

    fn morph_for_order(&self, h: u32, name: &str) -> Option<(Id, u32, Id)> {
        let u = self.unit(h)?;
        u.abilities.iter().find_map(|&(a, lvl)| {
            let o = self.objects.abilities.get(a)?;
            if !MORPHS.contains(&o.str("code").as_str()) {
                return None;
            }
            let lvl = lvl.max(1) as u32;
            let (normal, alternate) = (id_from_str(o.level_str("DataA", lvl).trim()), id_from_str(o.level_str("UnitID", lvl).trim()));
            let to = if self.order_string(a).eq_ignore_ascii_case(name) && u.type_id == normal {
                alternate
            } else if self.unorder_string(a).eq_ignore_ascii_case(name) && u.type_id == alternate {
                normal
            } else {
                return None;
            };
            Some((a, lvl, to))
        })
    }

    /// A morph's turning-back order: its class's own, the order after its order when
    /// named "un" and the order's name (Avenger Form's unavengerform, its func data's
    /// unsphinxform naming no order), else its func data's Unorder.
    fn unorder_string(&self, a: Id) -> String {
        let code = self.ability_code(a);
        if let Some(o) = crate::ability::intrinsic_order(&code) {
            if let (Some(on), Some(off)) = (crate::natives::basic::order_name(o), crate::natives::basic::order_name(o + 1)) {
                if off.eq_ignore_ascii_case(&format!("un{on}")) {
                    return off.to_string();
                }
            }
        }
        self.objects.abilities.get(a).map(|o| o.str("Unorder")).unwrap_or_default()
    }

    /// Starts a morph ordered by name; true when the order was one.
    pub fn morph_order(&mut self, h: u32, name: &str) -> bool {
        let Some((a, lvl, to)) = self.morph_for_order(h, name) else { return false };
        // Turning back costs nothing and waits on no cooldown.
        let back_to_normal = self.objects.abilities.get(a).is_some_and(|o| id_from_str(o.level_str("DataA", lvl).trim()) == to);
        if self.unit(h).is_none_or(|u| u.dead || u.extra.morph.is_some()) || (!back_to_normal && self.can_cast(h, a).is_err()) {
            return false;
        }
        // A form that requires payment (DataB flag 16) costs what the new type costs
        // beyond the old, and wants the food it uses beyond the old's; without either it
        // is refused (measured: an Obsidian Statue becomes a Destroyer for 100 gold and
        // 50 lumber, and is refused without the food).
        if !back_to_normal && self.objects.abilities.get(a).is_some_and(|o| (o.level_real("DataB", lvl) as i32) & 16 != 0) {
            self.update_food();
            let (owner, from) = self.unit(h).map(|u| (u.owner, u.type_id)).unwrap();
            let ((g1, l1, f1), (g0, l0, f0)) = (self.cost(to), self.cost(from));
            let (g, l, f) = ((g1 - g0).max(0), (l1 - l0).max(0), (f1 - f0).max(0));
            let p = &self.players[owner as usize];
            let food_ok = f == 0 || self.cheat(crate::cheats::flag::FOOD) || p.get_state(player_state::RESOURCE_FOOD_USED) + f <= p.get_state(player_state::RESOURCE_FOOD_CAP);
            let short = if p.get_state(player_state::RESOURCE_GOLD) < g {
                Some("Nogold")
            } else if p.get_state(player_state::RESOURCE_LUMBER) < l {
                Some("Nolumber")
            } else if !food_ok {
                Some("Nofood")
            } else {
                None
            };
            // Refused, the order is not taken (the original's IssueImmediateOrder answers
            // false).
            if let Some(e) = short {
                self.order_error = Some(e);
                return true;
            }
            let p = &mut self.players[owner as usize];
            *p.state.entry(player_state::RESOURCE_GOLD).or_insert(0) -= g;
            *p.state.entry(player_state::RESOURCE_LUMBER).or_insert(0) -= l;
        }
        let o = self.objects.abilities.get(a);
        // A form that takes off (Immediate Takeoff, DataB flag 4) changes at once; one
        // that lands first comes down (DataC), then changes (Dur); others take Dur
        // (measured: a Druid of the Talon becomes a Storm Crow at once and back 1.6
        // seconds after the order, DataC 1 and Dur 0.6; a Gargoyle turns to stone in 1.0,
        // DataC 0.5 and Dur 0.5, and back at once).
        let flies = |w: &World, id: Id| w.objects.units.get(id).is_some_and(|t| t.text("movetp").eq_ignore_ascii_case("fly"));
        let from = self.unit(h).map_or([0; 4], |u| u.type_id);
        let flags = o.map_or(0, |o| o.level_real("DataB", lvl) as i32);
        let dur = o.map_or(0.0, |o| o.level_real("Dur", lvl));
        let dur = if flies(self, to) && !flies(self, from) && flags & 4 != 0 {
            0.0
        } else if flies(self, from) && !flies(self, to) {
            o.map_or(0.0, |o| o.level_real("DataC", lvl)) + dur
        } else {
            dur
        };
        let cost = o.map_or(0.0, |o| o.level_real("Cost", lvl));
        let cool = o.map_or(0.0, |o| o.level_real("Cool", lvl));
        let back = self.unit(h).unwrap().type_id;
        // A hero's timed form (HeroDur) turns back on its own.
        let limit = o.map_or(0.0, |o| o.level_real("HeroDur", lvl));
        let timed = self.unit(h).is_some_and(|u| u.is_hero) && limit > 0.0 && o.is_some_and(|o| o.text("Unorder").is_empty());
        let buff = id_from_str(o.map(|o| o.level_str("BuffID", lvl)).unwrap_or_default().split(',').next().unwrap_or("").trim());
        let u = self.unit_mut(h).unwrap();
        if !back_to_normal {
            u.mana -= cost;
            u.cooldowns.insert(a, cool);
        }
        u.action = Action::Idle;
        u.path.clear();
        u.swing = None;
        u.extra.morph = Some((dur, to, if timed { Some((limit, back)) } else { None }));
        u.extra.morph_total = dur;
        crate::sim::set_anim(u, "morph");
        // A timed form shows its buff (Metamorphosis' BEme) for as long as it lasts.
        if timed && !back_to_normal {
            if buff[0] != 0 {
                self.apply_buff(h, Buff { id: buff, ability: a, level: lvl, caster: h, remaining: dur + limit, ..Default::default() });
            }
        }
        true
    }

    pub fn update_morphs(&mut self, dt: f32) {
        let units: Vec<u32> = self.unit_order.iter().copied().filter(|&h| self.unit(h).is_some_and(|u| !u.dead && (u.extra.morph.is_some() || u.extra.morph_revert.is_some()))).collect();
        for h in units {
            if let Some((left, to, timed)) = self.unit(h).and_then(|u| u.extra.morph) {
                let left = left - dt;
                if left > 0.0 {
                    self.unit_mut(h).unwrap().extra.morph = Some((left, to, timed));
                    continue;
                }
                self.unit_mut(h).unwrap().extra.morph = None;
                self.change_type(h, to);
                if let Some(u) = self.unit_mut(h) {
                    u.extra.morph_revert = timed;
                    crate::sim::set_anim(u, "stand");
                }
                continue;
            }
            if let Some((left, back)) = self.unit(h).and_then(|u| u.extra.morph_revert) {
                let left = left - dt;
                if left > 0.0 {
                    self.unit_mut(h).unwrap().extra.morph_revert = Some((left, back));
                    continue;
                }
                let u = self.unit_mut(h).unwrap();
                u.extra.morph_revert = None;
                u.extra.morph = Some((0.0, back, None));
                crate::sim::set_anim(u, "morph");
            }
        }
    }

    /// Turns a unit into another type: its life and mana keep their fractions, it takes
    /// the new type's stats, movement, weapons, and abilities, and keeps learned hero
    /// skills and the levels of abilities both types have.
    pub fn change_type(&mut self, h: u32, to: Id) {
        let Some(o) = self.objects.units.get(to) else { return };
        let hp = self.handicap_life(self.unit(h).map_or(0, |u| u.owner), o.real("HP").max(1.0));
        let mana_max = o.real("manaN");
        let new_abils: Vec<Id> = o.list("abilList").iter().map(|s| id_from_str(s.trim())).filter(|i| i[0] != 0).collect();
        let hero_abils: Vec<Id> = o.list("heroAbilList").iter().map(|s| id_from_str(s.trim())).filter(|i| i[0] != 0).collect();
        let (move_speed, turn, prop, coll, scale, height, acquire) = (o.real("spd"), o.real("turnRate"), o.real("propWin"), o.real("collision"), o.real("modelScale").max(0.0001), o.real("moveHeight"), o.real("acquire"));
        let old_hero: Vec<Id> = self.unit(h).and_then(|u| self.objects.units.get(u.type_id)).map(|o| o.list("heroAbilList").iter().map(|s| id_from_str(s.trim())).collect()).unwrap_or_default();
        // What Engineering Upgrade made of abilities stands for them in the new form too.
        let swapped = self.unit(h).map(|u| u.extra.swapped.clone()).unwrap_or_default();
        let now = |a: Id| swapped.iter().find(|s| s.0 == a).map_or(a, |s| s.1);
        let new_abils: Vec<Id> = new_abils.into_iter().map(now).collect();
        let hero_abils: Vec<Id> = hero_abils.into_iter().map(now).collect();
        let old_hero: Vec<Id> = old_hero.into_iter().map(now).collect();
        let Some(u) = self.unit_mut(h) else { return };
        let life_frac = if u.max_life > 0.0 { u.life / u.max_life } else { 1.0 };
        let mana_frac = if u.max_mana > 0.0 { u.mana / u.max_mana } else { 1.0 };
        u.type_id = to;
        u.max_life = hp;
        u.life = (hp * life_frac).max(1.0);
        u.max_mana = mana_max;
        u.mana = mana_max * mana_frac;
        u.move_speed = move_speed;
        u.turn_speed = turn;
        u.prop_window = prop;
        u.collision = coll;
        u.scale = scale;
        u.fly_height = height;
        u.acquire_range = acquire;
        let permanent: Vec<Id> = u.extra.permanent.iter().filter(|p| p.1 > 0).map(|p| p.0).collect();
        let mut abilities: Vec<(Id, i32)> = u.abilities.iter().copied().filter(|(a, _)| new_abils.contains(a) || hero_abils.contains(a) || old_hero.contains(a) || permanent.contains(a)).collect();
        for a in new_abils {
            if !abilities.iter().any(|x| x.0 == a) {
                abilities.push((a, 1));
            }
        }
        u.abilities = abilities;
        u.extra.weapons = None;
        // Its spell books choose again in the new form.
        u.extra.books.clear();
        self.detach_ability_art(h);
        self.attach_ability_art(h);
        self.sync_spell_books(h);
        // A hero takes its new type's attributes at its level, and its life and mana
        // from them (with Metamorphosis' DataE more life, `World::base_max_life`),
        // keeping their fractions (the port gave a Demon Hunter's demon form its type's
        // 100 life and no mana).
        if self.unit(h).is_some_and(|u| u.is_hero) {
            self.refresh_hero_attrs(h);
            self.apply_hero_stats(h, false);
            if let Some(u) = self.unit_mut(h) {
                u.life = (u.max_life * life_frac).max(1.0);
                u.mana = u.max_mana * mana_frac;
            }
        } else if let Some((owner, type_id, item_mana)) = self.unit(h).map(|u| (u.owner, u.type_id, u.item_bonus.mana)) {
            // Another unit has its research's life and mana in the new form too, as
            // the research names the type (the Druids' training: a Druid of the Talon
            // with Master Training, 380 life and 400 mana, had become a Storm Crow of
            // 300 and 200).
            let b = self.upgrade_bonus(owner, type_id);
            let max_life = self.handicapped_life(h);
            let max_mana = if mana_max > 0.0 { mana_max * (1.0 + b.mana_pct) + b.mana + item_mana } else { 0.0 };
            if let Some(u) = self.unit_mut(h).filter(|u| u.max_life != max_life || u.max_mana != max_mana) {
                u.max_life = max_life;
                u.life = (max_life * life_frac).max(1.0);
                u.max_mana = max_mana;
                u.mana = max_mana * mana_frac;
            }
        }
    }

    /// Call to Arms (Amic) and Militia (Amil) orders: None when the order is none of
    /// theirs, else the action (none when done at once or refused).
    pub(crate) fn militia_order(&mut self, h: u32, order: i32) -> Option<Option<Action>> {
        let name = crate::natives::basic::order_name(order)?;
        let u = self.unit(h)?;
        let (owner, ux, uy, type_id) = (u.owner, u.x, u.y, u.type_id);
        match name {
            // A peasant runs to the nearest Town Hall to take up arms.
            "militia" => {
                let (a, _) = self.ability_with_code(h, codes::ability::MILITIA)?;
                let normal = id_from_str(self.objects.abilities.get(a)?.level_str("DataA", 1).trim());
                if type_id != normal {
                    return Some(None);
                }
                let hall = self.nearest_hall(owner, ux, uy);
                Some(hall.map(|t| Action::Cast { ability: a, target: t, x: 0.0, y: 0.0 }))
            }
            // Militia go back to work at once.
            "militiaoff" => {
                let (a, _) = self.ability_with_code(h, codes::ability::MILITIA)?;
                let o = self.objects.abilities.get(a)?;
                let (normal, alternate) = (id_from_str(o.level_str("DataA", 1).trim()), id_from_str(o.level_str("DataB", 1).trim()));
                if type_id == alternate {
                    self.change_type(h, normal);
                    if let Some(u) = self.unit_mut(h) {
                        u.extra.morph_revert = None;
                        u.buffs.retain(|b| b.ability != a);
                    }
                }
                Some(None)
            }
            // The Town Hall's bell calls the peasants within Area to arms, or sends its
            // militia back to work.
            "townbellon" | "townbelloff" => {
                let (a, lvl) = self.ability_with_code(h, codes::ability::MILITIA_CONVERSION)?;
                let area = self.data(a, "Area", lvl.max(1) as u32);
                let sub = crate::natives::basic::order_id(if name == "townbellon" { "militia" } else { "militiaoff" });
                let workers: Vec<u32> = self.units_in_pub(ux, uy, area).into_iter().filter(|&w| self.unit(w).is_some_and(|wu| wu.owner == owner && !wu.dead) && self.ability_with_code(w, codes::ability::MILITIA).is_some()).collect();
                for w in workers {
                    self.order_unit(w, sub, 0.0, 0.0, 0);
                }
                if name == "townbellon" {
                    let sound = self.objects.abilities.get(a).map(|o| o.str("Effectsound")).unwrap_or_default();
                    if !sound.is_empty() {
                        let z = self.ground_z(ux, uy);
                        self.requests.push(crate::world::Request::WorldSound { label: sound, x: ux, y: uy, z });
                    }
                }
                Some(None)
            }
            _ => None,
        }
    }

    /// The player's nearest finished structure that rings Call to Arms (Amic).
    fn nearest_hall(&self, owner: u8, x: f32, y: f32) -> Option<u32> {
        self.unit_order
            .iter()
            .copied()
            .filter(|&t| self.unit(t).is_some_and(|tu| tu.owner == owner && !tu.dead && tu.is_building && tu.constructing.is_none()) && self.ability_with_code(t, codes::ability::MILITIA_CONVERSION).is_some())
            .min_by(|&p, &q| {
                let d = |t: u32| self.unit(t).map_or(f32::MAX, |u| (u.x - x).hypot(u.y - y));
                d(p).total_cmp(&d(q))
            })
    }

    /// A peasant reaching its Town Hall becomes militia (Amil DataB) for Dur.
    pub(crate) fn take_up_arms(&mut self, h: u32, a: Id, lvl: u32) {
        let Some(o) = self.objects.abilities.get(a) else { return };
        let (normal, alternate) = (id_from_str(o.level_str("DataA", lvl).trim()), id_from_str(o.level_str("DataB", lvl).trim()));
        let dur = o.level_real("Dur", lvl);
        if self.unit(h).is_none_or(|u| u.type_id != normal) {
            return;
        }
        self.change_type(h, alternate);
        if let Some(u) = self.unit_mut(h) {
            u.extra.morph_revert = (dur > 0.0).then_some((dur, normal));
            u.action = Action::Idle;
        }
        // Its buff (Bmil, the class's: its timer in the status bar) for the while it
        // lasts (measured: on a militia from its call to its return).  Its objects are
        // the form's own (`World::ability_tags`), none taken here.
        if dur > 0.0 {
            self.apply_buff_tagged(h, Buff { id: *codes::buff::id::MILITIA, ability: a, level: lvl, caster: h, remaining: dur, ..Default::default() }, false);
        }
    }
}
