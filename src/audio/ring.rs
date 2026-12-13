//! A bounded single-producer single-consumer queue: what the mixer's command channel is.
//!
//! The device callback is a real-time thread. `std::sync::mpsc` is not usable on it: every `send`
//! allocates a node and every `try_recv` frees one, so the allocator runs *inside* the callback,
//! where a slow path is not slow — it is a dropout. The measurement in `src/test/audio_bench.rs`
//! puts that at 75-218 ns per command, which is small; the problem is that the number is not
//! bounded, because it is whatever the allocator's lock says on that day.
//!
//! So the queue is a fixed array of slots, published with two indices and an acquire/release pair.
//! `push` moves a value into a slot the consumer has already released; `pop` moves it out. Neither
//! allocates, locks, or touches an allocator, and both are wait-free for one producer and one
//! consumer.
//!
//! **Full is a drop, not a block.** The producer is the guest's own thread: blocking it would make
//! a full queue look like a hung emulator. The capacity is 1024 commands against a callback that
//! drains every ~23 ms, so a host that fills it has a bug, and losing the command it could not file
//! is less wrong than stopping the machine. `push` hands the value back so a caller that cares can
//! say so.

use std::cell::UnsafeCell;
use std::mem::MaybeUninit;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

/// How many commands the mixer's queue holds. One second of callbacks is ~43 at the default block
/// size; a pack issues a handful of commands per frame at most.
pub(crate) const CAPACITY: usize = 1024;

struct Ring<T> {
    slots: Box<[UnsafeCell<MaybeUninit<T>>]>,
    /// Index of the next slot to read. Only the consumer writes it.
    head: AtomicUsize,
    /// Index of the next slot to write. Only the producer writes it.
    tail: AtomicUsize,
}

// SAFETY: the two indices partition the slots — the producer only touches `tail & mask`, which is
// provably not live for the consumer (it is at or after `head`), and the consumer only touches
// `head & mask`, which the producer has already published with a release store. `T: Send` is the
// requirement that makes moving a value across the threads sound at all.
unsafe impl<T: Send> Send for Ring<T> {}
unsafe impl<T: Send> Sync for Ring<T> {}

impl<T> Ring<T> {
    fn capacity(&self) -> usize {
        self.slots.len()
    }

    fn mask(&self) -> usize {
        self.slots.len() - 1
    }
}

impl<T> Drop for Ring<T> {
    fn drop(&mut self) {
        // Whatever the consumer never took is still initialised, and dropping the array of
        // `MaybeUninit` would leak it. The indices are read directly: this runs when both ends are
        // gone, so there is no other thread to order against.
        let head = *self.head.get_mut();
        let tail = *self.tail.get_mut();
        let mut at = head;
        while at != tail {
            // SAFETY: every slot between `head` and `tail` was written by `push` and not yet read.
            unsafe {
                (*self.slots[at & self.mask()].get())
                    .assume_init_drop();
            }
            at = at.wrapping_add(1);
        }
    }
}

/// The writing half. Held by whoever issues commands — the guest's thread, in practice.
pub(crate) struct Producer<T> {
    ring: Arc<Ring<T>>,
}

/// The reading half. Held by the mixer, which is on the audio callback.
pub(crate) struct Consumer<T> {
    ring: Arc<Ring<T>>,
}

impl<T> Producer<T> {
    /// File one command, or hand it back when the queue is full. Never blocks, never allocates.
    pub(crate) fn push(&self, value: T) -> Result<(), T> {
        let tail = self.ring.tail.load(Ordering::Relaxed);
        // Acquire: the slot being read below was released by a `pop`, and its contents must not be
        // observed through a stale cache line.
        let head = self.ring.head.load(Ordering::Acquire);
        if tail.wrapping_sub(head) >= self.ring.capacity() {
            return Err(value);
        }
        // SAFETY: `tail - head < capacity`, so this slot is not live for the consumer; the producer
        // is the only writer of `tail`, so no other thread can be writing it either.
        unsafe {
            (*self.ring.slots[tail & self.ring.mask()].get()).write(value);
        }
        // Release: the write above must be visible before the consumer sees the new `tail`.
        self.ring.tail.store(tail.wrapping_add(1), Ordering::Release);
        Ok(())
    }
}

impl<T> Consumer<T> {
    /// The next command, or `None` when there is none.
    pub(crate) fn pop(&self) -> Option<T> {
        let head = self.ring.head.load(Ordering::Relaxed);
        // Acquire: pairs with the producer's release store, so the slot's contents are visible.
        let tail = self.ring.tail.load(Ordering::Acquire);
        if head == tail {
            return None;
        }
        // SAFETY: `head != tail` means `push` initialised this slot and has not been undone; the
        // consumer is the only reader of `head`.
        let value = unsafe {
            (*self.ring.slots[head & self.ring.mask()].get()).assume_init_read()
        };
        // Release: the read above must finish before the producer reuses the slot.
        self.ring.head.store(head.wrapping_add(1), Ordering::Release);
        Some(value)
    }
}

/// A queue and its two halves. `capacity` is rounded up to a power of two, because the index wrap is
/// a mask rather than a modulo.
pub(crate) fn channel<T>(capacity: usize) -> (Producer<T>, Consumer<T>) {
    let capacity = capacity.max(2).next_power_of_two();
    let mut slots = Vec::with_capacity(capacity);
    slots.resize_with(capacity, || UnsafeCell::new(MaybeUninit::uninit()));
    let ring = Arc::new(Ring {
        slots: slots.into_boxed_slice(),
        head: AtomicUsize::new(0),
        tail: AtomicUsize::new(0),
    });
    (
        Producer {
            ring: Arc::clone(&ring),
        },
        Consumer { ring },
    )
}

#[cfg(test)]
#[path = "../test/ring.rs"]
mod tests;
