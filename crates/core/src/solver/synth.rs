//! Synthetic solver instances for T13 and the host tests: deterministic
//! from a seed, shaped like DESIGN 3.1/3.3 (11 tactic families, at most 4
//! candidates each, 8 resources, shared transports, superweapons, unit
//! groups and targets, prerequisites, committed and running actions).
//!
//! Probe-only instance generation, not decision randomness: the bot's own
//! decisions draw from the SDK stream (AGENTS.md "确定性"); here a seed
//! derived from the frame number gives every arm the same instance on the
//! same frame without a host call.

use super::{Candidate, Features, Instance, MAX_CANDIDATES, RESOURCES, State, WINDOWS};

/// Tactic families of DESIGN 3.1: ground main attack, harassment, air
/// strike, amphibious, naval strike, infiltration, superweapon combination,
/// defence/interception, long-range push, scouting, road repair.
pub const FAMILIES: usize = 11;
pub const GROUND: u8 = 0;
pub const HARASS: u8 = 1;
pub const AIR: u8 = 2;
pub const AMPHIBIOUS: u8 = 3;
pub const NAVAL: u8 = 4;
pub const INFILTRATION: u8 = 5;
pub const SUPERWEAPON: u8 = 6;
pub const DEFENSE: u8 = 7;
pub const LONG_RANGE: u8 = 8;
pub const SCOUT: u8 = 9;
pub const ROAD: u8 = 10;

/// Resource positions in [`Candidate::need`].
pub const R_GROUND: usize = 0;
pub const R_AIR: usize = 1;
pub const R_NAVAL: usize = 2;
pub const R_INFANTRY: usize = 3;
pub const R_TRANSPORT: usize = 4;
pub const R_CASH: usize = 5;
pub const R_LINES: usize = 6;
pub const R_SUPER: usize = 7;

/// Exclusive item bits: transports 0..6, superweapons 6..8, unit groups
/// 8..20, targets 20..32.
const TRANSPORT_BITS: (u32, u32) = (0, 6);
const SUPER_BITS: (u32, u32) = (6, 2);
const GROUP_BITS: (u32, u32) = (8, 12);
const TARGET_BITS: (u32, u32) = (20, 12);

/// SplitMix64 (Steele, Lea and Flood 2014): a seed to a stream.
#[derive(Clone, Copy, Debug)]
pub struct Rng(u64);

impl Rng {
    pub const fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in `lo..=hi` (`lo` when `hi < lo`), by multiply-shift.
    pub fn range(&mut self, lo: u32, hi: u32) -> u32 {
        let span = u64::from(hi.saturating_sub(lo)) + 1;
        let r = (self.next_u64() >> 32).wrapping_mul(span) >> 32;
        lo.saturating_add(r as u32)
    }

    /// True with chance `num/den`.
    pub fn chance(&mut self, num: u32, den: u32) -> bool {
        self.range(1, den.max(1)) <= num
    }
}

/// The seed of frame `frame`'s instance with `n` candidates: every arm
/// with the same `n` solves the same instance on the same frame.
pub fn frame_seed(base: u64, frame: i64, n: usize) -> u64 {
    let mut r = Rng::new(base ^ (frame as u64).wrapping_mul(0xA24B_AED4_963E_E407) ^ ((n as u64) << 56));
    r.next_u64()
}

/// Need ranges `(lo, hi)` per family and resource.
const NEED: [[(u32, u32); RESOURCES]; FAMILIES] = {
    const Z: (u32, u32) = (0, 0);
    [
        // ground, air, naval, infantry, transport, cash, lines, super
        [(6, 16), Z, Z, (2, 8), Z, (500, 3000), (0, 2), Z], // ground main
        [(1, 4), (0, 2), Z, (0, 3), Z, (0, 800), Z, Z],     // harassment
        [Z, (3, 8), Z, Z, Z, (0, 1500), (0, 1), Z],         // air strike
        [(3, 8), Z, (1, 4), (2, 6), (1, 3), (500, 2000), Z, Z], // amphibious
        [Z, Z, (3, 8), Z, Z, (0, 1500), (0, 1), Z],         // naval
        [Z, Z, Z, (1, 4), (1, 2), (300, 1500), Z, Z],       // infiltration
        [(2, 8), Z, Z, Z, Z, Z, Z, (1, 2)],                 // superweapon
        [(2, 8), (0, 3), Z, (2, 6), Z, (0, 1500), (0, 2), Z], // defence
        [(2, 6), (0, 2), Z, Z, Z, (500, 2500), (0, 1), Z],  // long range
        [(0, 1), (0, 1), Z, (0, 1), Z, (0, 300), Z, Z],     // scouting
        [(0, 2), Z, Z, (1, 3), (0, 1), (200, 800), Z, Z],   // road repair
    ]
};

/// An instance of `n` candidates (at most [`MAX_CANDIDATES`]) from `seed`.
///
/// Candidate `i` is of family `i % 11` (so at most 3 per family at 32).
/// Each takes 0-2 exclusive items from the family's kinds; an amphibious
/// landing may require an air strike, a ground attack a road repair, an
/// earlier candidate of the same window. With 8 or more candidates one in
/// two instances has a committed action (its needs added to what is
/// available, so the committed set fits) and up to two running ones.
pub fn generate(seed: u64, n: usize) -> Instance {
    let mut r = Rng::new(seed);
    let n = n.min(MAX_CANDIDATES);
    let mut inst = Instance {
        n,
        avail: [
            r.range(20, 40),
            r.range(6, 14),
            r.range(4, 12),
            r.range(10, 30),
            r.range(2, 6),
            r.range(3000, 12000),
            r.range(3, 6),
            r.range(0, 2),
        ],
        own_total: r.range(2000, 20000),
        enemy_total: r.range(2000, 20000),
        ..Instance::default()
    };
    for (i, c) in inst.cands.iter_mut().enumerate().take(n) {
        let family = (i % FAMILIES) as u8;
        let mut need = [0u32; RESOURCES];
        if let Some(ranges) = NEED.get(usize::from(family)) {
            for (slot, (lo, hi)) in need.iter_mut().zip(ranges.iter()) {
                *slot = r.range(*lo, *hi);
            }
        }
        let mut exclusive = 0u32;
        let pick = |r: &mut Rng, (start, count): (u32, u32)| {
            1u32.checked_shl(start + r.range(0, count.saturating_sub(1))).unwrap_or(0)
        };
        match family {
            AMPHIBIOUS | INFILTRATION => exclusive |= pick(&mut r, TRANSPORT_BITS),
            SUPERWEAPON => {
                exclusive |= pick(&mut r, SUPER_BITS);
                if r.chance(1, 2) {
                    exclusive |= pick(&mut r, SUPER_BITS);
                }
            }
            _ => {}
        }
        if need.get(R_GROUND).is_some_and(|g| *g > 0) && r.chance(1, 3) {
            exclusive |= pick(&mut r, GROUP_BITS);
        }
        if family != DEFENSE && family != SCOUT && family != ROAD && r.chance(1, 3) {
            exclusive |= pick(&mut r, TARGET_BITS);
        }
        *c = Candidate {
            family,
            window: r.range(0, WINDOWS as u32 - 1) as u8,
            sector: r.range(0, 5) as u8,
            state: State::Fresh,
            need,
            exclusive,
            requires: 0,
            f: Features {
                force: r.range(10, 100),
                defense: r.range(0, 80),
                reserve: r.range(0, 100),
                pin: r.range(0, 40),
                gain: r.range(200, 3000),
                fail: r.range(0, 800),
                exposure: r.range(50, 1500),
            },
        };
    }
    // Prerequisites: an earlier candidate of the same window.
    for i in 0..n {
        let Some(&me) = inst.cands.get(i) else { break };
        let wants = match me.family {
            AMPHIBIOUS => Some(AIR),
            GROUND => Some(ROAD),
            _ => None,
        };
        let Some(want) = wants else { continue };
        if !r.chance(1, 2) {
            continue;
        }
        let found = inst
            .cands
            .iter()
            .take(i)
            .position(|c| c.family == want && c.window == me.window);
        if let (Some(k), Some(c)) = (found, inst.cands.get_mut(i)) {
            c.requires |= 1 << k;
        }
    }
    if n >= 8 {
        // A committed action: one without prerequisites, its needs added
        // to what is available.
        if r.chance(1, 2) {
            let k = r.range(0, n as u32 - 1) as usize;
            if let Some(c) = inst.cands.get_mut(k) {
                c.requires = 0;
                c.state = State::Committed;
                let need = c.need;
                for (a, x) in inst.avail.iter_mut().zip(need.iter()) {
                    *a = a.saturating_add(*x);
                }
            }
        }
        for _ in 0..r.range(0, 2) {
            let k = r.range(0, n as u32 - 1) as usize;
            if let Some(c) = inst.cands.get_mut(k)
                && c.state == State::Fresh
            {
                c.state = State::Running;
            }
        }
    }
    inst
}
