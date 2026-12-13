// The queue the audio callback reads. Tested here rather than only through the mixer because the
// properties that matter are its own: no allocation, a bound that hands the value back, and the
// order surviving a wrap.

use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

#[test]
fn commands_come_out_in_the_order_they_went_in_across_a_wrap() {
    let (tx, rx) = channel::<u32>(4);
    // Six times the capacity, so the indices wrap several times and every slot is reused.
    let mut expected = 0;
    for _ in 0..6 {
        for value in 0..4 {
            assert!(tx.push(value).is_ok());
        }
        for value in 0..4 {
            assert_eq!(rx.pop(), Some(value), "expected {value}");
            expected += 1;
        }
    }
    assert_eq!(expected, 24);
    assert_eq!(rx.pop(), None, "and the queue is empty again");
}

#[test]
fn a_full_queue_hands_the_value_back_rather_than_blocking() {
    let (tx, rx) = channel::<u32>(4);
    for value in 0..4 {
        assert!(tx.push(value).is_ok(), "capacity is four");
    }
    assert_eq!(
        tx.push(99),
        Err(99),
        "the fifth command is the caller's again, not a lost value"
    );
    // And the queue still works: one out, one in.
    assert_eq!(rx.pop(), Some(0));
    assert!(tx.push(99).is_ok());
    assert_eq!(rx.pop(), Some(1));
}

#[test]
fn the_capacity_is_rounded_up_to_a_power_of_two() {
    // The wrap is a mask, so a non-power-of-two would silently alias slots.
    let (tx, rx) = channel::<u32>(3);
    for value in 0..4 {
        assert!(tx.push(value).is_ok(), "three rounds up to four");
    }
    assert_eq!(tx.push(4), Err(4));
    drop(rx);
    drop(tx);
}

#[test]
fn dropping_the_ring_drops_what_was_never_read() {
    static DROPS: AtomicUsize = AtomicUsize::new(0);

    struct Counted;
    impl Drop for Counted {
        fn drop(&mut self) {
            DROPS.fetch_add(1, Ordering::Relaxed);
        }
    }

    let (tx, rx) = channel::<Counted>(4);
    assert!(tx.push(Counted).is_ok());
    assert!(tx.push(Counted).is_ok());
    assert!(tx.push(Counted).is_ok());
    drop(rx);
    drop(tx);
    assert_eq!(
        DROPS.load(Ordering::Relaxed),
        3,
        "three commands were still in the queue"
    );
}

#[test]
fn a_command_that_is_popped_is_dropped_once_and_not_by_the_ring() {
    static DROPS: AtomicUsize = AtomicUsize::new(0);

    struct Counted;
    impl Drop for Counted {
        fn drop(&mut self) {
            DROPS.fetch_add(1, Ordering::Relaxed);
        }
    }

    let (tx, rx) = channel::<Counted>(2);
    assert!(tx.push(Counted).is_ok());
    rx.pop().expect("one command");
    assert_eq!(DROPS.load(Ordering::Relaxed), 1);
    drop((tx, rx));
    assert_eq!(DROPS.load(Ordering::Relaxed), 1, "and only once");
}

/// The two-thread shape the mixer runs: one thread issuing commands, the callback taking them. This
/// cannot prove the memory ordering is right — no test of a lock-free queue can, short of a model
/// checker — but it does catch a slot published before its contents, which is the mistake that
/// actually happens.
#[test]
fn one_producer_and_one_consumer_see_the_same_sequence() {
    const COUNT: usize = 200_000;
    let (tx, rx) = channel::<usize>(CAPACITY);
    let producer = std::thread::spawn(move || {
        let mut sent = 0;
        while sent < COUNT {
            if tx.push(sent).is_ok() {
                sent += 1;
            }
        }
    });
    for expected in 0..COUNT {
        let mut got = rx.pop();
        while got.is_none() {
            std::hint::spin_loop();
            got = rx.pop();
        }
        assert_eq!(got, Some(expected), "command {expected} arrived out of order");
    }
    producer.join().expect("the producer finished");
    assert_eq!(rx.pop(), None);
}
