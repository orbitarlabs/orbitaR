use crate::ks::{CheckpointFiles, Failure, OpenCheckpoint};
use crate::model::{Checkpoint, Draft};
use crate::paw::Dataset;
use sha2::{Digest, Sha256};
use std::hash::{BuildHasher, RandomState};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Instant;

const HEADER: &[u8] = b"orbitaR SCF\x01";
type Hash = [u8; 32];

struct Sealed<W> {
    output: W,
    hash: Sha256,
}

impl<W: Write> Write for Sealed<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let n = self.output.write(bytes)?;
        self.hash.update(&bytes[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.output.flush()
    }
}

#[expect(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "a save belongs to the executable that wrote it"
)]
fn engine_id() -> io::Result<Hash> {
    static ID: OnceLock<Hash> = OnceLock::new();
    if let Some(id) = ID.get() {
        return Ok(*id);
    }
    let mut executable = std::fs::File::open(std::env::current_exe()?)?;
    let mut seal = Sealed {
        output: io::sink(),
        hash: Sha256::new(),
    };
    io::copy(&mut executable, &mut seal)?;
    Ok(*ID.get_or_init(|| seal.hash.finalize().into()))
}

fn key(draft: &Draft, datasets: &[Dataset]) -> io::Result<Hash> {
    let mut settings = draft.clone();
    settings.checkpoint = None;
    settings.max_iterations = 0;
    settings.threads = None;
    settings.forces = false;
    settings.stress = false;
    settings.step_energies = false;
    settings.discretization = false;
    settings.dataset_directory.clear();
    settings.dataset_files.clear();
    let mut seal = Sealed {
        output: io::sink(),
        hash: Sha256::new(),
    };
    seal.write_all(&engine_id()?)?;
    write!(seal, "{settings:?}")?;
    for dataset in datasets {
        if let Some(hash) = dataset.source_sha256 {
            seal.write_all(&hash)?;
        } else {
            write!(seal, "{:?}", dataset.draft())?;
        }
    }
    Ok(seal.hash.finalize().into())
}

#[expect(
    clippy::disallowed_types,
    reason = "each save has its own temporary file beside the last complete one"
)]
struct Partial {
    path: PathBuf,
    file: std::fs::File,
}

impl Partial {
    #[expect(
        clippy::disallowed_types,
        reason = "creation also verifies that the directory can accept a checkpoint"
    )]
    fn at(directory: &Path) -> io::Result<Self> {
        let nonce = RandomState::new().hash_one(());
        let path = directory.join(format!("scf-{nonce:016x}.partial"));
        let file = std::fs::File::create_new(&path)?;
        Ok(Self { path, file })
    }
}

impl Drop for Partial {
    #[expect(
        clippy::disallowed_methods,
        reason = "discard only this writer's temporary file"
    )]
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[expect(
    clippy::disallowed_types,
    reason = "synchronize renames and deletions in the checkpoint directory"
)]
pub(crate) struct Store {
    parent: std::fs::File,
    directory: PathBuf,
    path: PathBuf,
    key: Hash,
    every_seconds: u64,
    last_save: Instant,
}

impl OpenCheckpoint for Checkpoint {
    type Files = Store;
    fn open(&self, draft: &Draft, datasets: &[Dataset]) -> Result<Store, Failure> {
        key(draft, datasets)
            .and_then(|key| Store::at(&self.directory, key, self.every_seconds))
            .map_err(|error| {
                Failure::Invalid(format!(
                    "checkpoint.directory: {}: {error}",
                    self.directory.display()
                ))
            })
    }
}

impl Store {
    #[expect(
        clippy::disallowed_methods,
        clippy::disallowed_types,
        reason = "open and verify the directory named in the checkpoint setting"
    )]
    fn at(directory: &Path, key: Hash, every_seconds: u64) -> io::Result<Self> {
        std::fs::create_dir_all(directory)?;
        let parent = std::fs::File::open(directory)?;
        drop(Partial::at(directory)?);
        Ok(Self {
            parent,
            directory: directory.to_owned(),
            path: directory.join("scf.save"),
            key,
            every_seconds,
            last_save: Instant::now(),
        })
    }
}

impl CheckpointFiles for Store {
    fn due(&self) -> bool {
        self.last_save.elapsed().as_secs() >= self.every_seconds
    }

    #[expect(
        clippy::disallowed_types,
        reason = "read a complete checkpoint for the current calculation"
    )]
    fn load(&self) -> Option<Vec<u8>> {
        let mut file = std::fs::File::open(&self.path).ok()?;
        let mut header = [0; HEADER.len()];
        let mut key = Hash::default();
        file.read_exact(&mut header).ok()?;
        file.read_exact(&mut key).ok()?;
        if header != HEADER || key != self.key {
            return None;
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).ok()?;
        let len = bytes.len().checked_sub(size_of::<Hash>())?;
        let (payload, seal) = bytes.split_at(len);
        if Sha256::digest(payload).as_slice() == seal {
            bytes.truncate(len);
            Some(bytes)
        } else {
            None
        }
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "publish the sealed and synchronized temporary file atomically"
    )]
    fn save(&mut self, snapshot: impl FnOnce(&mut dyn Write) -> io::Result<()>) -> io::Result<()> {
        let mut part = Partial::at(&self.directory)?;
        part.file.write_all(HEADER)?;
        part.file.write_all(&self.key)?;
        let mut seal = Sealed {
            output: &mut part.file,
            hash: Sha256::new(),
        };
        let mut buffer = BufWriter::new(&mut seal);
        snapshot(&mut buffer)?;
        buffer.flush()?;
        drop(buffer);
        let digest = seal.hash.finalize();
        part.file.write_all(&digest)?;
        part.file.sync_all()?;
        std::fs::rename(&part.path, &self.path)?;
        self.parent.sync_all()?;
        self.last_save = Instant::now();
        Ok(())
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "a converged calculation retires its last saved step"
    )]
    fn clear(&self) -> io::Result<()> {
        match std::fs::remove_file(&self.path) {
            Ok(()) => self.parent.sync_all(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }
}
