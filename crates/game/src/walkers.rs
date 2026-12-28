//! Where the units are during a movement step, for a walker's look at the cells it moves
//! into (`World::held_back`): with a thousand walkers, each looking through every unit
//! made a level of Mafarazzo TD's 960 roaches take longer to step than to play.
//!
//! It is kept from step to step.  Where units may have moved unnoted since it was last
//! asked, each unit's place is compared with the one it was entered by, and those that
//! differ are entered anew; among a step's walkers a plain walker's moves are noted as
//! it makes them (`World::walker_moved`), so that need not be done for each.  It only
//! narrows by place: what else counts of a unit is read from the unit.

use crate::collections::HashMap;
use crate::world::World;

/// A bucket's side, in pathing cells.
const SIDE: i32 = 4;

/// A unit's region: its place in the units' order, and the cells it covers.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Region {
    unit: u32,
    order: u32,
    x: (i32, i32),
    y: (i32, i32),
}

impl Region {
    fn covers(&self, c: (i32, i32)) -> bool {
        self.x.0 <= c.0 && c.0 <= self.x.1 && self.y.0 <= c.1 && c.1 <= self.y.1
    }

    fn buckets(&self) -> impl Iterator<Item = (i32, i32)> + use<> {
        let (x, y) = (self.x, self.y);
        (y.0.div_euclid(SIDE)..=y.1.div_euclid(SIDE)).flat_map(move |j| (x.0.div_euclid(SIDE)..=x.1.div_euclid(SIDE)).map(move |i| (i, j)))
    }
}

/// What a unit's region is made from: its place and size, none for a structure or a unit
/// with no size.
type Place = Option<(f32, f32, f32)>;

#[derive(Default)]
pub struct Walkers {
    /// The regions covering some of each bucket's cells.
    buckets: HashMap<(i32, i32), Vec<Region>>,
    /// Each unit in the units' order, with its place as entered.
    units: Vec<(u32, Place, Option<Region>)>,
    /// Where each unit is in that order.
    orders: HashMap<u32, u32>,
    /// Among a step's walkers, whose moves are noted.
    stepping: bool,
    /// Nothing has moved unnoted since the places were last compared.
    fresh: bool,
    /// The accelerator pyramid the step's cluster walkers plan over, once found: a plain
    /// walk changes nothing it is built from.
    pyramid: Option<std::rc::Rc<crate::accel::Pyramid>>,
}

impl Walkers {
    fn put(&mut self, r: Region) {
        for b in r.buckets() {
            self.buckets.entry(b).or_default().push(r);
        }
    }

    fn take(&mut self, r: Region) {
        for b in r.buckets() {
            if let Some(v) = self.buckets.get_mut(&b) {
                if let Some(i) = v.iter().position(|o| o.unit == r.unit) {
                    v.swap_remove(i);
                }
            }
        }
    }

    /// Enters the unit at `order` by its place now.
    fn enter(&mut self, order: usize, place: Place, origin: [f32; 2]) {
        let (unit, was, old) = self.units[order];
        if place == was {
            return;
        }
        let new = place.map(|(x, y, size)| {
            let r = size / crate::pathing::CELL;
            // (Its region is at the middle of its cell, `World::regions_taken`.)
            let span = |w: f32, o: f32| {
                let p = ((w - o) / crate::pathing::CELL).floor() + 0.5;
                ((p - 0.5 - r).floor() as i32, (p - 0.5 + r).floor() as i32)
            };
            Region { unit, order: order as u32, x: span(x, origin[0]), y: span(y, origin[1]) }
        });
        if new != old {
            if let Some(r) = old {
                self.take(r);
            }
            if let Some(r) = new {
                self.put(r);
            }
        }
        self.units[order] = (unit, place, new);
    }

    /// The units over any of the cells: those over the first in the units' order, then
    /// those only over the second, and so on.
    fn over(&self, cells: &[(i32, i32)]) -> Vec<u32> {
        let mut found: Vec<(usize, u32, u32)> = Vec::new();
        for (i, &c) in cells.iter().enumerate() {
            let Some(v) = self.buckets.get(&(c.0.div_euclid(SIDE), c.1.div_euclid(SIDE))) else { continue };
            found.extend(v.iter().filter(|r| r.covers(c) && !cells[..i].iter().any(|&b| r.covers(b))).map(|r| (i, r.order, r.unit)));
        }
        found.sort_unstable();
        found.into_iter().map(|f| f.2).collect()
    }
}

impl World {
    fn walker_place(&self, h: u32) -> Place {
        self.unit(h).filter(|v| !v.is_building && v.collision > 0.0).map(|v| (v.x, v.y, v.collision))
    }

    /// Brings the index to where the units are now.
    fn compare_walkers(&self, w: &mut Walkers) {
        let Some(origin) = self.pathing.as_ref().map(|p| p.origin) else { return };
        if w.units.len() != self.unit_order.len() || w.units.iter().zip(&self.unit_order).any(|(u, &h)| u.0 != h) {
            w.buckets.clear();
            w.units = self.unit_order.iter().map(|&h| (h, None, None)).collect();
            w.orders = self.unit_order.iter().enumerate().map(|(k, &h)| (h, k as u32)).collect();
        }
        for (k, &h) in self.unit_order.iter().enumerate() {
            w.enter(k, self.walker_place(h), origin);
        }
    }

    /// A step's walkers begin, or are done.
    pub(crate) fn walkers_step(&mut self, on: bool) {
        self.walkers.stepping = on;
        self.walkers.fresh = false;
        self.walkers.pyramid = None;
    }

    /// Whether a walker's step moves no one but itself: a walk to a point, not one whose
    /// arrival may build, go in or out of something, or strike.
    fn plain_walker(&self, h: u32) -> bool {
        self.unit(h).is_some_and(|u| {
            let e = &u.extra;
            matches!(u.action, crate::types::Action::Move { .. }) && e.gold_run.is_none() && e.reach_walk.is_none() && e.construct_walk.is_none() && e.captain_walk.is_none() && e.group_walk.is_none() && e.arrive_step.is_none()
        })
    }

    /// The walker `h` takes its turn in the step: returns whether it is a plain one, for
    /// `walker_moved`.
    pub(crate) fn walker_begins(&mut self, h: u32) -> bool {
        let plain = self.plain_walker(h);
        if !plain {
            self.walkers.fresh = false;
            self.walkers.pyramid = None;
        }
        plain
    }

    /// Notes where a walker's turn in the step brought it.
    pub(crate) fn walker_moved(&mut self, h: u32, plain: bool) {
        if !plain {
            self.walkers.fresh = false;
            self.walkers.pyramid = None;
        }
        if !self.walkers.fresh {
            return;
        }
        let (Some(origin), Some(&order)) = (self.pathing.as_ref().map(|p| p.origin), self.walkers.orders.get(&h)) else {
            self.walkers.fresh = false;
            return;
        };
        let place = self.walker_place(h);
        self.walkers.enter(order as usize, place, origin);
    }

    /// The pyramid a cluster walker plans over (`World::accel_pyramid_with`), asked for
    /// once among a step's plain walkers: telling whether the last one built still holds
    /// takes a look through every unit and tree, and a level's creeps, sent off
    /// together, each plan twice.
    pub(crate) fn cluster_pyramid(&mut self) -> Option<std::rc::Rc<crate::accel::Pyramid>> {
        if let Some(p) = &self.walkers.pyramid {
            debug_assert!(self.accel_pyramid_with(Some(0)).is_some_and(|q| std::rc::Rc::ptr_eq(p, &q)), "the walkers' pyramid is behind");
            return Some(p.clone());
        }
        let p = self.accel_pyramid_with(Some(0));
        if self.walkers.stepping {
            self.walkers.pyramid = p.clone();
        }
        p
    }

    /// The units whose regions lie on the cells, in the order a look through the cells,
    /// each through the units' order, meets them.
    pub(crate) fn units_over(&mut self, cells: &[(i32, i32)]) -> Vec<u32> {
        if !self.walkers.fresh {
            let mut w = std::mem::take(&mut self.walkers);
            self.compare_walkers(&mut w);
            w.fresh = w.stepping;
            self.walkers = w;
        }
        let found = self.walkers.over(cells);
        #[cfg(debug_assertions)]
        {
            let mut anew = Walkers::default();
            self.compare_walkers(&mut anew);
            assert_eq!(found, anew.over(cells), "the walkers' index is behind");
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A look through every region, cell by cell, as the index's answers must be.
    fn scan(regions: &[Region], cells: &[(i32, i32)]) -> Vec<u32> {
        let mut seen = Vec::new();
        for &c in cells {
            for r in regions {
                if !seen.contains(&r.unit) && r.covers(c) {
                    seen.push(r.unit);
                }
            }
        }
        seen
    }

    #[test]
    fn finds_what_a_scan_does_as_units_move() {
        let mut n = 7u32;
        let mut draw = |k: u32| {
            n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((n >> 8) % k) as i32
        };
        let mut place = |unit: u32| {
            let (x, y, r) = (draw(40) - 20, draw(40) - 20, draw(3));
            Region { unit: 1000 - unit, order: unit, x: (x - r, x + r), y: (y - r, y + r) }
        };
        let mut all: Vec<Region> = (0..200).map(&mut place).collect();
        let mut w = Walkers::default();
        all.iter().for_each(|&r| w.put(r));
        for round in 0..500u32 {
            let k = (round * 37 % 200) as usize;
            let r = place(k as u32);
            w.take(all[k]);
            w.put(r);
            all[k] = r;
            let (x, y) = r.x;
            let cells = [(x, r.y.0), (y + 1, r.y.0), (x - 1, r.y.1 + 1)];
            assert_eq!(w.over(&cells), scan(&all, &cells));
        }
    }
}
