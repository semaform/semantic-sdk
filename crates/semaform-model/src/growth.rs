//! Checks how running time grows with input size, for tests.

use std::time::Duration;

/// How much larger the second input is.
const FACTOR: usize = 8;

/// Work in proportion to the input takes about `FACTOR` times as long on the larger
/// one, and quadratic work about `FACTOR * FACTOR` times. This is between the two.
const MOST: u32 = 24;

/// Checks that `time`, given an input size, does not grow much faster than the size.
/// Comparing two sizes gives the same answer on slow machines as on fast ones, which
/// a fixed time limit does not. Another process can slow down one measurement, so
/// only repeated failures count.
#[track_caller]
pub(crate) fn assert_near_linear(largest: usize, time: impl Fn(usize) -> Duration) {
    let mut measured = Vec::new();
    for _ in 0..3 {
        let (small, large) = (time(largest / FACTOR), time(largest));
        if large <= small * MOST {
            return;
        }
        measured.push((small, large));
    }
    panic!("{FACTOR} times the input took over {MOST} times as long: {measured:?}");
}

#[test]
fn quadratic_growth_is_told_apart_from_linear() {
    let quadratic = |n: usize| Duration::from_nanos((n * n) as u64);
    let linear = |n: usize| Duration::from_nanos(n as u64);
    assert_near_linear(8000, linear);
    std::panic::catch_unwind(|| assert_near_linear(8000, quadratic)).expect_err("it fails");
}
