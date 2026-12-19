#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Entity {
    pub index: u32,
    pub generation: u32,
}

struct Slot {
    generation: u32,
    alive: bool,
}

pub struct Entities {
    slots: Vec<Slot>,
    free: Vec<u32>,
}

impl Entities {
    pub fn new() -> Self {
        Self { slots: vec![], free: vec![] }
    }

    pub fn create(&mut self) -> Entity {
        if let Some(i) = self.free.pop() {
            let slot = &mut self.slots[i as usize];
            slot.alive = true;
            Entity { index: i, generation: slot.generation }
        } else {
            let index = self.slots.len() as u32;
            self.slots.push(Slot { generation: 0, alive: true });
            Entity { index, generation: 0 }
        }
    }

    pub fn destroy(&mut self, e: Entity) -> bool {
        if !self.is_alive(e) {
            return false;
        }
        let slot = &mut self.slots[e.index as usize];
        slot.alive = false;
        slot.generation += 1;
        self.free.push(e.index);
        true
    }

    pub fn is_alive(&self, e: Entity) -> bool {
        self.slots
            .get(e.index as usize)
            .is_some_and(|s| s.alive && s.generation == e.generation)
    }
}

const NONE: u32 = u32::MAX;

pub struct SparseSet<T> {
    sparse: Vec<u32>,
    entities: Vec<Entity>,
    data: Vec<T>,
}

impl<T> SparseSet<T> {
    pub fn new() -> Self {
        Self { sparse: vec![], entities: vec![], data: vec![] }
    }

    pub fn insert(&mut self, e: Entity, value: T) {
        let i = e.index as usize;
        if i >= self.sparse.len() {
            self.sparse.resize(i + 1, NONE);
        }
        if self.sparse[i] != NONE {
            let d = self.sparse[i] as usize;
            self.entities[d] = e;
            self.data[d] = value;
        } else {
            self.sparse[i] = self.data.len() as u32;
            self.entities.push(e);
            self.data.push(value);
        }
    }

    pub fn remove(&mut self, e: Entity) -> Option<T> {
        let i = e.index as usize;
        let d = *self.sparse.get(i)?;
        if d == NONE || self.entities[d as usize] != e {
            return None;
        }
        let d = d as usize;
        self.sparse[i] = NONE;
        let last = self.data.len() - 1;
        if d != last {
            let moved = self.entities[last];
            self.sparse[moved.index as usize] = d as u32;
        }
        self.entities.swap_remove(d);
        Some(self.data.swap_remove(d))
    }

    pub fn get(&self, e: Entity) -> Option<&T> {
        let d = *self.sparse.get(e.index as usize)?;
        if d == NONE || self.entities[d as usize] != e {
            return None;
        }
        Some(&self.data[d as usize])
    }

    pub fn get_mut(&mut self, e: Entity) -> Option<&mut T> {
        let d = *self.sparse.get(e.index as usize)?;
        if d == NONE || self.entities[d as usize] != e {
            return None;
        }
        Some(&mut self.data[d as usize])
    }

    pub fn iter(&self) -> impl Iterator<Item = (Entity, &T)> {
        self.entities.iter().copied().zip(self.data.iter())
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (Entity, &mut T)> {
        self.entities.iter().copied().zip(self.data.iter_mut())
    }
}