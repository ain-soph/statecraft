//! Two independent clocks. GameSpeed is the internal delay index, so the
//! Faster slider position (5) reads as 1. Network games can override FPS.
pub fn fps(speed: i64, network: i32) -> i32 {
    if network > 0 {
        return network.min(240);
    }
    match speed {
        0 => 60,
        1 => 45,
        2 => 30,
        3 => 20,
        4 => 15,
        5 => 12,
        8 => 90,
        _ => 10,
    }
}

#[derive(Clone, Copy, Default)]
pub struct Exposure {
    pub movement: i32,
    pub fire: i32,
    first_until: i32,
}

impl Exposure {
    pub const EMPTY: Self = Self { movement: 0, fire: 0, first_until: 0 };

    pub fn moved(&mut self, now: i32, rate: i32) {
        self.movement = now.saturating_add(5 * rate);
        self.first_until = 0;
    }

    pub fn shot(&mut self, now: i32, rate: i32) {
        let until = now.saturating_add(5 * rate);
        if now < self.first_until || now < self.fire {
            self.fire = until;
        }
        self.first_until = until;
    }

    pub fn exposed(self, now: i32) -> bool {
        now < self.movement || now < self.fire
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn movement_and_fire() {
        for (speed, rate) in [(1, 45), (0, 60)] {
            assert_eq!(fps(speed, 0), rate);
            let mut e = Exposure::EMPTY;
            e.moved(0, rate);
            assert!(e.exposed(4 * rate));
            assert!(!e.exposed(5 * rate));
            assert!(!e.exposed(6 * rate));
            e.shot(7 * rate, rate);
            assert!(!e.exposed(7 * rate));
            e.shot(12 * rate, rate);
            assert!(!e.exposed(12 * rate));
            e.shot(13 * rate, rate);
            assert!(e.exposed(13 * rate));
            assert!(e.exposed(17 * rate));
            assert!(!e.exposed(18 * rate));
            assert!(!e.exposed(19 * rate));
        }
        assert_eq!(fps(1, 60), 60);
    }

    #[test]
    fn stationary_pair_and_refresh() {
        let r = 45;
        let mut e = Exposure::EMPTY;
        e.shot(0, r);
        e.moved(r, r);
        e.shot(2 * r, r);
        assert_eq!(e.fire, 0);
        e.shot(3 * r, r);
        e.shot(7 * r, r);
        assert!(e.exposed(12 * r - 1));
        assert!(!e.exposed(12 * r));
        e.shot(12 * r, r);
        assert!(!e.exposed(12 * r));
    }

    #[test]
    fn either_clock_can_outlast_the_other() {
        for r in [45, 60] {
            let mut e = Exposure::EMPTY;
            e.moved(0, r);
            e.shot(r, r);
            e.shot(2 * r, r);
            assert!(e.exposed(6 * r));
            assert!(!e.exposed(7 * r));
            let mut e = Exposure::EMPTY;
            e.shot(r, r);
            e.shot(2 * r, r);
            e.moved(4 * r, r);
            assert!(e.exposed(7 * r));
            assert!(!e.exposed(9 * r));
        }
    }
}
