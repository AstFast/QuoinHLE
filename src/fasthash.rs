//! A small non-cryptographic hasher for the host's internal tables.
//!
//! The standard library's default hasher is SipHash-1-3: it is the right default for anything a
//! guest can aim at, and the wrong one for the maps on the host's own hot path, where every key
//! is an internal address, id or interned label and every lookup runs tens of thousands of times
//! a second. These tables are never iterated in key order and never exposed to guest input in a
//! way that matters, so the cheaper word-at-a-time mixer is enough.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};

/// Multiply-xor-rotate, one word per step (the "Fx" style mixer used by rustc).
const SEED: u64 = 0x517c_c1b7_2722_0a95;

#[derive(Default, Clone, Copy)]
pub(crate) struct FxHasher {
    hash: u64,
}

impl FxHasher {
    #[inline]
    fn add(&mut self, word: u64) {
        self.hash = (self.hash.rotate_left(5) ^ word).wrapping_mul(SEED);
    }
}

impl Hasher for FxHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.hash
    }

    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let mut rest = bytes;
        while rest.len() >= 8 {
            let word = u64::from_ne_bytes(rest[..8].try_into().unwrap());
            self.add(word);
            rest = &rest[8..];
        }
        if rest.len() >= 4 {
            let word = u32::from_ne_bytes(rest[..4].try_into().unwrap()) as u64;
            self.add(word);
            rest = &rest[4..];
        }
        if rest.len() >= 2 {
            let word = u16::from_ne_bytes(rest[..2].try_into().unwrap()) as u64;
            self.add(word);
            rest = &rest[2..];
        }
        if let Some(&byte) = rest.first() {
            self.add(byte as u64);
        }
    }

    #[inline]
    fn write_u8(&mut self, i: u8) {
        self.add(i as u64);
    }

    #[inline]
    fn write_u16(&mut self, i: u16) {
        self.add(i as u64);
    }

    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.add(i as u64);
    }

    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.add(i);
    }

    #[inline]
    fn write_usize(&mut self, i: usize) {
        self.add(i as u64);
    }
}

pub(crate) type FxHashMap<K, V> = HashMap<K, V, BuildHasherDefault<FxHasher>>;
pub(crate) type FxHashSet<K> = HashSet<K, BuildHasherDefault<FxHasher>>;
