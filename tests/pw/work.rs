use orbitar::pw::{Ritz, timed};
use std::num::NonZeroUsize;
use std::time::Duration;

fn of(dimension: usize) -> Ritz {
    Ritz::of(NonZeroUsize::new(dimension).unwrap())
}

#[test]
fn a_rayleigh_ritz_tally_counts_solves_keeps_the_largest_and_sums_cubes() {
    let mut ritz = of(3);
    ritz += of(2);
    assert_eq!(
        (
            ritz.solves(),
            ritz.dimension_max(),
            ritz.dimension_cubed_sum()
        ),
        (2, 3, 27 + 8)
    );
}

#[test]
fn a_timer_without_a_clock_runs_its_work_and_records_nothing() {
    assert_eq!(timed(None, || 7), 7);
}

#[test]
fn a_timer_adds_the_time_of_its_work_to_the_clock() {
    let mut clock = Duration::from_secs(1);
    let pause = Duration::from_millis(2);
    timed(Some(&mut clock), || std::thread::sleep(pause));
    assert!(clock >= Duration::from_secs(1) + pause);
}
