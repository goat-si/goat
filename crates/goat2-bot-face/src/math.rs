// Parity-Pair: packages/bot-face/src/engine/math.ts
//! Small calculations both engines share. Every operation matches `packages/bot-face/src/engine/math.ts` step for step,
//! so the same seed gives the same motion in both languages.

use std::f64::consts::PI;

pub(crate) const RAD: f64 = PI / 180.0;

/// Never panics, whatever the bounds.
pub(crate) fn clamp(value: f64, low: f64, high: f64) -> f64 {
    if value < low {
        low
    } else if value > high {
        high
    } else {
        value
    }
}

/// Input from outside: anything that is not a finite number counts as 0.
pub(crate) fn finite(value: f64) -> f64 {
    if value.is_finite() { value } else { 0.0 }
}

/// Nearest whole number, halves up, also below zero. `f64::round` differs there.
pub(crate) fn nearest(value: f64) -> f64 {
    (value + 0.5).floor()
}

/// The same angle between -180 and 180.
pub(crate) fn wrap_degrees(value: f64) -> f64 {
    value - 360.0 * ((value + 180.0) / 360.0).floor()
}

/// FNV-1a (32 bit) over the UTF-16 units of a bot id, and 1 when that gives 0.
pub(crate) fn hash_seed(seed: &str) -> u64 {
    let hash = seed.encode_utf16().fold(2_166_136_261_u32, |hash, unit| {
        (hash ^ u32::from(unit)).wrapping_mul(16_777_619)
    });
    u64::from(hash.max(1))
}

/// Multiplicative generator modulo 2^31 - 1. A multiple of the modulus would give 0 for ever, so it counts as 1.
#[derive(Debug, Clone)]
pub(crate) struct Random {
    seed: u64,
}

impl Random {
    pub(crate) fn new(seed: u64) -> Self {
        Self {
            seed: (seed % 2_147_483_647).max(1),
        }
    }

    pub(crate) fn between(&mut self, low: f64, high: f64) -> f64 {
        self.seed = self.seed * 16_807 % 2_147_483_647;
        low + (high - low) * self.seed as f64 / 2_147_483_647.0
    }
}

/// A value that follows its target like a damped spring.
#[derive(Debug, Clone)]
pub(crate) struct Spring {
    pub(crate) at: f64,
    pub(crate) target: f64,
    pub(crate) speed: f64,
    frequency: f64,
    damping: f64,
    /// Closer than this to the target, and slow, counts as arrived.
    near: f64,
}

impl Spring {
    pub(crate) fn new([frequency, damping]: [f64; 2], near: f64) -> Self {
        Self {
            at: 0.0,
            target: 0.0,
            speed: 0.0,
            frequency,
            damping,
            near,
        }
    }

    pub(crate) fn step(&mut self, seconds: f64) {
        let w = self.frequency;
        self.speed +=
            (-2.0 * self.damping * w * self.speed - w * w * (self.at - self.target)) * seconds;
        self.at += self.speed * seconds;
    }

    pub(crate) fn settled(&self) -> bool {
        (self.at - self.target).abs() < self.near && self.speed.abs() < self.near * 10.0
    }

    /// Jumps to a value and stays there.
    pub(crate) fn place(&mut self, at: f64) {
        self.at = at;
        self.target = at;
        self.speed = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The expected numbers come from running reference/engine.js (branch ref/bot-face-3d) in Node.

    #[test]
    fn random_sequence_matches_the_reference() {
        let mut random = Random::new(77);
        let seeds = [(); 6].map(|()| {
            random.between(0.0, 1.0);
            random.seed
        });
        assert_eq!(
            seeds,
            [
                1_294_139,
                275_757_703,
                390_004_095,
                678_734_021,
                49_558_083,
                1_846_529_592
            ]
        );
    }

    #[test]
    fn a_seed_at_a_multiple_of_the_modulus_keeps_going() {
        assert_eq!(hash_seed("9ooytm") % 2_147_483_647, 0);
        let mut random = Random::new(hash_seed("9ooytm"));
        random.between(0.0, 1.0);
        assert_eq!(random.seed, 16_807);
    }

    #[test]
    fn springs_match_the_reference() {
        let mut spring = Spring::new([21.0, 1.0 - 0.5 * 0.45], 0.02);
        spring.target = 20.0;
        let expected = [
            (17.256_863_719_476_804, 82.071_075_356_648_62),
            (20.283_866_440_729_632, -0.941_320_828_411_671_2),
            (20.031_363_074_393_96, -1.024_956_081_335_602_5),
            (19.996_057_830_018_717, 0.023_635_465_102_293_102),
        ];
        for (at, speed) in expected {
            for _ in 0..30 {
                spring.step(1.0 / 240.0);
            }
            assert!((spring.at - at).abs() < 1e-9);
            assert!((spring.speed - speed).abs() < 1e-9);
        }
    }

    #[test]
    fn seeds_hash_utf16_units() {
        assert_eq!(hash_seed(""), 2_166_136_261);
        // Published FNV-1a values, where bytes and UTF-16 units agree.
        assert_eq!(hash_seed("a"), 0xe40c_292c);
        assert_eq!(hash_seed("foobar"), 0xbf9c_f968);
        // One unit above 255 is one round, and a character outside the basic plane is two.
        let rounds = |units: &[u32]| {
            units.iter().fold(2_166_136_261_u32, |hash, unit| {
                (hash ^ unit).wrapping_mul(16_777_619)
            })
        };
        assert_eq!(hash_seed("염"), u64::from(rounds(&[0xc5fc])));
        assert_eq!(hash_seed("🐐"), u64::from(rounds(&[0xd83d, 0xdc10])));
    }

    #[test]
    fn rounding_goes_up_at_halves() {
        assert_eq!([-2.5, -0.5, 0.5, 2.4].map(nearest), [-2.0, 0.0, 1.0, 2.0]);
        assert_eq!(
            [540.0, -181.0, 180.0, 20.0].map(wrap_degrees),
            [-180.0, 179.0, -180.0, 20.0]
        );
        assert_eq!([f64::NAN, f64::INFINITY, 2.0].map(finite), [0.0, 0.0, 2.0]);
    }
}
