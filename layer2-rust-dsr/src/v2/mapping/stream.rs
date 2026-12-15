//! The seeded generator the mappings (and their benches) draw from.

/// `SplitMix64`: a 64-bit counter through a fixed mixer. Written here, not
/// taken from a crate, so the stream never changes with a dependency.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stream {
    state: u64,
}

impl Stream {
    /// A stream for `seed` within `domain`, so one seed gives unrelated
    /// streams per use.
    #[must_use]
    pub fn new(seed: u64, domain: u64) -> Self {
        let mut stream = Self {
            state: seed ^ domain,
        };
        stream.next_u64();
        stream
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = self.state;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        mixed ^ (mixed >> 31)
    }

    /// Uniform in `0..bound` by multiply-high (bias below `bound` / 2^64).
    ///
    /// # Panics
    /// If `bound` is zero.
    pub fn below(&mut self, bound: usize) -> usize {
        assert!(bound > 0, "below needs a positive bound");
        let wide = u128::from(self.next_u64()) * bound as u128;
        usize::try_from(wide >> 64).expect("the product's high half is below bound")
    }

    /// Uniform in [-1, 1) on a 2^-23 grid: exact in f32, no transcendental.
    pub fn symmetric(&mut self) -> f32 {
        let grid = (self.next_u64() >> 40) as f32;
        grid / 8_388_608.0 - 1.0
    }

    /// Fisher-Yates.
    pub fn shuffle<T>(&mut self, items: &mut [T]) {
        for last in (1..items.len()).rev() {
            let pick = self.below(last + 1);
            items.swap(last, pick);
        }
    }
}
