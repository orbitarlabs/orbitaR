use crate::ks::{CheckpointFiles, Failure, OpenCheckpoint};
use crate::model::{Checkpoint, Draft};
use crate::paw::Dataset;
use sha2::{Digest, Sha256};
use std::hash::{BuildHasher, RandomState};
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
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
    settings.memory_budget_mib = None;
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
    reason = "serialize partial-file creation and collection in one directory"
)]
fn locked_directory(path: &Path) -> io::Result<std::fs::File> {
    let directory = std::fs::File::open(path)?;
    directory.lock()?;
    Ok(directory)
}

pub(crate) struct Store {
    directory: PathBuf,
    path: PathBuf,
    key: Hash,
    every_seconds: u64,
    last_save: Instant,
}

impl OpenCheckpoint for Checkpoint {
    type Files = Store;
    fn open(&self, run: &Path, draft: &Draft, datasets: &[Dataset]) -> Result<Store, Failure> {
        let directory = run.join(&self.directory);
        key(draft, datasets)
            .and_then(|key| Store::at(&directory, key, self.every_seconds))
            .map_err(|error| {
                Failure::Invalid(format!(
                    "checkpoint.directory: {}: {error}",
                    directory.display()
                ))
            })
    }
}

impl Store {
    #[expect(
        clippy::disallowed_methods,
        reason = "clean interrupted writes and verify the checkpoint directory"
    )]
    fn at(directory: &Path, key: Hash, every_seconds: u64) -> io::Result<Self> {
        std::fs::create_dir_all(directory)?;
        let _lock = locked_directory(directory)?;
        for entry in std::fs::read_dir(directory)? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.as_encoded_bytes();
            if name.starts_with(b"scf-")
                && name.ends_with(b".partial")
                && entry.file_type()?.is_file()
            {
                std::fs::remove_file(entry.path())?;
            }
        }
        drop(Partial::at(directory)?);
        Ok(Self {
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
    fn load(&self, streamed: bool) -> Option<Box<dyn Read>> {
        let mut file = std::fs::File::open(&self.path).ok()?;
        let mut header = [0; HEADER.len()];
        let mut key = Hash::default();
        file.read_exact(&mut header).ok()?;
        file.read_exact(&mut key).ok()?;
        if header != HEADER || key != self.key {
            return None;
        }
        if !streamed {
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).ok()?;
            let len = bytes.len().checked_sub(size_of::<Hash>())?;
            let (payload, seal) = bytes.split_at(len);
            if Sha256::digest(payload).as_slice() != seal {
                return None;
            }
            bytes.truncate(len);
            return Some(Box::new(io::Cursor::new(bytes)));
        }
        let start = file.stream_position().ok()?;
        let len = file
            .metadata()
            .ok()?
            .len()
            .checked_sub(start + size_of::<Hash>() as u64)?;
        let mut seal = Sealed {
            output: io::sink(),
            hash: Sha256::new(),
        };
        io::copy(&mut (&mut file).take(len), &mut seal).ok()?;
        let mut expected = Hash::default();
        file.read_exact(&mut expected).ok()?;
        if seal.hash.finalize().as_slice() != expected {
            return None;
        }
        file.seek(SeekFrom::Start(start)).ok()?;
        Some(Box::new(BufReader::new(file.take(len))))
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "publish the sealed and synchronized temporary file atomically"
    )]
    fn save(&mut self, snapshot: impl FnOnce(&mut dyn Write) -> io::Result<()>) -> io::Result<()> {
        let parent = locked_directory(&self.directory)?;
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
        parent.sync_all()?;
        self.last_save = Instant::now();
        Ok(())
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "a converged calculation retires its last saved step"
    )]
    fn clear(&self) {
        let result = locked_directory(&self.directory).and_then(|parent| {
            std::fs::remove_file(&self.path)?;
            parent.sync_all()
        });
        if let Err(error) = result
            && error.kind() != io::ErrorKind::NotFound
        {
            let _ = writeln!(
                io::stderr().lock(),
                "checkpoint: could not retire {}: {error}",
                self.path.display()
            );
        }
    }
}

#[expect(
    clippy::disallowed_types,
    reason = "the file owner measures the final extent of its scratch file"
)]
impl crate::ks::ScratchIo for std::fs::File {
    fn report_plan(&self, resident: usize, blocks: usize, pooled_solves: bool) {
        let solves = if pooled_solves { "pooled" } else { "serial" };
        let _ = writeln!(
            io::stderr().lock(),
            "scf_memory_plan {resident} of {blocks} k-point blocks resident, {solves} solves"
        );
    }

    fn report_size(&self) {
        if let Ok(metadata) = self.metadata() {
            let _ = writeln!(io::stderr().lock(), "scf_scratch_bytes {}", metadata.len());
        }
    }
}

impl crate::ks::OpenScratch for Path {
    #[expect(
        clippy::disallowed_types,
        clippy::disallowed_methods,
        reason = "only the creating process can access the unlinked SCF scratch file"
    )]
    fn scratch(&self) -> io::Result<impl crate::ks::ScratchIo + 'static> {
        let nonce = RandomState::new().hash_one(());
        let path = self.join(format!(".orbitar-{nonce:016x}.scratch"));
        let mut options = std::fs::OpenOptions::new();
        options.create_new(true).read(true).write(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        #[cfg(windows)]
        {
            const FILE_FLAG_DELETE_ON_CLOSE: u32 = 1 << 26;
            std::os::windows::fs::OpenOptionsExt::custom_flags(
                &mut options,
                FILE_FLAG_DELETE_ON_CLOSE,
            );
        }
        let file = options.open(&path)?;
        #[cfg(not(windows))]
        {
            let unlink = || loop {
                match std::fs::remove_file(&path) {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    result => break result,
                }
            };
            if let Err(first) = unlink() {
                drop(file);
                if let Err(again) = unlink()
                    && again.kind() != io::ErrorKind::NotFound
                {
                    return Err(io::Error::new(
                        again.kind(),
                        format!(
                            "could not unlink empty scratch file {} after close: {again}",
                            path.display()
                        ),
                    ));
                }
                return Err(first);
            }
        }
        #[cfg(unix)]
        if std::os::unix::fs::MetadataExt::nlink(&file.metadata()?) != 0 {
            return Err(io::Error::other(
                "the unlinked scratch file still has a directory entry, as on NFS, which keeps \
                 open files under a hidden name; run the input from a local directory",
            ));
        }
        Ok(file)
    }
}
