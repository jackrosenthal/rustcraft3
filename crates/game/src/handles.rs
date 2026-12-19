//! The handle table: every object a script can reference.

use crate::collections::HashMap;

/// Handle ids start here, as GetHandleId shows in the original.
pub const HANDLE_BASE: u32 = 0x10_0000;

/// Ids of objects no script has been given start here, apart from the handles: the
/// original gives such an object no handle (read: a save's hidden gold mine under a
/// haunted mine has none, nor the art the engine shows, as the haunted mine's circles
/// and the creeps' auras, and the handles after them follow on without a gap).
pub const UNSEEN_BASE: u32 = 0x7000_0000;

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Handles<T> {
    objects: Slab<T>,
    /// Freed ids, the last freed taken first (measured: locations removed in the
    /// order a, c, b give their ids back as b, c, a).
    free: Vec<u32>,
    /// Ids of removed objects that scripts may still hold, in the order removed; each
    /// is freed once a sweep finds no script value referring to it, as the original
    /// frees a handle only when its references are gone.
    #[serde(default)]
    pending: Vec<u32>,
    next: u32,
    #[serde(default = "unseen_base")]
    next_unseen: u32,
    /// The handles given to unseen objects as scripts first had them: each handle's
    /// object's id, and each such object's handle.
    #[serde(default)]
    aliases: HashMap<u32, u32>,
    #[serde(default)]
    handle_of: HashMap<u32, u32>,
    /// When each handle was last given, in order (the original keeps its handles'
    /// rows so, a reused handle's after those given before it: read, Forestwalk's test
    /// map's save at 2.5 seconds, the melee timer's first force in the crypt's event
    /// data's freed handle 0x100f61 listed after the crypt's 0x100f62).
    #[serde(default)]
    given: HashMap<u32, u64>,
    #[serde(default)]
    given_count: u64,
    /// The handles of each of the few kinds walked every step or frame (timers, text
    /// tags, effects, lightning...: `Kinded`), in handle order, so those walks skip a
    /// map's thousands of other objects (MiniRPG's leaked locations made them most of a
    /// phone's step).
    #[serde(skip)]
    kinds: Vec<std::collections::BTreeSet<u32>>,
}

/// An object's kind among those `Handles` lists apart (`Handles::of_kind`), if any.
pub trait Kinded {
    fn kind(&self) -> Option<usize>;
}


/// The objects by id: a handle's at its place past `HANDLE_BASE`, an unseen object's
/// past `UNSEEN_BASE`, any other in a map (a lookup by index: the game asks for its
/// objects thousands of times a step).  Walked in id order.
#[derive(serde::Serialize, serde::Deserialize)]
struct Slab<T> {
    handles: Vec<Option<T>>,
    unseen: Vec<Option<T>>,
    other: std::collections::BTreeMap<u32, T>,
    count: usize,
}

impl<T> Default for Slab<T> {
    fn default() -> Self {
        Slab { handles: Vec::new(), unseen: Vec::new(), other: Default::default(), count: 0 }
    }
}

impl<T> Slab<T> {
    fn place(id: u32) -> (u8, usize) {
        if id >= UNSEEN_BASE {
            (1, (id - UNSEEN_BASE) as usize)
        } else if id >= HANDLE_BASE && id - HANDLE_BASE < 0x400_0000 {
            (0, (id - HANDLE_BASE) as usize)
        } else {
            (2, 0)
        }
    }

    fn insert(&mut self, id: u32, v: T) -> Option<T> {
        let old = match Self::place(id) {
            (2, _) => self.other.insert(id, v),
            (k, i) => {
                let vec = if k == 0 { &mut self.handles } else { &mut self.unseen };
                if vec.len() <= i {
                    vec.resize_with(i + 1, || None);
                }
                vec[i].replace(v)
            }
        };
        if old.is_none() {
            self.count += 1;
        }
        old
    }

    fn remove(&mut self, id: &u32) -> Option<T> {
        let old = match Self::place(*id) {
            (0, i) => self.handles.get_mut(i).and_then(Option::take),
            (1, i) => self.unseen.get_mut(i).and_then(Option::take),
            _ => self.other.remove(id),
        };
        if old.is_some() {
            self.count -= 1;
        }
        old
    }

    #[inline]
    fn get(&self, id: &u32) -> Option<&T> {
        match Self::place(*id) {
            (0, i) => self.handles.get(i)?.as_ref(),
            (1, i) => self.unseen.get(i)?.as_ref(),
            _ => self.other.get(id),
        }
    }

    #[inline]
    fn get_mut(&mut self, id: &u32) -> Option<&mut T> {
        match Self::place(*id) {
            (0, i) => self.handles.get_mut(i)?.as_mut(),
            (1, i) => self.unseen.get_mut(i)?.as_mut(),
            _ => self.other.get_mut(id),
        }
    }

    fn iter(&self) -> impl Iterator<Item = (u32, &T)> {
        fn ids<T>(base: u32, v: &[Option<T>]) -> impl Iterator<Item = (u32, &T)> {
            v.iter().enumerate().filter_map(move |(i, o)| o.as_ref().map(|o| (base + i as u32, o)))
        }
        self.other.iter().map(|(&h, o)| (h, o)).chain(ids(HANDLE_BASE, &self.handles)).chain(ids(UNSEEN_BASE, &self.unseen))
    }

    fn iter_mut(&mut self) -> impl Iterator<Item = (u32, &mut T)> {
        fn ids<T>(base: u32, v: &mut [Option<T>]) -> impl Iterator<Item = (u32, &mut T)> {
            v.iter_mut().enumerate().filter_map(move |(i, o)| o.as_mut().map(|o| (base + i as u32, o)))
        }
        self.other.iter_mut().map(|(&h, o)| (h, o)).chain(ids(HANDLE_BASE, &mut self.handles)).chain(ids(UNSEEN_BASE, &mut self.unseen))
    }

    fn len(&self) -> usize {
        self.count
    }
}

fn unseen_base() -> u32 {
    UNSEEN_BASE
}

impl<T> Default for Handles<T> {
    fn default() -> Self {
        Handles { objects: Slab::default(), free: Vec::new(), pending: Vec::new(), next: HANDLE_BASE, next_unseen: UNSEEN_BASE, aliases: HashMap::default(), handle_of: HashMap::default(), given: HashMap::default(), given_count: 0, kinds: Vec::new() }
    }
}

impl<T: Kinded> Handles<T> {
    pub fn insert(&mut self, v: T) -> u32 {
        let id = self.take_id();
        self.note_kind(id, &v);
        self.objects.insert(id, v);
        id
    }

    fn note_kind(&mut self, id: u32, v: &T) {
        if let Some(k) = v.kind() {
            if self.kinds.len() <= k {
                self.kinds.resize_with(k + 1, Default::default);
            }
            self.kinds[k].insert(id);
        }
    }

    fn forget_kind(&mut self, id: u32, v: &Option<T>) {
        if let Some(k) = v.as_ref().and_then(|v| v.kind()) {
            if let Some(set) = self.kinds.get_mut(k) {
                set.remove(&id);
            }
        }
    }

    /// The objects of a kind (`Kinded`), in handle order.
    pub fn of_kind(&self, k: usize) -> impl Iterator<Item = (u32, &T)> {
        self.kinds.get(k).into_iter().flatten().filter_map(|&h| self.objects.get(&h).map(|o| (h, o)))
    }

    /// Each object of a kind, in handle order, changed by `f`.
    pub fn for_kind_mut(&mut self, k: usize, mut f: impl FnMut(u32, &mut T)) {
        let Some(set) = self.kinds.get(k) else { return };
        for &h in set {
            if let Some(o) = self.objects.get_mut(&h) {
                f(h, o);
            }
        }
    }

    /// The next handle: the last freed, or a new one.
    fn take_id(&mut self) -> u32 {
        let id = match self.free.pop() {
            Some(id) => id,
            None => {
                let id = self.next;
                self.next += 1;
                id
            }
        };
        self.mark_given(id);
        id
    }

    fn mark_given(&mut self, h: u32) {
        self.given.insert(h, self.given_count);
        self.given_count += 1;
    }

    /// Where a handle stands among those given, the earlier first.
    pub fn given_order(&self, h: u32) -> (u64, u32) {
        (self.given.get(&h).copied().unwrap_or(0), h)
    }

    /// The handle scripts know an object by: its id, or for an unseen object the
    /// handle it is given as a script first has it.
    pub fn handle(&mut self, id: u32) -> u32 {
        if id < UNSEEN_BASE {
            return id;
        }
        if let Some(&h) = self.handle_of.get(&id) {
            return h;
        }
        let h = self.take_id();
        self.aliases.insert(h, id);
        self.handle_of.insert(id, h);
        h
    }

    /// Gives an unseen object a handle chosen for it (as a loaded game's), taking the
    /// handle out of those free or awaiting a sweep.
    pub fn alias(&mut self, h: u32, id: u32) {
        self.free.retain(|&f| f != h);
        self.pending.retain(|&f| f != h);
        if h >= self.next {
            // The ids between stay unused, as the original's table has them free.
            self.free.extend(self.next..h);
            self.next = h + 1;
        }
        self.aliases.insert(h, id);
        self.handle_of.insert(id, h);
        self.mark_given(h);
    }

    /// The object a script's handle names (an unseen object's under its own id).
    pub fn resolve(&self, h: u32) -> u32 {
        self.aliases.get(&h).copied().unwrap_or(h)
    }

    /// Whether a script's handle stands for an unseen object.
    pub fn is_alias(&self, h: u32) -> bool {
        self.aliases.contains_key(&h)
    }

    /// The handle an object was given, if scripts have had it.
    pub fn known_handle(&self, id: u32) -> Option<u32> {
        if id < UNSEEN_BASE { Some(id) } else { self.handle_of.get(&id).copied() }
    }

    /// An object no script has been given, with an id apart from the handles'.
    pub fn insert_unseen(&mut self, v: T) -> u32 {
        let id = self.next_unseen;
        self.next_unseen += 1;
        self.note_kind(id, &v);
        self.objects.insert(id, v);
        id
    }

    /// Skips ids, as handles the original makes before ours would take them.
    pub fn reserve(&mut self, n: u32) {
        self.next += n;
    }

    pub fn remove(&mut self, id: u32) -> Option<T> {
        let v = self.objects.remove(&id);
        self.forget_kind(id, &v);
        // An unseen object's handle, if it was given one, is what scripts hold.
        let id = if id < UNSEEN_BASE {
            id
        } else {
            match self.handle_of.remove(&id) {
                Some(h) => {
                    self.aliases.remove(&h);
                    h
                }
                None => return v,
            }
        };
        if v.is_some() && !self.pending.contains(&id) {
            self.pending.push(id);
        }
        v
    }

    /// Removes an object no script can hold, its handle free at once (the original's
    /// count of its references down to none, `FUN_6f283f40`, `FUN_6f28a300`).
    pub fn release(&mut self, id: u32) -> Option<T> {
        let v = self.objects.remove(&id);
        self.forget_kind(id, &v);
        if v.is_some() {
            self.free.push(id);
        }
        v
    }

    /// Whether any removed id awaits a sweep.
    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Frees the removed ids no script value refers to.
    pub fn sweep(&mut self, referenced: &crate::collections::HashSet<u32>) {
        let (gone, kept): (Vec<u32>, Vec<u32>) = self.pending.iter().copied().partition(|id| !referenced.contains(id));
        self.pending = kept;
        self.free.extend(gone);
    }

    pub fn get(&self, id: u32) -> Option<&T> {
        self.objects.get(&id)
    }

    pub fn get_mut(&mut self, id: u32) -> Option<&mut T> {
        self.objects.get_mut(&id)
    }

    pub fn contains(&self, id: u32) -> bool {
        self.objects.get(&id).is_some()
    }

    /// Every object, in id order.
    pub fn iter(&self) -> impl Iterator<Item = (u32, &T)> {
        self.objects.iter()
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (u32, &mut T)> {
        self.objects.iter_mut()
    }

    /// Ids of removed objects that scripts may still hold.
    pub fn pending(&self) -> &[u32] {
        &self.pending
    }

    /// How many objects there are.
    pub fn len(&self) -> usize {
        self.objects.len()
    }

    pub fn is_empty(&self) -> bool {
        self.objects.len() == 0
    }

    pub fn ids(&self) -> Vec<u32> {
        let mut v: Vec<u32> = self.objects.iter().map(|(h, _)| h).collect();
        v.sort_unstable();
        v
    }
}
