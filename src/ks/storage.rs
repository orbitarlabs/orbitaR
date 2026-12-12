use super::Failure;
use super::crystal::{Crystal, Vectors, memory::Plan};
use super::snapshot::{Reader, Writer};
use std::borrow::Cow;
use std::collections::HashMap;
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::sync::{Arc, Mutex, PoisonError};

pub(crate) trait ScratchIo: Read + Write + Seek + Send {
    fn report_size(&self);
}

pub(crate) trait OpenScratch {
    fn scratch(&self) -> io::Result<impl ScratchIo + 'static>;
}

pub(super) fn failure(e: io::Error) -> Failure {
    Failure::Io(format!("scf.memory_budget_mib: wavefunction scratch: {e}"))
}

pub(super) trait Block: Send + Sync + Sized {
    fn view(&self) -> io::Result<Cow<'_, Vectors>>;
    fn unpack(self) -> io::Result<Vectors>;
}

impl Block for Vectors {
    fn view(&self) -> io::Result<Cow<'_, Vectors>> {
        Ok(Cow::Borrowed(self))
    }
    fn unpack(self) -> io::Result<Vectors> {
        Ok(self)
    }
}

pub(super) enum WarmBlocks {
    Memory(Vec<Vec<Vectors>>),
    Budgeted(Vec<Vec<Stored>>),
}

pub(super) trait Shelf: Sized + Sync {
    type Block: Block;
    const BUDGETED: bool;
    fn pooled_solves(&self) -> bool;
    fn for_geometry(crystal: &Crystal<'_>, columns: usize) -> Result<Self, Failure>;
    fn with_columns(&self, crystal: &Crystal<'_>, columns: usize) -> Result<Self, Failure>;
    fn hold(&self, index: usize, vectors: Vectors) -> io::Result<Self::Block>;
    fn finish(blocks: Vec<Vec<Self::Block>>) -> WarmBlocks;
}

pub(super) struct Memory;

impl Shelf for Memory {
    type Block = Vectors;
    const BUDGETED: bool = false;
    fn pooled_solves(&self) -> bool {
        true
    }
    fn for_geometry(_: &Crystal<'_>, _: usize) -> Result<Self, Failure> {
        Ok(Self)
    }
    fn with_columns(&self, _: &Crystal<'_>, _: usize) -> Result<Self, Failure> {
        Ok(Self)
    }
    fn hold(&self, _: usize, vectors: Vectors) -> io::Result<Vectors> {
        Ok(vectors)
    }
    fn finish(blocks: Vec<Vec<Vectors>>) -> WarmBlocks {
        WarmBlocks::Memory(blocks)
    }
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
struct Shape {
    rows: usize,
    columns: usize,
    real: bool,
}

struct Scratch {
    io: Box<dyn ScratchIo>,
    vacant: HashMap<Shape, Vec<u64>>,
}

impl Drop for Scratch {
    fn drop(&mut self) {
        self.io.report_size();
    }
}

type File = Arc<Mutex<Scratch>>;

pub(super) struct Budgeted {
    columns: usize,
    baseline: u128,
    plan: Plan,
    file: File,
}

pub(super) struct DiskBlock {
    file: File,
    offset: u64,
    shape: Shape,
}

impl Drop for DiskBlock {
    fn drop(&mut self) {
        let mut scratch = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        scratch
            .vacant
            .entry(self.shape)
            .or_default()
            .push(self.offset);
    }
}

pub(super) enum Stored {
    Memory(Vectors),
    Disk(DiskBlock),
}

impl Block for Stored {
    fn view(&self) -> io::Result<Cow<'_, Vectors>> {
        match self {
            Self::Memory(v) => Ok(Cow::Borrowed(v)),
            Self::Disk(block) => {
                let mut scratch = block.file.lock().unwrap_or_else(PoisonError::into_inner);
                scratch.io.seek(SeekFrom::Start(block.offset))?;
                let mut input = BufReader::new(&mut scratch.io);
                let shape = block.shape;
                Vectors::read(
                    &mut Reader(&mut input),
                    shape.rows,
                    shape.columns..=shape.columns,
                    shape.real,
                )
                .map(Cow::Owned)
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        "could not read a wavefunction block",
                    )
                })
            }
        }
    }
    fn unpack(self) -> io::Result<Vectors> {
        match self {
            Self::Memory(v) => Ok(v),
            disk => Ok(disk.view()?.into_owned()),
        }
    }
}

impl Shelf for Budgeted {
    type Block = Stored;
    const BUDGETED: bool = true;
    fn pooled_solves(&self) -> bool {
        self.plan.pooled_solves
    }
    fn for_geometry(crystal: &Crystal<'_>, columns: usize) -> Result<Self, Failure> {
        let baseline = super::crystal::memory::resident_bytes()?;
        let (plan, directory) = crystal.memory_plan(columns, baseline)?;
        let io = directory.scratch().map_err(|e| {
            Failure::Invalid(format!(
                "scf.memory_budget_mib: scratch directory {}: {e}",
                directory.display()
            ))
        })?;
        Ok(Self {
            columns,
            baseline,
            plan,
            file: Arc::new(Mutex::new(Scratch {
                io: Box::new(io),
                vacant: HashMap::new(),
            })),
        })
    }

    fn with_columns(&self, crystal: &Crystal<'_>, columns: usize) -> Result<Self, Failure> {
        let plan = if columns == self.columns {
            self.plan
        } else {
            crystal.memory_plan(columns, self.baseline)?.0
        };
        Ok(Self {
            columns,
            baseline: self.baseline,
            plan,
            file: self.file.clone(),
        })
    }

    fn hold(&self, index: usize, vectors: Vectors) -> io::Result<Stored> {
        if index < self.plan.resident {
            return Ok(Stored::Memory(vectors));
        }
        let shape = Shape {
            rows: vectors.nrows(),
            columns: vectors.ncols(),
            real: matches!(vectors, Vectors::Real(_)),
        };
        let mut scratch = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        let slot = scratch.vacant.get_mut(&shape).and_then(Vec::pop);
        let offset = scratch
            .io
            .seek(slot.map_or(SeekFrom::End(0), SeekFrom::Start))?;
        let mut output = BufWriter::new(&mut scratch.io);
        vectors.snapshot(&mut Writer(&mut output))?;
        output.flush()?;
        Ok(Stored::Disk(DiskBlock {
            file: self.file.clone(),
            offset,
            shape,
        }))
    }

    fn finish(blocks: Vec<Vec<Stored>>) -> WarmBlocks {
        WarmBlocks::Budgeted(blocks)
    }
}

impl WarmBlocks {
    pub(super) fn transfer<S: Shelf>(&mut self, shelf: &S) -> io::Result<Vec<Vec<S::Block>>> {
        fn transfer<B: Block, S: Shelf>(
            blocks: Vec<Vec<B>>,
            shelf: &S,
        ) -> io::Result<Vec<Vec<S::Block>>> {
            let mut indices = 0..;
            blocks
                .into_iter()
                .map(|spin| {
                    spin.into_iter()
                        .zip(&mut indices)
                        .map(|(v, i)| shelf.hold(i, v.unpack()?))
                        .collect()
                })
                .collect()
        }
        if !S::BUDGETED
            && let Self::Memory(vectors) = self
        {
            let mut indices = 0..;
            return vectors
                .iter()
                .map(|spin| {
                    spin.iter()
                        .zip(&mut indices)
                        .map(|(v, i)| shelf.hold(i, v.clone()))
                        .collect()
                })
                .collect();
        }
        match std::mem::replace(self, Self::Memory(Vec::new())) {
            Self::Memory(v) => transfer(v, shelf),
            Self::Budgeted(v) => transfer(v, shelf),
        }
    }
}
