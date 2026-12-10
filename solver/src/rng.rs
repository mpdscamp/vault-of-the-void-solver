//! Bit-exact Rust port of GameMaker Studio 2's WELL512a PRNG and Vault of the Void's
//! battle shuffling (`VaultoftheVoid.exe` @ RVA 0x01548990 SetSeed, 0x01548ab0 NextU32,
//! 0x01548a80 Shuffle_Helper, 0x0141e620 array_shuffle_ext, 0x00368b30 Seed_Set_Battle,
//! 0x00388310 RigAndShuffle).

const WELL512_POLY: u32 = 0xDA44_2D24;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Well512 {
    pub state: [u32; 16],
    pub index: u32,
}

impl Well512 {
    /// Exact match of `WELL512_SetSeed @ RVA 0x01548990` (in-place `shr eax, 16` each step).
    pub fn from_seed(seed: u32) -> Self {
        let mut state = [0u32; 16];
        let mut x = seed;
        for slot in &mut state {
            x = x.wrapping_mul(0x343FD).wrapping_add(0x269EC3) >> 16;
            *slot = x;
        }
        Self { state, index: 0 }
    }

    /// Exact match of `gml_Script_Seed_Set_Battle @ RVA 0x00368b30`:
    /// `random_set_seed(PLAYERRUN.seed + ROOM.data.seedbump + player.battle_round + bump)`.
    pub fn from_battle_seed(run_seed: i64, room_seedbump: i64, battle_round: i32, bump: i32) -> Self {
        let s = run_seed
            .wrapping_add(room_seedbump)
            .wrapping_add(battle_round as i64)
            .wrapping_add(bump as i64);
        // GameMaker converts f64 seed to u32 via truncation/wrapping for WELL512_SetSeed
        Self::from_seed(s as u32)
    }

    pub fn from_live(state: [u32; 16], index: u32) -> Self {
        Self {
            state,
            index: index & 15,
        }
    }

    /// Exact match of `WELL512_NextU32 @ RVA 0x01548ab0` in `VaultoftheVoid.exe`.
    #[inline]
    pub fn next_u32(&mut self) -> u32 {
        let idx = (self.index & 15) as usize;
        let a = self.state[idx];
        let c0 = self.state[(idx.wrapping_add(13)) & 15]; // (index - 3) & 15
        let c = a ^ c0 ^ (a << 16) ^ (c0 << 15);
        let b0 = self.state[(idx.wrapping_add(9)) & 15]; // (index - 7) & 15
        let b = b0 ^ (b0 >> 11);
        let new_a = c ^ b;
        self.state[idx] = new_a;
        let d = new_a ^ ((new_a << 5) & WELL512_POLY);
        let new_idx = (idx.wrapping_add(15)) & 15; // (index - 1) & 15
        self.index = new_idx as u32;
        let old_prev = self.state[new_idx];
        let r9 = (((b << 10) ^ c) << 16) ^ old_prev;
        let res = old_prev ^ (r9 << 2) ^ d ^ c;
        self.state[new_idx] = res;
        res
    }

    /// Exact match of `Shuffle_Helper @ RVA 0x01548a80`:
    /// ALWAYS calls `WELL512_NextU32()` before taking `% n` (even when `n == 1`!).
    #[inline]
    pub fn next_mod(&mut self, n: usize) -> usize {
        if n == 0 {
            return 0;
        }
        let r = self.next_u32() as usize;
        if n == 1 {
            0
        } else {
            r % n
        }
    }

    /// Exact match of GameMaker's `array_shuffle_ext` (`0x0141e620`) and `ds_list_shuffle` (`0x01411910`):
    /// for any non-empty slice (including `len == 1`, which still consumes 16 RNG draws!),
    /// performs `8 * len` random swaps of `(next_mod(len), next_mod(len))`.
    pub fn gm_shuffle<T>(&mut self, slice: &mut [T]) {
        let n = slice.len();
        if n == 0 {
            return;
        }
        for _ in 0..(n * 8) {
            let i = self.next_mod(n);
            let j = self.next_mod(n);
            slice.swap(i, j);
        }
    }

    /// Exact match of `gml_Script_RigAndShuffle @ RVA 0x00388310`:
    /// 1. Partition `items` into `rigged` and `unrigged` preserving order.
    /// 2. Call `array_shuffle_ext(rigged)` FIRST.
    /// 3. Call `array_shuffle_ext(unrigged)` SECOND.
    /// 4. Rebuild `items = rigged + unrigged`.
    pub fn rig_and_shuffle<T, F>(&mut self, items: &mut Vec<T>, mut is_rigged: F)
    where
        F: FnMut(&T) -> bool,
    {
        if items.is_empty() {
            return;
        }
        let mut rigged = Vec::new();
        let mut unrigged = Vec::new();
        for item in items.drain(..) {
            if is_rigged(&item) {
                rigged.push(item);
            } else {
                unrigged.push(item);
            }
        }
        self.gm_shuffle(&mut rigged);
        self.gm_shuffle(&mut unrigged);
        items.extend(rigged);
        items.extend(unrigged);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn well512_seed_matches_live_votv_state() {
        // Real live seed + state[0..4] captured from VaultoftheVoid.exe (PID 30448)!
        let rng = Well512::from_seed(2816845166);
        assert_eq!(rng.index, 0);
        assert_eq!(rng.state[0..4], [63664, 11330, 37037, 55449]);

        // Second live seed captured from VaultoftheVoid.exe!
        let rng2 = Well512::from_seed(854929786);
        assert_eq!(rng2.state[0..4], [7385, 24154, 13379, 43728]);
    }

    #[test]
    fn gm_shuffle_len_1_advances_well512_by_16_calls() {
        let mut r1 = Well512::from_seed(12345);
        let mut r2 = Well512::from_seed(12345);
        let mut single = vec![42];
        r1.gm_shuffle(&mut single);
        for _ in 0..16 {
            r2.next_u32();
        }
        assert_eq!(single, vec![42]);
        assert_eq!(r1, r2, "len==1 shuffle must consume 16 WELL512 calls to match array_shuffle_ext");
    }

    #[test]
    fn rig_and_shuffle_shuffles_rigged_and_unrigged_separately() {
        let mut r1 = Well512::from_seed(854929786);
        let mut r2 = Well512::from_seed(854929786);
        let mut pile = vec!["R1", "N1", "N2", "R2", "N3", "N4"];
        r1.rig_and_shuffle(&mut pile, |s| s.starts_with('R'));

        // Manual exact RigAndShuffle
        let mut rigged = vec!["R1", "R2"];
        let mut unrigged = vec!["N1", "N2", "N3", "N4"];
        r2.gm_shuffle(&mut rigged);
        r2.gm_shuffle(&mut unrigged);
        let mut expected = rigged;
        expected.extend(unrigged);

        assert_eq!(pile, expected);
        assert_eq!(r1, r2);
        // Must put rigged cards first
        assert!(pile[0].starts_with('R') && pile[1].starts_with('R'));
    }

    #[test]
    fn battle_seed_matches_seed_set_battle_formula() {
        let r1 = Well512::from_battle_seed(1_000_000, 42, 3, 0);
        let r2 = Well512::from_seed(1_000_045);
        assert_eq!(r1, r2);
    }
}
