use super::crystal::{Crystal, Density, Vectors};
use super::scf::{Iteration, LdosMode, State};
use super::storage::Block;
use super::{Failure, Mixer, Weight};
use crate::model::Draft;
use crate::paw::Dataset;
use crate::pw::{Mat, c64};
use std::io::{self, Read, Write};

pub(crate) trait OpenCheckpoint {
    type Files: CheckpointFiles;
    fn open(
        &self,
        run: &std::path::Path,
        draft: &Draft,
        datasets: &[Dataset],
    ) -> Result<Self::Files, Failure>;
}

pub(crate) trait CheckpointFiles {
    fn load(&self, streamed: bool) -> Option<Box<dyn Read>>;
    fn due(&self) -> bool;
    fn save(&mut self, snapshot: impl FnOnce(&mut dyn Write) -> io::Result<()>) -> io::Result<()>;
    fn clear(&self);
}

const INTEGER_LIMIT: u64 = 1 << f64::MANTISSA_DIGITS;

pub(super) struct Writer<'a>(pub(super) &'a mut dyn Write);

impl Writer<'_> {
    pub(super) fn integer(&mut self, n: u64) -> io::Result<()> {
        if n >= INTEGER_LIMIT {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "checkpoint integer exceeds its exact range",
            ));
        }
        self.0.write_all(&n.to_le_bytes())
    }
    pub(super) fn count(&mut self, n: usize) -> io::Result<()> {
        self.integer(n as u64)
    }
    pub(super) fn flag(&mut self, value: bool) -> io::Result<()> {
        self.0.write_all(&[u8::from(value)])
    }
    pub(super) fn float(&mut self, value: f64) -> io::Result<()> {
        self.0.write_all(&value.to_le_bytes())
    }
    pub(super) fn complex(&mut self, value: c64) -> io::Result<()> {
        self.float(value.re)?;
        self.float(value.im)
    }
    pub(super) fn array<T>(
        &mut self,
        values: &[T],
        write: impl Fn(&mut Self, &T) -> io::Result<()>,
    ) -> io::Result<()> {
        self.count(values.len())?;
        for value in values {
            write(self, value)?;
        }
        Ok(())
    }
    pub(super) fn matrix<T>(
        &mut self,
        mat: &Mat<T>,
        write: impl Fn(&mut Self, &T) -> io::Result<()>,
    ) -> io::Result<()> {
        self.count(mat.nrows())?;
        self.count(mat.ncols())?;
        for col in mat.col_iter() {
            for value in col.iter() {
                write(self, value)?;
            }
        }
        Ok(())
    }
}

pub(super) struct Reader<'a>(pub(super) &'a mut dyn Read);

impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let mut bytes = [0; N];
        self.0.read_exact(&mut bytes).ok()?;
        Some(bytes)
    }
    pub(super) fn integer(&mut self) -> Option<u64> {
        let n = u64::from_le_bytes(self.take()?);
        (n < INTEGER_LIMIT).then_some(n)
    }
    pub(super) fn count(&mut self) -> Option<usize> {
        self.integer()?.try_into().ok()
    }
    pub(super) fn flag(&mut self) -> Option<bool> {
        match self.take::<1>()? {
            [0] => Some(false),
            [1] => Some(true),
            _ => None,
        }
    }
    pub(super) fn float(&mut self) -> Option<f64> {
        Some(f64::from_le_bytes(self.take()?))
    }
    pub(super) fn complex(&mut self) -> Option<c64> {
        Some(c64::new(self.float()?, self.float()?))
    }
    pub(super) fn exact(&mut self, n: usize) -> Option<()> {
        (self.count()? == n).then_some(())
    }
    pub(super) fn array<T>(
        &mut self,
        n: usize,
        mut read: impl FnMut(&mut Self) -> Option<T>,
    ) -> Option<Vec<T>> {
        self.exact(n)?;
        (0..n).map(|_| read(self)).collect()
    }
    pub(super) fn matrix<T: Copy>(
        &mut self,
        rows: usize,
        columns: std::ops::RangeInclusive<usize>,
        read: impl Fn(&mut Self) -> Option<T>,
    ) -> Option<Mat<T>> {
        self.exact(rows)?;
        let count = self.count()?;
        if !columns.contains(&count) {
            return None;
        }
        let columns = count;
        let values = (0..rows.checked_mul(columns)?)
            .map(|_| read(self))
            .collect::<Option<Vec<_>>>()?;
        Some(Mat::from_fn(rows, columns, |row, col| {
            values[col * rows + row]
        }))
    }
}

impl<B: Block> Iteration<B> {
    pub(super) fn write(&self, out: &mut dyn Write) -> io::Result<()> {
        let w = &mut Writer(out);
        let s = &self.state;
        w.count(s.step)?;
        w.count(s.reported)?;
        w.integer(s.seeds.start)?;
        w.float(s.tolerance)?;
        w.float(s.smallest_density_change)?;
        match s.ldos_mode {
            LdosMode::Off => w.0.write_all(&[0])?,
            LdosMode::Watching(steps) => {
                w.0.write_all(&[1])?;
                w.count(steps)?;
            }
            LdosMode::On => w.0.write_all(&[2])?,
        }
        w.array(&s.ldos_fallback_steps, |w, &n| w.count(n))?;
        for value in [s.change.0, s.change.1, s.change.2] {
            w.float(value)?;
        }
        w.flag(s.bands_converged)?;
        w.flag(s.still_growing)?;
        w.array(&self.guesses, |w, spin| {
            w.array(spin, |w, v| v.view()?.snapshot(w))
        })?;
        s.input.snapshot(w)?;
        s.mixer.snapshot(w)
    }

    pub(super) fn restored(
        input: &mut dyn Read,
        crystal: &Crystal<'_>,
        most: usize,
        free: &Density,
        mixing: &[Weight],
        mut retain: impl FnMut(usize, Vectors) -> Option<B>,
    ) -> Option<Self> {
        let mut r = Reader(input);
        let step = r.count()?;
        let reported = r.count()?;
        if step == 0 || reported == 0 || reported > most {
            return None;
        }
        let seeds = r.integer()?..;
        let tolerance = r.float()?;
        let smallest_density_change = r.float()?;
        let ldos_mode = match r.take::<1>()? {
            [0] => LdosMode::Off,
            [1] => LdosMode::Watching(r.count()?),
            [2] => LdosMode::On,
            _ => return None,
        };
        let fallbacks = r.count()?;
        if fallbacks > step {
            return None;
        }
        let ldos_fallback_steps = (0..fallbacks).map(|_| r.count()).collect::<Option<_>>()?;
        let change = (r.float()?, r.float()?, r.float()?);
        let bands_converged = r.flag()?;
        let still_growing = r.flag()?;
        let mut indices = 0..;
        let guesses = r.array(crystal.spins, |r| {
            r.exact(crystal.points.len())?;
            crystal
                .points
                .iter()
                .zip(&mut indices)
                .map(|(p, i)| retain(i, p.restored_vectors(r, reported)?))
                .collect()
        })?;
        let input = free.restored(&mut r)?;
        let mixer = Mixer::restored(&mut r, mixing)?;
        (r.0.read(&mut [0; 1]).ok()? == 0).then_some(Self {
            guesses,
            state: State {
                step,
                reported,
                input,
                mixer,
                tolerance,
                smallest_density_change,
                ldos_mode,
                ldos_fallback_steps,
                seeds,
                change,
                bands_converged,
                still_growing,
            },
        })
    }
}
