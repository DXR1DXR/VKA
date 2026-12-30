#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepeatMode {
    Off,
    All,
    One,
}

#[derive(Debug, Clone)]
pub struct PlayQueue {
    order: Vec<usize>,
    pos: usize,
    shuffle: bool,
    repeat: RepeatMode,
    rng: u64,
}

impl PlayQueue {
    pub fn new(len: usize, seed: u64) -> Self {
        Self {
            order: (0..len).collect(),
            pos: 0,
            shuffle: false,
            repeat: RepeatMode::Off,
            rng: if seed == 0 {
                0x9E37_79B9_7F4A_7C15
            } else {
                seed
            },
        }
    }

    pub fn current(&self) -> Option<usize> {
        self.order.get(self.pos).copied()
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn remaining(&self) -> usize {
        if self.order.is_empty() {
            0
        } else {
            self.order.len().saturating_sub(self.pos + 1)
        }
    }

    pub fn extend(&mut self, added: usize) {
        if added == 0 {
            return;
        }
        let start = self.order.len();
        let end = start + added;
        self.order.extend(start..end);
        if self.shuffle {
            let from = (self.pos + 1).min(end);
            if end - from > 1 {
                for i in (from + 1..end).rev() {
                    let j = from + (self.next_u64() as usize) % (i - from + 1);
                    self.order.swap(i, j);
                }
            }
        }
    }

    pub fn repeat(&self) -> RepeatMode {
        self.repeat
    }

    pub fn set_repeat(&mut self, mode: RepeatMode) {
        self.repeat = mode;
    }

    pub fn is_shuffled(&self) -> bool {
        self.shuffle
    }

    pub fn set_shuffle(&mut self, enabled: bool) {
        if enabled == self.shuffle {
            return;
        }
        let cur = self.current();
        self.shuffle = enabled;

        if self.order.is_empty() {
            return;
        }

        if enabled {
            self.shuffle_order();
            if let Some(track) = cur {
                if let Some(idx) = self.order.iter().position(|&t| t == track) {
                    self.order.swap(0, idx);
                }
            }
            self.pos = 0;
        } else {
            self.order.sort_unstable();
            self.pos = cur.unwrap_or(0);
        }
    }

    pub fn jump_to(&mut self, track_index: usize) -> Option<usize> {
        let idx = self.order.iter().position(|&t| t == track_index)?;
        self.pos = idx;
        Some(track_index)
    }

    pub fn insert_next(&mut self, track_index: usize) {
        if self.order.is_empty() {
            self.order.push(track_index);
            self.pos = 0;
            return;
        }
        let target = (self.pos + 1).min(self.order.len());
        if let Some(existing) = self.order.iter().position(|&t| t == track_index) {
            if existing == self.pos || existing == target {
                return;
            }
            self.order.remove(existing);
            if existing < self.pos {
                self.pos -= 1;
            }
            let next_pos = (self.pos + 1).min(self.order.len());
            self.order.insert(next_pos, track_index);
        } else {
            self.order.insert(target, track_index);
        }
    }

    pub fn advance(&mut self) -> Option<usize> {
        let n = self.order.len();
        if n == 0 {
            return None;
        }
        if self.repeat == RepeatMode::One {
            return self.current();
        }
        if self.pos + 1 < n {
            self.pos += 1;
            return self.current();
        }
        match self.repeat {
            RepeatMode::All => {
                if self.shuffle && n > 1 {
                    let last = self.order[self.pos];
                    self.shuffle_order();
                    if self.order[0] == last {
                        let swap_idx = 1 + (self.next_u64() as usize) % (n - 1);
                        self.order.swap(0, swap_idx);
                    }
                }
                self.pos = 0;
                self.current()
            }
            RepeatMode::Off | RepeatMode::One => None,
        }
    }

    pub fn prev(&mut self) -> Option<usize> {
        let n = self.order.len();
        if n == 0 {
            return None;
        }
        if self.repeat == RepeatMode::One {
            return self.current();
        }
        if self.pos > 0 {
            self.pos -= 1;
            return self.current();
        }
        match self.repeat {
            RepeatMode::All => {
                self.pos = n - 1;
                self.current()
            }
            RepeatMode::Off | RepeatMode::One => None,
        }
    }

    fn shuffle_order(&mut self) {
        let n = self.order.len();
        for i in (1..n).rev() {
            let j = (self.next_u64() as usize) % (i + 1);
            self.order.swap(i, j);
        }
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        x
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_queue() {
        let mut q = PlayQueue::new(0, 42);
        assert!(q.is_empty());
        assert_eq!(q.current(), None);
        assert_eq!(q.advance(), None);
        assert_eq!(q.prev(), None);
        assert_eq!(q.jump_to(0), None);
        q.set_shuffle(true);
        q.set_repeat(RepeatMode::All);
        assert_eq!(q.advance(), None);
        assert_eq!(q.prev(), None);
        q.set_shuffle(false);
        assert_eq!(q.current(), None);
    }

    #[test]
    fn single_track_repeat_modes() {
        let mut q = PlayQueue::new(1, 7);
        assert_eq!(q.current(), Some(0));
        assert_eq!(q.advance(), None);
        assert_eq!(q.prev(), None);

        q.set_repeat(RepeatMode::All);
        assert_eq!(q.advance(), Some(0));
        assert_eq!(q.prev(), Some(0));

        q.set_repeat(RepeatMode::One);
        assert_eq!(q.advance(), Some(0));
        assert_eq!(q.prev(), Some(0));
    }

    #[test]
    fn linear_navigation_and_repeat() {
        let mut q = PlayQueue::new(3, 1);
        assert_eq!(q.current(), Some(0));
        assert_eq!(q.prev(), None);
        assert_eq!(q.advance(), Some(1));
        assert_eq!(q.advance(), Some(2));
        assert_eq!(q.advance(), None);
        assert_eq!(q.current(), Some(2));

        q.set_repeat(RepeatMode::All);
        assert_eq!(q.advance(), Some(0));
        assert_eq!(q.prev(), Some(2));

        q.set_repeat(RepeatMode::One);
        assert_eq!(q.advance(), Some(2));
        assert_eq!(q.prev(), Some(2));
    }

    #[test]
    fn shuffle_preserves_current_and_permutes_all() {
        let mut q = PlayQueue::new(6, 0);
        assert_eq!(q.jump_to(3), Some(3));
        assert_eq!(q.jump_to(99), None);

        q.set_shuffle(true);
        assert_eq!(q.current(), Some(3));

        let mut seen = vec![q.current().unwrap()];
        while let Some(track) = q.advance() {
            seen.push(track);
        }
        seen.sort_unstable();
        assert_eq!(seen, vec![0, 1, 2, 3, 4, 5]);

        let last = q.current();
        q.set_shuffle(false);
        assert_eq!(q.order, vec![0, 1, 2, 3, 4, 5]);
        assert_eq!(q.current(), last);
    }

    #[test]
    fn shuffle_repeat_all_avoids_immediate_repeat() {
        let mut q = PlayQueue::new(4, 12345);
        q.set_repeat(RepeatMode::All);
        q.set_shuffle(true);

        for _ in 0..50 {
            let prev = q.current().unwrap();
            let next = q.advance().unwrap();
            assert_ne!(prev, next);
        }
    }

    #[test]
    fn extend_linear_preserves_pos_and_appends() {
        let mut q = PlayQueue::new(3, 9);
        assert_eq!(q.remaining(), 2);
        assert_eq!(q.advance(), Some(1));
        assert_eq!(q.remaining(), 1);
        q.extend(2);
        assert_eq!(q.len(), 5);
        assert_eq!(q.current(), Some(1));
        assert_eq!(q.remaining(), 3);
        assert_eq!(q.advance(), Some(2));
        assert_eq!(q.advance(), Some(3));
        assert_eq!(q.advance(), Some(4));
        assert_eq!(q.advance(), None);
    }

    #[test]
    fn extend_shuffle_keeps_played_and_includes_new() {
        let mut q = PlayQueue::new(3, 42);
        q.set_shuffle(true);
        let first = q.current().unwrap();
        let second = q.advance().unwrap();
        assert_eq!(q.remaining(), 1);

        q.extend(4);
        assert_eq!(q.len(), 7);
        assert_eq!(q.current(), Some(second));
        assert_eq!(q.remaining(), 5);

        let mut rest = vec![];
        while let Some(track) = q.advance() {
            rest.push(track);
        }
        assert_eq!(rest.len(), 5);
        assert!(!rest.contains(&first));
        assert!(!rest.contains(&second));
        for idx in 3..7 {
            assert!(rest.contains(&idx));
        }
    }

    #[test]
    fn insert_next_moves_or_inserts_after_current() {
        let mut q = PlayQueue::new(4, 11);
        assert_eq!(q.current(), Some(0));
        q.insert_next(3);
        assert_eq!(q.advance(), Some(3));
        assert_eq!(q.advance(), Some(1));
        q.insert_next(9);
        assert_eq!(q.advance(), Some(9));
    }
}
