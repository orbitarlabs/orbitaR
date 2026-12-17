use super::{Parts, bits, entry};
use orbitar::pw::{
    Applied, BandStop, Eigenpairs, Guess, Mat, MatRef, NonFinite, Pencil, Workspace, c64, dense,
    lowest, random,
};

fn stream(seed: u64) -> impl FnMut() -> f64 {
    let mut state = seed;
    move || {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (state >> 11) as f64 / (1u64 << 53) as f64 - 0.5
    }
}

struct Toy<T> {
    kinetic: Vec<f64>,
    h: Mat<T>,
    s: Mat<T>,
}

fn toy<T: Parts>(n: usize, seed: u64) -> Toy<T> {
    let d = Mat::from_fn(4, 4, |i, j| entry::<T>(if i == j { 2.0 } else { 0.3 }, 0.0));
    let q = Mat::from_fn(4, 4, |i, j| {
        entry::<T>(if i == j { [1.5, 0.8, 0.4, 0.2][i] } else { 0.0 }, 0.0)
    });
    paw_shaped(n, seed, &d, &q)
}

fn semicore<T: Parts>(n: usize, seed: u64) -> Toy<T> {
    let d = Mat::from_fn(8, 8, |i, j| {
        entry::<T>(if i == j { -1.0 } else { 0.1 }, 0.0)
    });
    let q = Mat::from_fn(8, 8, |i, j| entry::<T>(f64::from(u8::from(i == j)), 0.0));
    paw_shaped(n, seed, &d, &q)
}

fn paw_shaped<T: Parts>(n: usize, seed: u64, d: &Mat<T>, q: &Mat<T>) -> Toy<T> {
    let mut r = stream(seed);
    let kinetic: Vec<f64> = (0..n).map(|g| 0.02 * g as f64 + 0.3 * r().abs()).collect();
    let b = Mat::from_fn(n, d.nrows(), |g, _| {
        entry::<T>(r(), r()) * (-0.01 * g as f64).exp()
    });
    let v = Mat::from_fn(n, n, |i, j| {
        let d = i.abs_diff(j) as f64;
        entry::<T>(
            -0.4 * (-0.3 * d).exp() * (0.5 * d).cos(),
            0.1 * (i as f64 - j as f64) * (-0.3 * d).exp(),
        )
    });
    let mut h = &v + &b * d * b.adjoint();
    let mut s = &b * q * b.adjoint();
    for g in 0..n {
        h[(g, g)] += entry::<T>(kinetic[g], 0.0);
        s[(g, g)] += entry::<T>(1.0, 0.0);
    }
    Toy { kinetic, h, s }
}

fn solve<T: Parts>(
    t: &Toy<T>,
    guess: Mat<T>,
    converged: usize,
    tolerance: f64,
    max: usize,
) -> Result<Eigenpairs<T>, Eigenpairs<T>> {
    solve_counting(t, guess, converged, tolerance, max).0
}

fn solve_counting<T: Parts>(
    t: &Toy<T>,
    guess: Mat<T>,
    converged: usize,
    tolerance: f64,
    max: usize,
) -> (Result<Eigenpairs<T>, Eigenpairs<T>>, usize) {
    solve_in(
        t,
        guess,
        converged,
        tolerance,
        max,
        &mut Workspace::default(),
    )
}

fn solve_in<T: Parts>(
    t: &Toy<T>,
    guess: impl Into<Guess<T>>,
    converged: usize,
    tolerance: f64,
    max: usize,
    work: &mut Workspace<T>,
) -> (Result<Eigenpairs<T>, Eigenpairs<T>>, usize) {
    let stop = BandStop::strict(converged, tolerance);
    solve_open(t, guess, stop, max, work)
}

fn solve_open<T: Parts>(
    t: &Toy<T>,
    guess: impl Into<Guess<T>>,
    stop: BandStop,
    max: usize,
    work: &mut Workspace<T>,
) -> (Result<Eigenpairs<T>, Eigenpairs<T>>, usize) {
    let applied = std::cell::Cell::new(0);
    let h = |x: MatRef<'_, T>| {
        applied.set(applied.get() + x.ncols());
        &t.h * x
    };
    let s = |x: MatRef<'_, T>| &t.s * x;
    let result = lowest(
        &Pencil {
            h: &h,
            s: &s,
            kinetic_ha: &t.kinetic,
        },
        guess,
        stop,
        max,
        work,
    )
    .expect("finite toy blocks");
    (result, applied.get())
}

fn random_block<T: Parts>(n: usize, m: usize, seed: u64) -> Mat<T> {
    let mut r = stream(seed);
    Mat::from_fn(n, m, |_, _| entry::<T>(r(), r()))
}

fn s_orthonormality_error<T: Parts>(t: &Toy<T>, x: MatRef<'_, T>) -> f64 {
    let g = x.adjoint() * &t.s * x;
    let mut worst: f64 = 0.0;
    for i in 0..g.nrows() {
        for j in 0..g.ncols() {
            worst = worst.max((g[(i, j)] - entry::<T>(f64::from(u8::from(i == j)), 0.0)).abs());
        }
    }
    worst
}

#[test]
fn the_dense_solver_gives_the_closed_form_of_a_two_by_two_pencil() {
    the_dense_solver_gives_the_closed_form_of_a_two_by_two_pencil_in::<c64>();
    the_dense_solver_gives_the_closed_form_of_a_two_by_two_pencil_in::<f64>();
}

fn the_dense_solver_gives_the_closed_form_of_a_two_by_two_pencil_in<T: Parts>() {
    let h = Mat::from_fn(2, 2, |i, j| entry::<T>(if i == j { 2.0 } else { 1.0 }, 0.0));
    let s = Mat::from_fn(2, 2, |i, j| {
        entry::<T>(if i == j { [1.0, 2.0][i] } else { 0.0 }, 0.0)
    });
    let (values, x) = dense(h.as_ref(), s.as_ref()).unwrap();
    let root = 0.75_f64.sqrt();
    assert!((values[0] - (1.5 - root)).abs() < 1e-15 && (values[1] - (1.5 + root)).abs() < 1e-15);
    let g: Mat<T> = x.adjoint() * &s * &x;
    assert!((g[(0, 0)].parts()[0] - 1.0).abs() < 1e-15 && g[(0, 1)].abs() < 1e-15);
}

#[test]
fn the_dense_solver_refuses_an_indefinite_overlap() {
    the_dense_solver_refuses_an_indefinite_overlap_in::<c64>();
    the_dense_solver_refuses_an_indefinite_overlap_in::<f64>();
}

fn the_dense_solver_refuses_an_indefinite_overlap_in<T: Parts>() {
    let h = Mat::<T>::identity(2, 2);
    let s = Mat::from_fn(2, 2, |i, j| entry::<T>(if i == j { 1.0 } else { 2.0 }, 0.0));
    assert!(dense(h.as_ref(), s.as_ref()).is_none());
}

#[test]
fn lobpcg_finds_the_lowest_pairs_of_the_dense_solution() {
    lobpcg_finds_the_lowest_pairs_of_the_dense_solution_in::<c64>();
    lobpcg_finds_the_lowest_pairs_of_the_dense_solution_in::<f64>();
}

fn lobpcg_finds_the_lowest_pairs_of_the_dense_solution_in<T: Parts>() {
    let t = toy::<T>(240, 1);
    let (exact, _) = dense(t.h.as_ref(), t.s.as_ref()).unwrap();
    let pairs = solve(&t, random_block::<T>(240, 12, 2), 9, 1e-10, 200).unwrap();
    for (i, (got, want)) in pairs.values().iter().zip(&exact).take(9).enumerate() {
        assert!((got - want).abs() < 1e-12, "band {i}: {got} vs {want}");
    }
    assert!(pairs.residuals()[..9].iter().all(|&r| r < 1e-10));
    assert!(s_orthonormality_error(&t, pairs.vectors()) < 1e-12);
    let x = pairs.vectors();
    let r = &t.h * x
        - &t.s
            * x
            * Mat::from_fn(12, 12, |i, j| {
                entry::<T>(if i == j { pairs.values()[i] } else { 0.0 }, 0.0)
            });
    for j in 0..12 {
        assert!((r.col(j).norm_l2() - pairs.residuals()[j]).abs() < 1e-12);
    }
}

#[test]
fn deep_bands_from_a_cold_start_converge_to_a_tolerance_near_rounding() {
    deep_bands_from_a_cold_start_converge_to_a_tolerance_near_rounding_in::<c64>();
    deep_bands_from_a_cold_start_converge_to_a_tolerance_near_rounding_in::<f64>();
}

fn deep_bands_from_a_cold_start_converge_to_a_tolerance_near_rounding_in<T: Parts>() {
    let t = semicore::<T>(400, 1);
    let (exact, _) = dense(t.h.as_ref(), t.s.as_ref()).unwrap();
    let result = solve(&t, random_block::<T>(400, 24, 3), 20, 1e-13, 100);
    let pairs = match result {
        Ok(pairs) => pairs,
        Err(pairs) => panic!("residuals {:?}", pairs.residuals()),
    };
    for (i, (got, want)) in pairs.values().iter().zip(&exact).take(20).enumerate() {
        assert!((got - want).abs() < 1e-12, "band {i}: {got} vs {want}");
    }
    assert!(s_orthonormality_error(&t, pairs.vectors()) < 1e-14);
}

#[test]
fn a_nearly_dependent_guess_still_converges() {
    a_nearly_dependent_guess_still_converges_in::<c64>();
    a_nearly_dependent_guess_still_converges_in::<f64>();
}

fn a_nearly_dependent_guess_still_converges_in<T: Parts>() {
    let t = toy::<T>(200, 3);
    let mut guess = random_block::<T>(200, 8, 4);
    let noise = random_block::<T>(200, 1, 5);
    for g in 0..200 {
        guess[(g, 7)] = guess[(g, 6)] + noise[(g, 0)] * 1e-12;
    }
    let (exact, _) = dense(t.h.as_ref(), t.s.as_ref()).unwrap();
    let pairs = solve(&t, guess, 6, 1e-9, 300).unwrap();
    assert!(
        pairs
            .values()
            .iter()
            .zip(&exact)
            .take(6)
            .all(|(a, b)| (a - b).abs() < 1e-11)
    );
}

fn free_electrons<T: Parts>() -> Toy<T> {
    let mut kinetic = Vec::new();
    for i in -3..=3_i32 {
        for j in -3..=3_i32 {
            for k in -3..=3_i32 {
                kinetic.push(0.5 * f64::from(i * i + j * j + k * k));
            }
        }
    }
    let n = kinetic.len();
    Toy {
        h: Mat::from_fn(n, n, |i, j| {
            entry::<T>(if i == j { kinetic[i] } else { 0.0 }, 0.0)
        }),
        s: Mat::<T>::identity(n, n),
        kinetic,
    }
}

const SHELLS: [f64; 7] = [0.0, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5];

#[test]
fn a_degenerate_shell_at_the_block_edge_converges_with_buffer_bands() {
    a_degenerate_shell_at_the_block_edge_converges_with_buffer_bands_in::<c64>();
    a_degenerate_shell_at_the_block_edge_converges_with_buffer_bands_in::<f64>();
}

fn a_degenerate_shell_at_the_block_edge_converges_with_buffer_bands_in<T: Parts>() {
    let t = free_electrons::<T>();
    let n = t.kinetic.len();
    let (pairs, applied) = solve_counting(&t, random_block::<T>(n, 10, 6), 7, 1e-10, 200);
    let pairs = pairs.unwrap();
    assert!(applied <= 20 * 10, "{applied} H applications for 10 bands");
    let want = SHELLS;
    assert!(
        pairs
            .values()
            .iter()
            .zip(want)
            .all(|(a, b)| (a - b).abs() < 1e-12)
    );
}

#[test]
fn a_reused_workspace_gives_the_bits_of_a_fresh_one() {
    a_reused_workspace_gives_the_bits_of_a_fresh_one_in::<c64>();
    a_reused_workspace_gives_the_bits_of_a_fresh_one_in::<f64>();
}

fn a_reused_workspace_gives_the_bits_of_a_fresh_one_in<T: Parts>() {
    let (large, small) = (toy::<T>(320, 11), toy::<T>(200, 12));
    let mut work = Workspace::default();
    let bits = |pairs: &Eigenpairs<T>| {
        let values: Vec<u64> = pairs.values().iter().map(|x| x.to_bits()).collect();
        (values, bits(pairs.vectors()))
    };
    for (t, n, m, seed) in [(&large, 320, 30, 13), (&small, 200, 9, 14)] {
        let reused = solve_in(
            t,
            random_block::<T>(n, m, seed),
            m - 3,
            1e-9,
            200,
            &mut work,
        )
        .0
        .unwrap();
        let fresh = solve(t, random_block::<T>(n, m, seed), m - 3, 1e-9, 200).unwrap();
        assert_eq!(bits(&reused), bits(&fresh), "{n} plane waves, {m} bands");
    }
}

#[test]
fn too_few_iterations_return_the_unconverged_pairs_as_an_error() {
    too_few_iterations_return_the_unconverged_pairs_as_an_error_in::<c64>();
    too_few_iterations_return_the_unconverged_pairs_as_an_error_in::<f64>();
}

fn too_few_iterations_return_the_unconverged_pairs_as_an_error_in<T: Parts>() {
    let t = toy::<T>(240, 7);
    let partial = solve(&t, random_block::<T>(240, 6, 8), 6, 1e-12, 2).unwrap_err();
    assert_eq!(partial.values().len(), 6);
    assert!(partial.residuals().iter().any(|&r| r >= 1e-12));
}

#[test]
fn the_g0_plane_wave_at_gamma_as_a_guess_still_converges() {
    the_g0_plane_wave_at_gamma_as_a_guess_still_converges_in::<c64>();
    the_g0_plane_wave_at_gamma_as_a_guess_still_converges_in::<f64>();
}

fn the_g0_plane_wave_at_gamma_as_a_guess_still_converges_in<T: Parts>() {
    let t = free_electrons::<T>();
    let n = t.kinetic.len();
    let mut guess = random_block::<T>(n, 10, 9);
    guess.col_mut(0).fill(entry::<T>(0.0, 0.0));
    guess[(171, 0)] = entry::<T>(1.0, 0.0);
    let pairs = solve(&t, guess, 7, 1e-10, 200).unwrap();
    assert!(
        pairs
            .values()
            .iter()
            .zip(SHELLS)
            .all(|(a, b)| (a - b).abs() < 1e-12)
    );
}

fn diagonal<T: Parts>() -> Toy<T> {
    let n = 40;
    let kinetic: Vec<f64> = (0..n).map(|g| 0.1 + 0.05 * g as f64).collect();
    Toy {
        h: Mat::from_fn(n, n, |i, j| {
            entry::<T>(if i == j { kinetic[i] } else { 0.0 }, 0.0)
        }),
        s: Mat::<T>::identity(n, n),
        kinetic,
    }
}

fn unit_columns<T: Parts>() -> Mat<T> {
    Mat::from_fn(40, 4, |g, j| entry::<T>(f64::from(u8::from(g == j)), 0.0))
}

#[test]
fn a_guess_spanning_the_exact_subspace_gives_its_values() {
    a_guess_spanning_the_exact_subspace_gives_its_values_in::<c64>();
    a_guess_spanning_the_exact_subspace_gives_its_values_in::<f64>();
}

fn a_guess_spanning_the_exact_subspace_gives_its_values_in<T: Parts>() {
    let (t, n) = (diagonal::<T>(), 40);
    let half = std::f64::consts::FRAC_1_SQRT_2;
    let guess = Mat::from_fn(n, 4, |g, j| {
        let pair = 2 * (j / 2);
        let sign = if j % 2 == 0 || g == pair { 1.0 } else { -1.0 };
        entry::<T>(
            if g / 2 == j / 2 && g < 4 {
                sign * half
            } else {
                0.0
            },
            0.0,
        )
    });
    let pairs = solve(&t, guess, 4, 1e-10, 50).unwrap();
    for (got, want) in pairs.values().iter().zip([0.10, 0.15, 0.20, 0.25]) {
        assert!((got - want).abs() < 1e-12, "{got} vs {want}");
    }
}

#[test]
fn a_guess_whose_first_residuals_coincide_still_converges() {
    a_guess_whose_first_residuals_coincide_still_converges_in::<c64>();
    a_guess_whose_first_residuals_coincide_still_converges_in::<f64>();
}

fn a_guess_whose_first_residuals_coincide_still_converges_in<T: Parts>() {
    let n = 40;
    let kinetic: Vec<f64> = (0..n).map(|g| 0.1 + 0.05 * (g / 2) as f64).collect();
    let mut r = stream(77);
    let w: Vec<[f64; 3]> = (0..n).map(|_| [r(), r(), r()]).collect();
    let couple = |g: usize, j: usize| 0.05 * w[g][[0, 0, 1, 2][j]];
    let h = Mat::from_fn(n, n, |i, j| {
        let v = match (i, j) {
            _ if i == j => kinetic[i],
            _ if i >= 4 && j < 4 => couple(i, j),
            _ if j >= 4 && i < 4 => couple(j, i),
            _ => 0.0,
        };
        entry::<T>(v, 0.0)
    });
    let t = Toy {
        kinetic,
        h,
        s: Mat::<T>::identity(n, n),
    };
    let (exact, _) = dense(t.h.as_ref(), t.s.as_ref()).unwrap();
    let pairs = solve(&t, unit_columns::<T>(), 4, 1e-10, 100).unwrap();
    for (got, want) in pairs.values().iter().zip(&exact) {
        assert!((got - want).abs() < 1e-11, "{got} vs {want}");
    }
}

#[test]
fn zero_iterations_return_the_rayleigh_quotients_of_the_guess() {
    zero_iterations_return_the_rayleigh_quotients_of_the_guess_in::<c64>();
    zero_iterations_return_the_rayleigh_quotients_of_the_guess_in::<f64>();
}

fn zero_iterations_return_the_rayleigh_quotients_of_the_guess_in<T: Parts>() {
    let t = diagonal::<T>();
    let pairs = solve(&t, unit_columns::<T>(), 4, 1e-10, 0).unwrap_err();
    assert_eq!(pairs.values(), &t.kinetic[..4]);
    assert_eq!(pairs.residuals(), [0.0; 4]);
}

#[test]
fn zero_iterations_give_exact_quotients_under_an_ill_conditioned_s() {
    zero_iterations_give_exact_quotients_under_an_ill_conditioned_s_in::<c64>();
    zero_iterations_give_exact_quotients_under_an_ill_conditioned_s_in::<f64>();
}

fn zero_iterations_give_exact_quotients_under_an_ill_conditioned_s_in<T: Parts>() {
    let n = 40;
    let mut s = Mat::<T>::identity(n, n);
    s[(1, 1)] = entry::<T>(1e-10, 0.0);
    let h = Mat::from_fn(n, n, |i, j| s[(i, j)] * 2.0);
    let t = Toy {
        kinetic: (0..n).map(|g| 0.1 + 0.05 * g as f64).collect(),
        h,
        s,
    };
    let half = std::f64::consts::FRAC_1_SQRT_2;
    let guess = Mat::from_fn(n, 4, |g, j| match (g, j) {
        (0, 0 | 1) | (1, 0) => entry::<T>(half, 0.0),
        (1, 1) => entry::<T>(-half, 0.0),
        (g, j) if j > 1 && g == j => entry::<T>(1.0, 0.0),
        _ => entry::<T>(0.0, 0.0),
    });
    let pairs = solve(&t, guess, 4, 1e-10, 0).unwrap_err();
    for v in pairs.values() {
        assert!((v - 2.0).abs() < 1e-14, "{v}");
    }
}

#[test]
fn a_residual_equal_to_the_tolerance_does_not_converge() {
    a_residual_equal_to_the_tolerance_does_not_converge_in::<c64>();
    a_residual_equal_to_the_tolerance_does_not_converge_in::<f64>();
}

fn a_residual_equal_to_the_tolerance_does_not_converge_in<T: Parts>() {
    let t = toy::<T>(60, 3);
    let guess = random_block::<T>(60, 3, 5);
    let tolerance = solve(&t, guess.clone(), 1, 0.0, 1).unwrap_err().residuals()[0];
    let pairs = solve(&t, guess, 1, tolerance, 200).unwrap();
    assert!(
        pairs.residuals()[0] < tolerance,
        "{:?} vs {tolerance}",
        pairs.residuals()
    );
}

#[test]
fn an_exact_guess_still_converges() {
    an_exact_guess_still_converges_in::<c64>();
    an_exact_guess_still_converges_in::<f64>();
}

fn an_exact_guess_still_converges_in<T: Parts>() {
    let t = diagonal::<T>();
    let pairs = solve(&t, unit_columns::<T>(), 4, 1e-10, 50).unwrap();
    for (got, want) in pairs.values().iter().zip(&t.kinetic) {
        assert!((got - want).abs() < 1e-14, "{got} vs {want}");
    }
}

#[test]
fn a_guess_with_a_zero_column_still_converges() {
    a_guess_with_a_zero_column_still_converges_in::<c64>();
    a_guess_with_a_zero_column_still_converges_in::<f64>();
}

fn a_guess_with_a_zero_column_still_converges_in<T: Parts>() {
    let t = toy::<T>(200, 11);
    let mut guess = random_block::<T>(200, 8, 12);
    guess.col_mut(5).fill(entry::<T>(0.0, 0.0));
    let (exact, _) = dense(t.h.as_ref(), t.s.as_ref()).unwrap();
    let pairs = solve(&t, guess, 6, 1e-9, 300).unwrap();
    for (got, want) in pairs.values().iter().zip(&exact).take(6) {
        assert!((got - want).abs() < 1e-11, "{got} vs {want}");
    }
}

#[test]
fn free_electrons_scaled_by_four_take_the_same_steps() {
    free_electrons_scaled_by_four_take_the_same_steps_in::<c64>();
    free_electrons_scaled_by_four_take_the_same_steps_in::<f64>();
}

fn free_electrons_scaled_by_four_take_the_same_steps_in<T: Parts>() {
    let runs = [1.0, 4.0].map(|scale| {
        let t = free_electrons::<T>();
        let t = Toy {
            kinetic: t.kinetic.iter().map(|k| scale * k).collect(),
            h: Mat::from_fn(t.h.nrows(), t.h.ncols(), |i, j| t.h[(i, j)] * scale),
            s: t.s.clone(),
        };
        let n = t.kinetic.len();
        let (pairs, applied) =
            solve_counting(&t, random_block::<T>(n, 10, 6), 7, 1e-10 * scale, 200);
        (pairs.unwrap(), applied)
    });
    let [(one, applied), (four, applied_four)] = runs;
    assert_eq!(applied_four, applied);
    for (a, b) in four.values().iter().zip(one.values()).take(7) {
        assert!((a - 4.0 * b).abs() < 4e-12, "{a} vs 4 × {b}");
    }
}

#[test]
fn random_entries_lie_in_the_half_open_square_about_zero() {
    random_entries_lie_in_the_half_open_square_about_zero_in::<c64>();
    random_entries_lie_in_the_half_open_square_about_zero_in::<f64>();
}

fn random_entries_lie_in_the_half_open_square_about_zero_in<T: Parts>() {
    let block = random::<T>(500, 2, 3);
    let mut parts = Vec::new();
    for j in 0..2 {
        for i in 0..500 {
            parts.extend(block[(i, j)].parts());
        }
    }
    assert!(parts.iter().all(|x| (-0.5..0.5).contains(x)));
    let (low, high) = parts
        .iter()
        .fold((0.0_f64, 0.0_f64), |(l, h), &x| (l.min(x), h.max(x)));
    assert!(low < -0.49 && high > 0.49, "{low} … {high}");
}

fn with_images<T: Parts>(t: &Toy<T>, x: Mat<T>) -> Guess<T> {
    let (h, s) = (|x: MatRef<'_, T>| &t.h * x, |x: MatRef<'_, T>| &t.s * x);
    let pencil = Pencil {
        h: &h,
        s: &s,
        kinetic_ha: &t.kinetic,
    };
    Guess::Images(Applied::of(&pencil, x))
}

#[test]
fn a_start_with_images_reaches_the_dense_solution() {
    a_start_with_images_reaches_the_dense_solution_in::<c64>();
    a_start_with_images_reaches_the_dense_solution_in::<f64>();
}

fn a_start_with_images_reaches_the_dense_solution_in<T: Parts>() {
    let t = toy::<T>(240, 1);
    let (exact, _) = dense(t.h.as_ref(), t.s.as_ref()).unwrap();
    let start = with_images(&t, random_block(240, 12, 2));
    let pairs = solve_in(&t, start, 9, 1e-10, 200, &mut Workspace::default())
        .0
        .unwrap();
    for (i, (got, want)) in pairs.values().iter().zip(&exact).take(9).enumerate() {
        assert!((got - want).abs() < 1e-12, "band {i}: {got} vs {want}");
    }
    assert!(s_orthonormality_error(&t, pairs.vectors()) < 1e-12);
}

#[test]
fn a_start_with_images_applies_h_to_none_of_its_columns_before_the_first_iteration() {
    a_start_with_images_applies_h_to_none_of_its_columns_before_the_first_iteration_in::<c64>();
    a_start_with_images_applies_h_to_none_of_its_columns_before_the_first_iteration_in::<f64>();
}

fn a_start_with_images_applies_h_to_none_of_its_columns_before_the_first_iteration_in<T: Parts>() {
    let t = toy::<T>(240, 1);
    let x = random_block::<T>(240, 12, 2);
    let work = &mut Workspace::default();
    let (images, applied) = solve_in(&t, with_images(&t, x.clone()), 12, 0.0, 0, work);
    assert_eq!(applied, 0);
    let (vectors, applied) = solve_in(&t, x, 12, 0.0, 0, work);
    assert_eq!(applied, 12);
    let trace = |p: &Eigenpairs<T>| p.values().iter().sum::<f64>();
    let (images, vectors) = (images.unwrap_err(), vectors.unwrap_err());
    assert!((trace(&images) - trace(&vectors)).abs() < 1e-10);
    assert!(s_orthonormality_error(&t, images.vectors()) < 1e-12);
}

#[test]
fn a_rank_deficient_start_with_images_falls_back_to_its_vectors() {
    a_rank_deficient_start_with_images_falls_back_to_its_vectors_in::<c64>();
    a_rank_deficient_start_with_images_falls_back_to_its_vectors_in::<f64>();
}

fn a_rank_deficient_start_with_images_falls_back_to_its_vectors_in<T: Parts>() {
    let t = toy::<T>(240, 1);
    let (exact, _) = dense(t.h.as_ref(), t.s.as_ref()).unwrap();
    let mut x = random_block::<T>(240, 12, 2);
    x.col_mut(3).fill(entry::<T>(0.0, 0.0));
    let (zero, applied) = solve_in(
        &t,
        with_images(&t, x.clone()),
        9,
        1e-10,
        0,
        &mut Workspace::default(),
    );
    assert!(zero.is_err());
    assert_eq!(applied, 12);
    let pairs = solve_in(
        &t,
        with_images(&t, x),
        9,
        1e-10,
        200,
        &mut Workspace::default(),
    )
    .0
    .unwrap();
    for (got, want) in pairs.values().iter().zip(&exact).take(9) {
        assert!((got - want).abs() < 1e-12);
    }
}

#[test]
fn random_takes_one_draw_per_real_entry_and_two_per_complex_one() {
    let mut r = stream(21);
    let draws: Vec<f64> = (0..6).map(|_| r()).collect();
    let real = random::<f64>(3, 2, 21);
    let complex = random::<c64>(3, 1, 21);
    for (k, (i, j)) in [(0, 0), (1, 0), (2, 0), (0, 1), (1, 1), (2, 1)]
        .into_iter()
        .enumerate()
    {
        assert_eq!(real[(i, j)].to_bits(), draws[k].to_bits());
    }
    for i in 0..3 {
        assert_eq!(
            complex[(i, 0)].parts().map(f64::to_bits),
            [draws[2 * i], draws[2 * i + 1]].map(f64::to_bits)
        );
    }
}

#[test]
fn a_tallied_solve_that_locks_nothing_searches_two_then_three_blocks_of_its_bands() {
    let (bands, t) = (12, toy::<f64>(240, 1));
    let mut work = Workspace::tallied();
    let _ = solve_in(
        &t,
        random_block::<f64>(240, bands, 2),
        bands,
        0.0,
        2,
        &mut work,
    );
    let tally = work.take_work().unwrap();
    let (two, three) = (2 * bands as u64, 3 * bands as u64);
    let ritz = tally.rayleigh_ritz;
    assert_eq!(tally.iterations, 2);
    assert_eq!(
        (
            ritz.solves(),
            ritz.dimension_max(),
            ritz.dimension_cubed_sum()
        ),
        (2, three, two.pow(3) + three.pow(3))
    );
}

#[test]
fn a_tallied_solve_times_its_gram_eigensolve_orthonormalization_and_rotation() {
    let t = toy::<f64>(240, 1);
    let mut work = Workspace::tallied();
    let _ = solve_in(&t, random_block::<f64>(240, 12, 2), 12, 0.0, 2, &mut work);
    let tally = work.take_work().unwrap();
    for (name, spent) in [
        ("gram", tally.gram),
        ("eigensolve", tally.eigensolve),
        ("orthonormalization", tally.orthonormalization),
        ("rotation", tally.rotation),
        ("residual_preconditioner", tally.residual_preconditioner),
    ] {
        assert!(!spent.is_zero(), "{name}");
    }
}

#[test]
fn an_untallied_workspace_keeps_no_work_record() {
    let t = toy::<f64>(240, 1);
    let mut work = Workspace::default();
    let _ = solve_in(&t, random_block::<f64>(240, 12, 2), 12, 0.0, 2, &mut work);
    assert_eq!(work.take_work(), None);
}

#[test]
fn a_solve_with_open_bands_returns_while_a_few_bands_miss_the_tolerance_by_less_than_five_times() {
    a_solve_with_open_bands_returns_while_a_few_bands_miss_the_tolerance_by_less_than_five_times_in::<
        c64,
    >();
    a_solve_with_open_bands_returns_while_a_few_bands_miss_the_tolerance_by_less_than_five_times_in::<
        f64,
    >();
}

fn a_solve_with_open_bands_returns_while_a_few_bands_miss_the_tolerance_by_less_than_five_times_in<
    T: Parts,
>() {
    let (t, tolerance, open_bands) = (toy::<T>(240, 1), 1e-10, 2);
    let guess = || random_block::<T>(240, 12, 2);
    let run = |open: usize, max: usize| {
        let stop = BandStop {
            converged: 9,
            open,
            tolerance,
        };
        solve_open(&t, guess(), stop, max, &mut Workspace::default()).0
    };
    let (max, pairs) = (1..=200)
        .find_map(|max| run(open_bands, max).ok().map(|pairs| (max, pairs)))
        .expect("the solve settles within 200 iterations");
    let open: Vec<f64> = (pairs.residuals()[..9].iter().copied())
        .filter(|&r| r >= tolerance)
        .collect();
    assert!(
        run(0, max).is_err(),
        "the strict solve needs more than {max} iterations"
    );
    assert!((1..=open_bands).contains(&open.len()), "{open:?}");
    assert_eq!(pairs.open_bands(), open.len());
    assert!(open.iter().all(|&r| r < 5.0 * tolerance), "{open:?}");
}

#[test]
fn an_open_band_at_exactly_five_times_the_tolerance_keeps_the_solve_unconverged() {
    let t = toy::<f64>(240, 1);
    let run = |tolerance: f64, max: usize| {
        let stop = BandStop {
            converged: 1,
            open: 1,
            tolerance,
        };
        solve_open(
            &t,
            random_block::<f64>(240, 4, 2),
            stop,
            max,
            &mut Workspace::default(),
        )
        .0
    };
    let residual = |max: usize| run(0.0, max).unwrap_err().residuals()[0];
    let (max, r) = (2..=30)
        .map(|max| (max, residual(max)))
        .find(|&(max, r)| r > 0.0 && (1..max).all(|j| residual(j) > r))
        .expect("band 0's residual reaches a new low within 30 iterations");
    let tolerance = r / 5.0;
    assert_eq!(5.0 * tolerance, r);
    let solved = run(tolerance, max);
    let pairs = solved
        .as_ref()
        .expect_err("band 0 sits at 5 x the tolerance");
    assert_eq!(pairs.residuals()[0], r);
}

#[test]
fn a_nan_tolerance_leaves_every_band_open() {
    let t = toy::<f64>(240, 1);
    for open in [0, 3] {
        let stop = BandStop {
            converged: 9,
            open,
            tolerance: f64::NAN,
        };
        let (solved, _) = solve_open(
            &t,
            random_block::<f64>(240, 12, 2),
            stop,
            5,
            &mut Workspace::default(),
        );
        let pairs = solved.expect_err("no residual lies below a NaN tolerance");
        assert_eq!(pairs.open_bands(), 9);
    }
}

#[test]
fn a_non_finite_guess_or_image_ends_the_solve_with_its_cause() {
    a_non_finite_guess_or_image_ends_the_solve_with_its_cause_in::<c64>();
    a_non_finite_guess_or_image_ends_the_solve_with_its_cause_in::<f64>();
}

fn a_non_finite_guess_or_image_ends_the_solve_with_its_cause_in<T: Parts>() {
    let t = toy::<T>(240, 1);
    let guess = || random_block::<T>(240, 12, 2);
    let poisoned = |mut x: Mat<T>, value: f64| {
        x[(7, 0)] = entry::<T>(value, 0.0);
        x
    };
    let solve_with = |guess: Guess<T>, image: Option<(NonFinite, usize)>, value: f64| {
        let calls = std::cell::Cell::new([0, 0]);
        let apply = |which: NonFinite, a: &Mat<T>, x: MatRef<'_, T>| {
            let slot = usize::from(which == NonFinite::S);
            let mut seen = calls.get();
            let call = seen[slot];
            seen[slot] += 1;
            calls.set(seen);
            match image {
                Some((poison, from)) if poison == which && call >= from => poisoned(a * x, value),
                _ => a * x,
            }
        };
        let h = |x: MatRef<'_, T>| apply(NonFinite::H, &t.h, x);
        let s = |x: MatRef<'_, T>| apply(NonFinite::S, &t.s, x);
        let pencil = Pencil {
            h: &h,
            s: &s,
            kinetic_ha: &t.kinetic,
        };
        lowest(
            &pencil,
            guess,
            BandStop::strict(9, 1e-10),
            20,
            &mut Workspace::default(),
        )
    };
    for value in [f64::NAN, f64::INFINITY] {
        let vectors = || Guess::Vectors(guess());
        let cases = [
            (
                Guess::Vectors(poisoned(guess(), value)),
                None,
                NonFinite::Guess,
            ),
            (
                with_images(&t, poisoned(guess(), value)),
                None,
                NonFinite::Guess,
            ),
            (vectors(), Some((NonFinite::H, 0)), NonFinite::H),
            (vectors(), Some((NonFinite::S, 0)), NonFinite::S),
            (vectors(), Some((NonFinite::H, 1)), NonFinite::H),
            (vectors(), Some((NonFinite::S, 1)), NonFinite::S),
            (
                with_images(&t, guess()),
                Some((NonFinite::H, 0)),
                NonFinite::H,
            ),
            (
                with_images(&t, guess()),
                Some((NonFinite::S, 0)),
                NonFinite::S,
            ),
        ];
        for (start, image, cause) in cases {
            assert_eq!(
                solve_with(start, image, value).err(),
                Some(cause),
                "{value} {image:?}"
            );
        }
    }
    assert!(solve_with(Guess::Vectors(guess()), None, 0.0).is_ok());
}
