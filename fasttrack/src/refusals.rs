/// How long a refusal is remembered, frames.
const REFUSE_MEMORY: i32 = 1800;
const REFUSALS: usize = 64;

#[derive(Clone, Copy)]
struct Refusal {
    unit: i64,
    target: i64,
    command: i32,
    n: u8,
    frame: i32,
}

const REFUSAL_EMPTY: Refusal = Refusal {
    unit: 0,
    target: 0,
    command: 0,
    n: 0,
    frame: 0,
};

pub struct History {
    refused: [Refusal; REFUSALS],
    ref_next: usize,
    slots: crate::logic::UnitSlots,
    until: i32,
}

impl History {
    pub const EMPTY: Self = Self {
        refused: [REFUSAL_EMPTY; REFUSALS],
        ref_next: 0,
        slots: crate::logic::UnitSlots::EMPTY,
        until: 0,
    };

    pub fn note(&mut self, unit: i64, target: i64, command: i32, frame: i32) {
        // Overwrites may leave a conservative upper bound. Never skip a live entry.
        self.until = self.until.max(frame.saturating_add(REFUSE_MEMORY));
        for i in self.slots.candidates(unit) {
            let r = &mut self.refused[i];
            if r.unit == unit && r.target == target && r.command == command {
                r.n = r.n.saturating_add(1);
                r.frame = frame;
                return;
            }
        }
        self.slots
            .replace(self.ref_next, self.refused[self.ref_next].unit, unit);
        self.refused[self.ref_next] = Refusal {
            unit,
            target,
            command,
            n: 1,
            frame,
        };
        self.ref_next = (self.ref_next + 1) % REFUSALS;
    }

    /// Refusals of this order within `REFUSE_MEMORY`.
    pub fn count(&self, unit: i64, target: i64, command: i32, frame: i32) -> u8 {
        if frame >= self.until && frame != i32::MAX {
            return 0;
        }
        self.slots
            .candidates(unit)
            .map(|i| &self.refused[i])
            .find(|r| {
                r.unit == unit
                    && r.target == target
                    && r.command == command
                    && frame - r.frame < REFUSE_MEMORY
            })
            .map_or(0, |r| r.n)
    }
}

#[test]
fn retry_then_block_until_expiry_even_after_wrap() {
    let mut h = History::EMPTY;
    assert_eq!(h.count(1, 2, 3, 0), 0);
    for i in 0..REFUSALS {
        h.note(i as i64 + 10, 2, 3, 1);
    }
    h.note(1, 2, 3, 2);
    assert_eq!(h.count(1, 2, 3, 3), 1);
    h.note(1, 2, 3, 4);
    assert_eq!(h.count(1, 2, 3, 1803), 2);
    assert_eq!(h.count(1, 2, 4, 5), 0);
    assert_eq!(h.count(1, 2, 3, 1804), 0);
}

#[test]
fn collisions_keep_distinct_targets_commands_and_last_slot() {
    let mut h = History::EMPTY;
    for i in 0..64 {
        h.note(65, i + 1, 3, 1);
    }
    h.note(65, 64, 3, 2);
    h.note(1, 64, 3, 3);
    assert_eq!(h.count(65, 1, 3, 4), 0);
    assert_eq!(h.count(65, 64, 3, 4), 2);
    assert_eq!(h.count(1, 64, 3, 4), 1);
    assert_eq!(h.count(65, 64, 4, 4), 0);
}
