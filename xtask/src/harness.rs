pub mod acwf;
pub(crate) mod datasets;
pub(crate) mod engine;
pub mod eos;
pub(crate) mod load;
pub(crate) mod record;
pub(crate) mod reference;
pub mod relax;
pub(crate) mod reuse;
pub(crate) mod rival;
pub(crate) mod speed;

pub use crate::case::Tier;
pub use datasets::agree;
pub use engine::{
    PSS_HIGH_SPACING, PSS_WALK_PERIOD, PeakPss, ProcessTree, SHIM, end_group, polled, shim,
};
pub use rival::{Rival, clocks_agree};

use crate::case::{Case, Claim, Status};
use libtest_mimic::{Arguments, Completion, Conclusion, Failed, Trial};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs,
    hash::{BuildHasher, RandomState},
    io::ErrorKind,
    num::NonZeroUsize,
    path::{Component, Path, PathBuf},
    process::Command,
    time::{Duration, Instant, SystemTime},
};

pub type Metrics = BTreeMap<String, f64>;

pub fn worst(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.max(b)
    }
}

const RANDOM_SEEDS: u64 = 3;
pub type Measure = fn(&Evidence) -> Result<Metrics, String>;

type Reads = RefCell<BTreeSet<(String, String)>>;

pub struct Evidence {
    dir: PathBuf,
    inputs: Vec<(String, toml::Table)>,
    outputs: Vec<(String, Value)>,
    reads: Reads,
    missing: RefCell<BTreeSet<String>>,
}

pub struct Input<'a>(&'a toml::Table);

pub type Matrices = Vec<Vec<Vec<f64>>>;

pub struct Output<'a> {
    name: &'a str,
    value: &'a Value,
    reads: &'a Reads,
}

#[derive(Clone, Copy)]
enum Move {
    Up,
    Down,
    Random { seed: u64, mirror: bool },
}

impl Evidence {
    pub fn names(&self) -> Vec<&str> {
        self.inputs.iter().map(|(name, _)| name.as_str()).collect()
    }

    pub fn input(&self, name: &str) -> Result<Input<'_>, String> {
        self.inputs
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, table)| Input(table))
            .ok_or_else(|| format!("no input named {name}"))
    }

    pub fn output(&self, name: &str) -> Result<Output<'_>, String> {
        self.outputs
            .iter()
            .find(|(n, _)| n == name)
            .map(|(name, value)| Output {
                name,
                value,
                reads: &self.reads,
            })
            .ok_or_else(|| format!("no output for input {name}"))
    }

    pub fn warm(&self, name: &str) -> Result<Output<'_>, String> {
        self.output(&warm_name(name))
            .map_err(|_| format!("no warm outcome for {name}: name it in case.toml [relax]"))
    }

    pub fn reference(&self, file: &str) -> Result<String, String> {
        let inside = !file.is_empty()
            && Path::new(file)
                .components()
                .all(|c| matches!(c, Component::Normal(_)));
        if !inside {
            return Err(format!("reference/{file}: name a file inside reference/"));
        }
        fs::read_to_string(self.dir.join("reference").join(file)).map_err(|e| {
            if e.kind() == ErrorKind::NotFound {
                self.missing
                    .borrow_mut()
                    .insert(format!("reference/{file}"));
            }
            format!("reference/{file}: {e}")
        })
    }

    pub fn full_mesh_reference<T: serde::de::DeserializeOwned>(
        &self,
        name: &str,
    ) -> Result<T, String> {
        if self.input(name)?.symmetry()? != Some(false) {
            return Err(format!(
                "{name}: ABINIT runs the full k mesh: set kpoints.symmetry = false"
            ));
        }
        serde_json::from_str(&self.reference(&format!("{name}.json"))?)
            .map_err(|e| format!("reference/{name}.json: {e}"))
    }

    fn perturbed(&self, input: &str, field: &str, how: Move) -> Evidence {
        let mut state = match how {
            Move::Random { seed, .. } => seed,
            _ => 0,
        };
        let outputs = self
            .outputs
            .iter()
            .map(|(name, value)| {
                let mut value = value.clone();
                if name == input
                    && let Some(slot) = value.get_mut(field)
                {
                    *slot = perturb(slot, &mut state, how);
                }
                (name.clone(), value)
            })
            .collect();
        Evidence::new(&self.dir, self.inputs.clone(), outputs)
    }

    fn new(
        dir: &Path,
        inputs: Vec<(String, toml::Table)>,
        outputs: Vec<(String, Value)>,
    ) -> Evidence {
        Evidence {
            dir: dir.to_owned(),
            inputs,
            outputs,
            reads: Reads::default(),
            missing: RefCell::default(),
        }
    }
}

fn warm_name(name: &str) -> String {
    format!("{name}/warm")
}

fn perturb(value: &Value, state: &mut u64, how: Move) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(|v| perturb(v, state, how)).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), perturb(v, state, how)))
                .collect(),
        ),
        Value::Number(n) => {
            let sign = match how {
                Move::Up => 1.0,
                Move::Down => -1.0,
                Move::Random { mirror, .. } => {
                    *state = state
                        .wrapping_mul(6_364_136_223_846_793_005)
                        .wrapping_add(1);
                    let sign = if *state >> 63 == 0 { 1.0 } else { -1.0 };
                    if mirror { -sign } else { sign }
                }
            };
            if n.is_f64() {
                let x = n.as_f64().unwrap_or(0.0);
                json!(x + sign * 1e-3 * (1.0 + x.abs()))
            } else {
                json!(n.as_i64().unwrap_or(0) + sign as i64)
            }
        }
        other => other.clone(),
    }
}

fn float(value: &toml::Value) -> Option<f64> {
    value.as_float().or(value.as_integer().map(|i| i as f64))
}

impl Input<'_> {
    pub fn equal_apart_from(&self, other: &Input, keys: &[&str]) -> bool {
        let without = |input: &Input| {
            let mut table = input.0.clone();
            for key in keys {
                match key.split_once('.') {
                    Some((name, inner)) => {
                        if let Some(t) = table.get_mut(name).and_then(toml::Value::as_table_mut) {
                            t.remove(inner);
                        }
                    }
                    None => {
                        table.remove(*key);
                    }
                }
            }
            table
        };
        without(self) == without(other)
    }

    fn get(&self, path: &str) -> Option<&toml::Value> {
        let (table, key) = path.split_once('.')?;
        self.0.get(table)?.as_table()?.get(key)
    }

    fn numbers(&self, key: &str) -> Result<Vec<Vec<f64>>, String> {
        let rows = self
            .get(key)
            .and_then(toml::Value::as_array)
            .ok_or_else(|| format!("input has no array {key}"))?;
        rows.iter()
            .map(|row| {
                row.as_array()
                    .ok_or_else(|| format!("{key} rows must be arrays"))?
                    .iter()
                    .map(|x| float(x).ok_or_else(|| format!("{key} must hold numbers")))
                    .collect()
            })
            .collect()
    }

    fn triples(&self, key: &str) -> Result<Vec<[f64; 3]>, String> {
        self.numbers(key)?
            .into_iter()
            .map(|row| <[f64; 3]>::try_from(row).map_err(|_| format!("{key} rows need 3 numbers")))
            .collect()
    }

    pub fn species(&self) -> Result<Vec<String>, String> {
        if self.get("probe.rho_ij").is_some() {
            return Ok(vec![self.probe_rho_ij()?.0]);
        }
        let Some(value) = self.get("structure.species") else {
            return Ok(Vec::new());
        };
        value
            .as_array()
            .and_then(|list| list.iter().map(|v| v.as_str().map(str::to_owned)).collect())
            .ok_or_else(|| "structure.species must be a list of element symbols".into())
    }

    pub(crate) fn dataset_file(&self, element: &str) -> Option<String> {
        let files = self.0.get("datasets")?.get("files")?;
        files.get(element)?.as_str().map(str::to_owned)
    }

    pub fn family(&self) -> String {
        (self.get("datasets.family").and_then(toml::Value::as_str))
            .unwrap_or(datasets::DEFAULT_FAMILY)
            .to_owned()
    }

    pub fn probe_rho_ij(&self) -> Result<(String, Matrices), String> {
        let error = || "probe.rho_ij must name one element's [spin][i][j] numbers".to_owned();
        let table = self
            .get("probe.rho_ij")
            .and_then(toml::Value::as_table)
            .ok_or_else(error)?;
        let [(element, spins)] = table.iter().collect::<Vec<_>>()[..] else {
            return Err(error());
        };
        fn numbers(v: &toml::Value) -> Result<&Vec<toml::Value>, String> {
            v.as_array().ok_or_else(|| {
                "probe.rho_ij must name one element's [spin][i][j] numbers".to_owned()
            })
        }
        let rho = (numbers(spins)?.iter())
            .map(|m| {
                (numbers(m)?.iter())
                    .map(|row| {
                        numbers(row)?
                            .iter()
                            .map(|x| float(x).ok_or_else(error))
                            .collect()
                    })
                    .collect()
            })
            .collect::<Result<_, String>>()?;
        Ok((element.clone(), rho))
    }

    pub fn positions_fractional(&self) -> Result<Vec<[f64; 3]>, String> {
        self.triples("structure.positions_fractional")
    }

    pub fn cell_bohr(&self) -> Result<[[f64; 3]; 3], String> {
        <[[f64; 3]; 3]>::try_from(self.triples("structure.cell_bohr")?)
            .map_err(|_| "structure.cell_bohr needs 3 rows".to_owned())
    }

    pub fn kpoints(&self) -> Result<Vec<[f64; 3]>, String> {
        self.triples("kpoints.list")
    }

    pub fn mesh(&self) -> Result<[u64; 3], String> {
        let counts: Option<Vec<u64>> = (self.get("kpoints.mesh").and_then(toml::Value::as_array))
            .and_then(|m| {
                m.iter()
                    .map(|n| u64::try_from(n.as_integer()?).ok())
                    .collect()
            });
        (counts.and_then(|m| <[u64; 3]>::try_from(m).ok()))
            .ok_or_else(|| "input has no kpoints.mesh of 3 counts".to_owned())
    }

    pub fn number(&self, key: &str) -> Result<f64, String> {
        self.get(key)
            .and_then(float)
            .ok_or_else(|| format!("input has no number {key}"))
    }

    pub fn cutoff_ha(&self) -> Result<f64, String> {
        self.get("basis.cutoff_ha")
            .and_then(float)
            .ok_or_else(|| "input has no number basis.cutoff_ha".to_owned())
    }

    pub fn probe_charges(&self) -> Result<Vec<f64>, String> {
        self.list("probe.charges")
    }

    pub fn probe_exponents(&self) -> Result<Vec<f64>, String> {
        self.list("probe.exponents")
    }

    pub fn probe_positions_fractional(&self) -> Result<Vec<[f64; 3]>, String> {
        self.triples("probe.positions_fractional")
    }

    pub fn probe_points(&self) -> Result<Vec<Vec<f64>>, String> {
        self.numbers("probe.points")
    }

    pub fn functional(&self) -> Result<&str, String> {
        self.get("xc.functional")
            .and_then(toml::Value::as_str)
            .ok_or_else(|| "input has no string xc.functional".to_owned())
    }

    fn list(&self, key: &str) -> Result<Vec<f64>, String> {
        self.get(key)
            .and_then(toml::Value::as_array)
            .ok_or_else(|| format!("input has no array {key}"))?
            .iter()
            .map(|x| float(x).ok_or_else(|| format!("{key} must hold numbers")))
            .collect()
    }

    pub fn solver(&self) -> Result<Option<&str>, String> {
        self.get("bands.solver").map_or(Ok(None), |v| {
            v.as_str()
                .map(Some)
                .ok_or_else(|| "bands.solver must be a string".to_owned())
        })
    }

    pub fn symmetry(&self) -> Result<Option<bool>, String> {
        self.get("kpoints.symmetry").map_or(Ok(None), |v| {
            v.as_bool()
                .map(Some)
                .ok_or_else(|| "kpoints.symmetry must be true or false".to_owned())
        })
    }

    pub fn threads(&self) -> Result<Option<NonZeroUsize>, String> {
        self.get("parallel.threads").map_or(Ok(None), |v| {
            (v.as_integer())
                .and_then(|n| usize::try_from(n).ok())
                .and_then(NonZeroUsize::new)
                .map(Some)
                .ok_or_else(|| "parallel.threads must be a count".to_owned())
        })
    }

    pub fn bands(&self) -> Result<usize, String> {
        self.get("bands.count")
            .and_then(toml::Value::as_integer)
            .and_then(|b| usize::try_from(b).ok())
            .ok_or_else(|| "input has no integer bands.count".to_owned())
    }
}

impl Output<'_> {
    fn field(&self, key: &str) -> &Value {
        self.reads
            .borrow_mut()
            .insert((self.name.to_owned(), key.to_owned()));
        &self.value[key]
    }

    pub fn profile(&self) -> Result<&Value, String> {
        let profile = self.field("profile");
        match profile.is_object() {
            true => Ok(profile),
            false => Err(format!(
                "{}: output field profile is missing; set [outputs] profile = true",
                self.name
            )),
        }
    }

    pub fn basis_sizes(&self) -> Result<Vec<usize>, String> {
        let error = || "output field basis_sizes must be [k] counts".to_owned();
        self.field("basis_sizes")
            .as_array()
            .ok_or_else(error)?
            .iter()
            .map(|v| {
                v.as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or_else(error)
            })
            .collect()
    }

    pub fn ewald_energy_ha(&self) -> Result<f64, String> {
        self.number("ewald_energy_ha")
    }

    pub fn hartree_energy_ha(&self) -> Result<f64, String> {
        self.number("hartree_energy_ha")
    }

    pub fn paw_xc_energy_ha(&self) -> Result<[f64; 2], String> {
        let error = || "output field paw_xc_energy_ha must be [2] numbers".to_owned();
        match self.field("paw_xc_energy_ha").as_array().map(Vec::as_slice) {
            Some([ae, ps]) => Ok([
                ae.as_f64().ok_or_else(error)?,
                ps.as_f64().ok_or_else(error)?,
            ]),
            _ => Err(error()),
        }
    }

    pub fn paw_xc_d_ha(&self) -> Result<Matrices, String> {
        let error = || "output field paw_xc_d_ha must be [spin][i][j] numbers".to_owned();
        fn numbers(v: &Value) -> Result<&Vec<Value>, String> {
            v.as_array()
                .ok_or_else(|| "output field paw_xc_d_ha must be [spin][i][j] numbers".to_owned())
        }
        (numbers(self.field("paw_xc_d_ha"))?.iter())
            .map(|m| {
                (numbers(m)?.iter())
                    .map(|row| {
                        numbers(row)?
                            .iter()
                            .map(|x| x.as_f64().ok_or_else(error))
                            .collect()
                    })
                    .collect()
            })
            .collect()
    }

    pub fn xc_energy_density_ha_bohr3(&self) -> Result<Vec<[f64; 2]>, String> {
        let error =
            || "output field xc_energy_density_ha_bohr3 must be [point][2] numbers".to_owned();
        self.field("xc_energy_density_ha_bohr3")
            .as_array()
            .ok_or_else(error)?
            .iter()
            .map(|pair| match pair.as_array().map(Vec::as_slice) {
                Some([x, c]) => Ok([x.as_f64().ok_or_else(error)?, c.as_f64().ok_or_else(error)?]),
                _ => Err(error()),
            })
            .collect()
    }

    fn number(&self, key: &str) -> Result<f64, String> {
        self.field(key)
            .as_f64()
            .ok_or_else(|| format!("output field {key} must be a number"))
    }

    pub fn energy_ha(&self, key: &str) -> Result<f64, String> {
        if !key.ends_with("_energy_ha") {
            return Err(format!("{key} is not an energy field"));
        }
        self.number(key)
    }

    pub fn energies(&self) -> Result<BTreeMap<String, f64>, String> {
        (self.value.as_object().into_iter().flat_map(|m| m.keys()))
            .filter(|key| key.ends_with("_energy_ha"))
            .map(|key| Ok((key.clone(), self.energy_ha(key)?)))
            .collect()
    }

    pub fn largest_energy_difference(&self, other: &Output, factor: f64) -> Result<f64, String> {
        let (ours, theirs) = (self.energies()?, other.energies()?);
        if !ours.keys().eq(theirs.keys()) {
            return Err(format!(
                "{} and {} print different energy terms",
                self.name, other.name
            ));
        }
        Ok((ours.iter())
            .map(|(key, x)| (theirs[key] - factor * x).abs())
            .fold(0.0, f64::max))
    }

    pub fn fermi_level_ha(&self) -> Result<f64, String> {
        self.number("fermi_level_ha")
    }

    pub fn magnetization_bohr_magneton(&self) -> Result<f64, String> {
        self.number("magnetization_bohr_magneton")
    }

    pub fn forces_ha_bohr(&self) -> Result<Vec<[f64; 3]>, String> {
        self.triples("forces_ha_bohr", "atom")
    }

    pub fn stress_ha_bohr3(&self) -> Result<[[f64; 3]; 3], String> {
        let rows = self.triples("stress_ha_bohr3", "i")?;
        <[[f64; 3]; 3]>::try_from(rows)
            .map_err(|_| "output field stress_ha_bohr3 must be [3][3] numbers".into())
    }

    pub fn discretization(&self) -> Result<Discretization, String> {
        Discretization::of(self.field("discretization")).map_err(|e| format!("{}: {e}", self.name))
    }

    pub fn scf_steps(&self) -> Result<usize, String> {
        self.field("scf_steps")
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(|| "output field scf_steps must be a count".to_owned())
    }

    pub fn kpoints_fractional(&self) -> Result<Vec<[f64; 3]>, String> {
        self.triples("kpoints_fractional", "k")
    }

    fn triples(&self, key: &str, row: &str) -> Result<Vec<[f64; 3]>, String> {
        let error = || format!("output field {key} must be [{row}][3] numbers");
        self.field(key)
            .as_array()
            .ok_or_else(error)?
            .iter()
            .map(|k| match k.as_array().map(Vec::as_slice) {
                Some([a, b, c]) => {
                    let n = |v: &Value| v.as_f64().ok_or_else(error);
                    Ok([n(a)?, n(b)?, n(c)?])
                }
                _ => Err(error()),
            })
            .collect()
    }

    pub fn kpoint_weights(&self) -> Result<Vec<f64>, String> {
        let error = || "output field kpoint_weights must be [k] numbers".to_owned();
        self.field("kpoint_weights")
            .as_array()
            .ok_or_else(error)?
            .iter()
            .map(|w| w.as_f64().ok_or_else(error))
            .collect()
    }

    pub fn occupations(&self) -> Result<Vec<Vec<Vec<f64>>>, String> {
        self.cube("occupations")
    }

    pub fn eigenvalues_ha(&self) -> Result<Vec<Vec<Vec<f64>>>, String> {
        self.cube("eigenvalues_ha")
    }

    fn cube(&self, key: &str) -> Result<Vec<Vec<Vec<f64>>>, String> {
        let error = || format!("output field {key} must be [spin][k][band] numbers");
        let array = |v: &Value| v.as_array().cloned().ok_or_else(error);
        array(self.field(key))?
            .iter()
            .map(|spin| {
                array(spin)?
                    .iter()
                    .map(|k| {
                        array(k)?
                            .iter()
                            .map(|e| e.as_f64().ok_or_else(error))
                            .collect()
                    })
                    .collect()
            })
            .collect()
    }
}

#[derive(Clone, Copy)]
enum Timed {
    Input(Option<f64>),
    Frozen(rival::FrozenStop),
}

pub(crate) struct Block<'a> {
    input: &'a str,
    rival: Option<rival::Job>,
    stop: Timed,
    index: usize,
    threads: Option<NonZeroUsize>,
    table: toml::Table,
    text: String,
    datasets: &'a [(String, Vec<u8>)],
    atoms: usize,
}

impl<'a> Block<'a> {
    pub(crate) fn claimed(
        input: &'a str,
        index: usize,
        threads: Option<NonZeroUsize>,
        table: &toml::Table,
        rivals: Option<&rival::Rivals>,
        (datasets, atoms): (&'a [(String, Vec<u8>)], usize),
    ) -> Result<Self, String> {
        let table = match rivals {
            Some(r) => at_abinit_cutoff(table, &r.claim_cutoff())?.0,
            None => table.clone(),
        };
        Block::new(input, index, threads, table, datasets, atoms)
    }

    fn new(
        input: &'a str,
        index: usize,
        threads: Option<NonZeroUsize>,
        mut table: toml::Table,
        datasets: &'a [(String, Vec<u8>)],
        atoms: usize,
    ) -> Result<Self, String> {
        if let Some(p) = threads {
            at_threads(&mut table, p, true)?;
        }
        let text = toml::to_string(&table).map_err(|e| e.to_string())?;
        let input_stop = (table
            .get("scf")
            .and_then(|scf| scf.get("energy_tolerance_ha")))
        .and_then(toml::Value::as_float);
        Ok(Block {
            input,
            rival: None,
            stop: Timed::Input(input_stop),
            index,
            threads,
            table,
            text,
            datasets,
            atoms,
        })
    }

    fn at(&self) -> String {
        let code = (self.rival.as_ref()).map_or_else(String::new, |_| format!("{}: ", self.code()));
        match self.threads {
            Some(p) => format!("{code}{} at {p} threads", self.input),
            None => format!("{code}{}", self.input),
        }
    }

    fn code(&self) -> speed::Code {
        (self.rival.as_ref()).map_or(speed::Code::Orbitar, |r| speed::Code::Rival(r.code))
    }

    fn stopped(&self, stop_ha: f64) -> Result<String, engine::Failure> {
        self.input_at(stop_ha, false)
    }

    fn stressed(&self, stop_ha: f64) -> Result<String, engine::Failure> {
        self.input_at(stop_ha, true)
    }

    pub(crate) fn input_at(&self, stop_ha: f64, stress: bool) -> Result<String, engine::Failure> {
        let mut table = self.table.clone();
        engine::set(&mut table, "scf", "energy_tolerance_ha", stop_ha.into())
            .map_err(engine::Failure::Harness)?;
        if stress {
            engine::set(&mut table, "outputs", "stress", true.into())
                .map_err(engine::Failure::Harness)?;
        }
        toml::to_string(&table).map_err(|e| engine::Failure::Harness(e.to_string()))
    }

    fn rival(&self, code: rival::Rival, rivals: &rival::Rivals) -> Result<Block<'a>, String> {
        let p = self.threads.map_or(1, NonZeroUsize::get);
        let cell = rival::Cell::parse(&self.table)?;
        Ok(Block {
            rival: Some(rivals.job(code, cell, p, self.datasets)?),
            table: self.table.clone(),
            text: String::new(),
            ..*self
        })
    }

    fn stop(&self) -> Option<f64> {
        match self.stop {
            Timed::Input(stop) => stop,
            Timed::Frozen(frozen) => Some(frozen.stop()),
        }
    }

    fn criterion(&self) -> Option<rival::Criterion> {
        match self.stop {
            Timed::Input(_) => None,
            Timed::Frozen(_) => Some(rival::Criterion::timed(self.rival.as_ref().map(|j| j.code))),
        }
    }

    fn exit_checked(&self) -> bool {
        self.criterion().is_some()
    }

    fn pair_start(&self) -> Option<f64> {
        match self.stop {
            Timed::Input(_) => None,
            Timed::Frozen(frozen) => Some(frozen.coarse()),
        }
    }

    fn stress_start(&self, code: rival::Rival, energy_stop: f64) -> f64 {
        (self.pair_start())
            .unwrap_or_else(|| code.stop_kind(rival::Mode::Stress).start_or(energy_stop))
    }

    fn step_cap(&self) -> Option<usize> {
        (self
            .table
            .get("scf")
            .and_then(|scf| scf.get("max_iterations")))
        .and_then(toml::Value::as_integer)
        .and_then(|n| usize::try_from(n).ok())
    }

    fn in_flight(&self) -> Result<usize, String> {
        if self.rival.is_some() {
            return Ok(1);
        }
        let input = Input(&self.table);
        let k = match input.mesh() {
            Ok(mesh) => usize::try_from(mesh.iter().product::<u64>()).map_err(|e| e.to_string())?,
            Err(_) => input.kpoints()?.len(),
        };
        let k = k * if self.table.contains_key("spin") {
            2
        } else {
            1
        };
        Ok(k.min(speed::ORBITAR_SOLVES_IN_FLIGHT))
    }

    fn comparable(&self) -> speed::Comparable {
        let frozen =
            (self.rival.as_ref()).map_or_else(String::new, |job| format!("{:?}", job.frozen));
        let mut elements = Input(&self.table).species().unwrap_or_default();
        elements.sort();
        elements.dedup();
        (self.code(), frozen, self.threads, elements)
    }

    fn gamma(&self) -> Option<String> {
        let cell = rival::Cell::parse(&self.table).ok()?;
        if !cell.gamma_only() {
            return None;
        }
        let mode = match &self.rival {
            None => "real: orbitaR pairs G with -G at k = 0".to_owned(),
            Some(job) if job.code == rival::Rival::Qe => "real: K_POINTS gamma".to_owned(),
            Some(job) => match (job.layout.lines().iter().chain(&job.mixing))
                .find(|l| l.starts_with("istwfk"))
            {
                Some(line) => format!("set by the layout's `{line}`; ABINIT's istwfk 1 is complex"),
                None => "real: ABINIT's default istwfk at Γ".to_owned(),
            },
        };
        Some(mode)
    }

    fn floor_ha(&self) -> f64 {
        (self.rival.as_ref())
            .and_then(|job| job.claim.as_ref()?.floor_ha)
            .unwrap_or(0.0)
    }
}

fn at_abinit_cutoff(
    table: &toml::Table,
    cutoffs: &rival::ClaimCutoff,
) -> Result<(toml::Table, (f64, f64)), String> {
    let (cutoff, density) = cutoffs.of(&rival::Cell::parse(table)?)?;
    let mut table = table.clone();
    engine::set(&mut table, "basis", "cutoff_ha", cutoff.into())?;
    engine::set(&mut table, "basis", "density_cutoff_ha", density.into())?;
    Ok((table, (cutoff, density)))
}

const GPA_PER_HA_BOHR3: f64 = 29_421.015_697;

pub(crate) fn pressure_gpa(stdout: &str) -> Result<f64, String> {
    let out: Value =
        serde_json::from_str(stdout).map_err(|e| format!("the outcome is not JSON: {e}"))?;
    let sigma: [[f64; 3]; 3] = serde_json::from_value(out["stress_ha_bohr3"].clone())
        .map_err(|_| "the outcome holds no stress_ha_bohr3 [3][3]".to_owned())?;
    Ok(-(sigma[0][0] + sigma[1][1] + sigma[2][2]) / 3.0 * GPA_PER_HA_BOHR3)
}

const STRESS_CASE: &str = "15_stress_derivative";
const SPIN_STRESS_NOTE: &str = "orbitaR's spin stress has no derivative case yet";

fn spin_stress_case(root: &Path) -> bool {
    inputs(root, &root.join("benchmarks").join(STRESS_CASE), None).is_ok_and(|(all, _)| {
        (all.iter()).any(|(_, text)| {
            toml::from_str::<toml::Table>(text).is_ok_and(|t| t.contains_key("spin"))
        })
    })
}

fn compressed(table: &toml::Table, volume_scale: f64) -> Result<toml::Table, String> {
    let s = volume_scale.cbrt();
    let mut table = table.clone();
    let rows = (table.get_mut("structure"))
        .and_then(|t| t.get_mut("cell_bohr"))
        .and_then(toml::Value::as_array_mut)
        .ok_or("the input has no structure.cell_bohr to scale")?;
    for row in rows.iter_mut() {
        for x in row
            .as_array_mut()
            .ok_or("structure.cell_bohr rows must be arrays")?
        {
            let v = (x.as_float())
                .or_else(|| x.as_integer().map(|n| n as f64))
                .ok_or("structure.cell_bohr must hold numbers")?;
            *x = (v * s).into();
        }
    }
    Ok(table)
}

pub fn certified_calibration_rows(
    root: &Path,
) -> Result<BTreeMap<String, [Vec<String>; 2]>, String> {
    let rivals = rival::Rivals::load(root, &root.join("rivals"))?;
    let mut by_code = BTreeMap::new();
    for &code in rival::Rival::all() {
        let [mut kept, mut lost] = [Vec::new(), Vec::new()];
        for (path, rows) in &rivals.tuned.of(code).calibration {
            for row in rows.iter().filter(|r| r[2].is_finite() && r[4].is_finite()) {
                let name = format!("{path} at {} Ha", row[0]);
                match rivals.certified_row(code, path, *row)[4].is_finite() {
                    true => kept.push(name),
                    false => lost.push(name),
                }
            }
        }
        by_code.insert(code.adapter().name().to_owned(), [kept, lost]);
    }
    Ok(by_code)
}

pub fn rival_layout_policies(root: &Path) -> Result<BTreeMap<String, String>, String> {
    let settings = rival::settings(root)?;
    (rival::Rival::all().iter())
        .map(|&code| {
            let kpoints = rival::layout_kpoints(root, &settings, code)?;
            let policy = rival::layout_policy(code, &settings.threads, &kpoints);
            Ok((code.adapter().name().to_owned(), policy))
        })
        .collect()
}

struct RivalPaths<'a> {
    id: &'a str,
    held: &'a BTreeMap<String, Option<String>>,
}

impl RivalPaths<'_> {
    fn own(&self, name: &str) -> String {
        rival::input_path(self.id, name)
    }

    fn calibration(
        &self,
        rivals: &rival::Rivals,
        code: rival::Rival,
        name: &str,
        cell: &rival::Cell,
    ) -> Result<Option<(rival::Row, String)>, String> {
        let cutoff = rivals.cutoff(code, cell)?;
        if let Some(anchor) = self.anchor(rivals, name, cell)? {
            return match rivals.calibrated_own(code, &anchor, cutoff) {
                Some(row) => Ok(Some(row)),
                None => Err(format!(
                    "{name}: a fold-equivalent repeat of {anchor}, a calibration cell, takes its accuracy from that \
                     matched row alone, and {} has none at {cutoff} Ha; run `cargo xtask rivals calibrate --cell \
                     {anchor}` on the node",
                    code.adapter().name()
                )),
            };
        }
        if self.held.get(name) != Some(&None) {
            return rivals.calibrated(code, &self.keyed(name), cell, cutoff);
        }
        let own = self.own(name);
        match rivals.calibrated_own(code, &own, cutoff) {
            Some(row) => Ok(Some(row)),
            None => Err(format!(
                "held-out {name}: no calibration of its own; run `cargo xtask rivals calibrate --cell {own}`"
            )),
        }
    }

    fn anchor(
        &self,
        rivals: &rival::Rivals,
        name: &str,
        cell: &rival::Cell,
    ) -> Result<Option<String>, String> {
        let (own, base) = (self.own(name), rival::input_path(self.id, "input"));
        let tuned_own = rival::Rival::all()
            .iter()
            .any(|&code| rivals.tuned.of(code).calibration.contains_key(&own));
        if name == "input" || self.held.contains_key(name) || tuned_own {
            return Ok(None);
        }
        if !rivals.settings.calibration_cells.contains(&base) {
            return Ok(None);
        }
        let anchor = rivals.cell_at(&base)?;
        Ok(cell.repeats(&anchor).map(|_| base))
    }

    fn matched(&self, name: &str, from: &str) -> bool {
        name != "input"
            && !self.held.contains_key(name)
            && from == rival::input_path(self.id, "input")
            && from != self.own(name)
    }

    fn variant(&self, name: &str) -> String {
        match self.held.get(name) {
            None => "a case input".to_owned(),
            Some(Some(base)) => format!("a held-out variant of {base}"),
            Some(None) => "a held-out variant beyond the generators".to_owned(),
        }
    }

    fn keyed(&self, name: &str) -> String {
        rival::input_path(
            self.id,
            (self.held.get(name).cloned().flatten())
                .as_deref()
                .unwrap_or(name),
        )
    }
}

fn borrows(paths: &RivalPaths, b: &Block, rivals: &rival::Rivals) -> bool {
    let abinit = rival::Rival::Abinit;
    let path = paths.own(b.input);
    (rival::Cell::parse(&b.table))
        .and_then(|cell| paths.calibration(rivals, abinit, b.input, &cell))
        .is_ok_and(|row| row.is_some_and(|(_, from)| from != path))
}

fn accuracies(
    paths: &RivalPaths,
    blocks: &[Block],
    timed: &mut [speed::Timed],
    rivals: &rival::Rivals,
    pressures: &BTreeMap<(speed::Code, usize), Result<f64, String>>,
    compressed: &BTreeMap<(speed::Code, usize), Result<f64, String>>,
    spin_stress_case: bool,
) -> Vec<String> {
    let abinit = rival::Rival::Abinit;
    let target = rivals.settings.target.energy_difference_ha_per_atom;
    let target_p = rivals.settings.target.pressure_gpa;
    let path = |b: &Block| paths.own(b.input);
    let calibrated = |code: rival::Rival, b: &Block| {
        rival::Cell::parse(&b.table)
            .and_then(|cell| paths.calibration(rivals, code, b.input, &cell))
    };
    let basis = |b: &Block, from: &str| match (from == path(b), paths.matched(b.input, from)) {
        (true, _) => "own".to_owned(),
        (false, true) => format!(
            "matched anchor {from}: a fold-equivalent repeat at the same cutoff, energy and pressure residuals from that one row"
        ),
        (false, false) => format!("borrowed from {from}"),
    };
    let e_p_from = |b: &Block, from: &str| match from == path(b) || paths.matched(b.input, from) {
        true => format!("{from}'s row"),
        false => "the largest pressure error among the rows of cells with its elements".to_owned(),
    };
    let pressure_of = |b: &Block| {
        (pressures.get(&(b.code(), b.index)).cloned())
            .unwrap_or_else(|| Err("no reference run with stress".to_owned()))
    };
    let mut failures = Vec::new();
    for (i, b) in blocks.iter().enumerate() {
        if timed[i].record.refused.is_some() {
            continue;
        }
        let code = b.rival.as_ref().map_or(abinit, |r| r.code);
        let calibration = match calibrated(code, b) {
            Ok(row) => row,
            Err(e) => {
                failures.push(format!("{}: {e}", b.at()));
                None
            }
        };
        let row = calibration.as_ref().map(|(row, _)| *row);
        let from = calibration.as_ref().map(|(_, from)| basis(b, from));
        let own = calibration
            .as_ref()
            .is_some_and(|(_, from)| *from == path(b));
        let (e, e_abs, e_p) = (row.map(|r| r[1]), row.map(|r| r[3]), row.map(|r| r[2]));
        if b.rival.is_some() {
            timed[i].record.accuracy = Some(reference::Accuracy::Theirs(reference::Theirs {
                e_ha_per_atom: e,
                e_abs_ha_per_atom: e_abs,
                e_p_gpa: e_p,
                p_gpa: row.map(|r| r[4]),
                pressure_unmeasured: (e_p.is_none_or(|p| !p.is_finite()))
                    .then(|| "no certified cutoff pressure residual".to_owned()),
                basis: from,
                target_energy_difference_ha_per_atom: target,
                target_pressure_gpa: target_p,
            }));
            continue;
        }
        let theirs =
            speed::abinit_block(timed.iter().map(|t| &t.record), b.input).and_then(|t| t.e_ref_ha);
        let atoms = b.atoms as f64;
        let ours_e1 = timed[i].record.e_ref_ha;
        let d_e1 = (theirs.zip(ours_e1)).map(|(a, o)| reference::gap(o, a) / atoms);
        let e2 = |code: speed::Code| {
            (compressed.get(&(code, b.index)).cloned())
                .unwrap_or_else(|| Err("no run at V₂".to_owned()))
        };
        let (ours_e2, theirs_e2) = (e2(speed::Code::Orbitar), e2(speed::Code::Rival(abinit)));
        let d = match (ours_e1, &ours_e2, theirs, &theirs_e2) {
            (Some(o1), Ok(o2), Some(a1), Ok(a2)) => {
                Some(reference::difference_gap([o1, *o2], [a1, *a2], atoms))
            }
            _ => None,
        };
        let ours = pressure_of(b);
        let abinit_block = (blocks.iter())
            .find(|o| o.input == b.input && o.rival.as_ref().is_some_and(|r| r.code == abinit));
        let theirs_p = match (row, own) {
            (Some(r), true) if !r[4].is_nan() => Ok(r[4]),
            (Some(_), true) => {
                Err("ABINIT's row at its frozen cutoff holds no pressure".to_owned())
            }
            (Some(_), false) => abinit_block
                .ok_or_else(|| "no ABINIT block runs this input".to_owned())
                .and_then(pressure_of)
                .map_err(|e| format!("ABINIT's reference run at c, its row being borrowed: {e}")),
            (None, _) => Err("ABINIT has no calibration row at its frozen cutoff".to_owned()),
        };
        let measured = ours.clone().and_then(|o| {
            Ok((
                o,
                theirs_p.clone()?,
                e_p.filter(|v| v.is_finite())
                    .ok_or("uncertified cutoff pressure residual")?,
            ))
        });
        let d_p = measured
            .as_ref()
            .ok()
            .map(|&(o, a, _)| reference::gap(o, a));
        let holds_p = (d_p.zip(e_p)).map(|(d_p, e_p)| reference::score(d_p, e_p) <= target_p);
        timed[i].record.accuracy = Some(reference::Accuracy::Ours(Box::new(reference::Ours {
            d_ha_per_atom: d,
            d_e1_ha_per_atom: d_e1,
            e2_orbitar_ha: ours_e2.as_ref().ok().copied(),
            e2_abinit_ha: theirs_e2.as_ref().ok().copied(),
            e2_unmeasured: [
                ours_e2.as_ref().err().cloned(),
                theirs_e2.as_ref().err().cloned(),
            ],
            e_ha_per_atom: e,
            e_abs_ha_per_atom: e_abs,
            basis: from,
            bound: "2d + e".to_owned(),
            target_energy_difference_ha_per_atom: target,
            p_orbitar_gpa: ours.as_ref().ok().copied(),
            p_abinit_gpa: theirs_p.as_ref().ok().copied(),
            p_abinit_from: row.map(|_| match own {
                true => "its calibration row".to_owned(),
                false => "its reference run at c".to_owned(),
            }),
            e_p_from: calibration.as_ref().map(|(_, from)| e_p_from(b, from)),
            d_p_gpa: d_p,
            e_p_gpa: e_p,
            bound_p: "2 d_P + e_P".to_owned(),
            target_pressure_gpa: target_p,
            pressure_holds: holds_p,
            pressure_unmeasured: measured.as_ref().err().cloned(),
            spin: b.table.contains_key("spin"),
            note: (b.table.contains_key("spin") && !spin_stress_case)
                .then(|| SPIN_STRESS_NOTE.to_owned()),
        })));
        if first_of(blocks, b) != i {
            continue;
        }
        match (d, e) {
            (Some(d), Some(e)) if reference::score(d, e) <= target => {}
            (Some(d), Some(e)) => failures.push(format!(
                "{}: at ABINIT's frozen cutoff, 2d + e = 2 · {d:e} + {e:e} Ha per atom is past the target {target:e}",
                b.input
            )),
            _ => failures.push(format!(
                "{}: at ABINIT's frozen cutoff, the accuracy is unmeasured (d {d:?}, e {e:?})",
                b.input
            )),
        }
        match measured.as_ref().map(|&(o, a, e_p)| (reference::gap(o, a), e_p)) {
            Ok((d_p, e_p)) if reference::score(d_p, e_p) <= target_p => {}
            Ok((d_p, e_p)) => failures.push(format!(
                "{}: at ABINIT's frozen cutoff, 2 d_P + e_P = 2 · {d_p:e} + {e_p:e} GPa is past the target {target_p:e}",
                b.input
            )),
            Err(why) => failures.push(format!(
                "{}: at ABINIT's frozen cutoff, the pressure is unmeasured: {why}",
                b.input
            )),
        }
    }
    failures
}

fn first_of(blocks: &[Block], b: &Block) -> usize {
    (blocks.iter())
        .position(|o| {
            o.index == b.index
                && o.rival.as_ref().map(|r| r.code) == b.rival.as_ref().map(|r| r.code)
        })
        .unwrap_or_default()
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Pass,
    Fail(String),
    Planned(String),
    Promote,
    Shard,
    Skipped,
}

struct HeldOut {
    inputs: Vec<(String, String)>,
    held: BTreeMap<String, Option<String>>,
    tuned: Vec<String>,
}

pub(crate) const PILOT: &str = "pilot (ORBITAR_PILOT): one timed run per block prices the claim run; the record proves no claim";

#[derive(Clone)]
pub struct Session {
    root: PathBuf,
    bin: PathBuf,
    engine_sha256: String,
    tier: Tier,
    records: PathBuf,
    seed: u64,
    seed_fixed: bool,
    rivals: Option<PathBuf>,
    filter: Option<Vec<String>>,
    held_out: Option<PathBuf>,
    table: Option<PathBuf>,
    pilot: bool,
    load: Option<PathBuf>,
    guard_bytes: f64,
    containment: Option<engine::Containment>,
    contain_required: bool,
    rival_records: Option<PathBuf>,
}

impl Session {
    fn at_v2(
        &self,
        b: &Block,
        volume_scale: f64,
        rivals: &rival::Rivals,
        timeout: Duration,
    ) -> Result<f64, String> {
        let text = |f: engine::Failure| match f {
            engine::Failure::Harness(e) | engine::Failure::Engine(e) => e,
        };
        let stop = speed::reference_stop(b).map_err(text)?;
        let run = match &b.rival {
            Some(job) => {
                let cell = rival::Cell::parse(&b.table)?.scaled(volume_scale);
                let p = b.threads.map_or(1, NonZeroUsize::get);
                let job = rivals.job(job.code, cell, p, b.datasets)?;
                let modes = (rival::Mode::Energy, rival::Clocks::Warning);
                rivals
                    .run(&job, b.datasets, stop, modes.0, modes.1, timeout)
                    .map_err(text)?
                    .run
            }
            None => {
                let mut table = compressed(&b.table, volume_scale)?;
                engine::set(&mut table, "scf", "energy_tolerance_ha", stop.into())?;
                let input = toml::to_string(&table).map_err(|e| e.to_string())?;
                engine::once(&self.bin, &input, b.datasets, timeout).map_err(text)?
            }
        };
        (run.steps.last())
            .map(|s| s.free_energy_ha)
            .ok_or_else(|| format!("{}: its run at V₂ printed no step line", b.at()))
    }

    pub fn new(root: &Path, bin: &Path, tier: Tier, records: &Path) -> Session {
        let nanos = unix_ms();
        Session {
            root: root.to_owned(),
            bin: bin.to_owned(),
            engine_sha256: fs::read(bin)
                .map(|b| crate::lock::hex(&Sha256::digest(b)))
                .unwrap_or_else(|e| format!("unreadable: {e}")),
            tier,
            records: records.to_owned(),
            seed: RandomState::new().hash_one(nanos),
            seed_fixed: false,
            rivals: None,
            filter: None,
            held_out: None,
            table: None,
            pilot: false,
            load: None,
            guard_bytes: speed::PEAK_PSS_GUARD_BYTES,
            containment: None,
            contain_required: false,
            rival_records: None,
        }
    }

    pub fn contained(&self) -> Result<(), String> {
        let tree_wide = (self.containment.as_ref()).is_some_and(engine::Containment::tree_wide);
        match self.contain_required && !tree_wide {
            true => Err(format!(
                "a claim (not a pilot) runs each timed process tree in a `systemd-run --user --scope` with MemoryMax \
                 {} GB, and no such scope works from this PATH; `prlimit --as` bounds each process alone, so it \
                 serves a pilot (ORBITAR_PILOT=1) only",
                self.guard_bytes / 1e9
            )),
            false => Ok(()),
        }
    }

    pub fn with_memory_guard(mut self, bytes: f64) -> Session {
        self.guard_bytes = bytes;
        self
    }

    pub fn with_load(mut self, proc: &Path) -> Session {
        self.load = Some(proc.to_owned());
        self
    }

    pub fn with_held_out(mut self, dir: &Path) -> Session {
        self.held_out = Some(dir.to_owned());
        self
    }

    pub fn with_filter(mut self, selectors: Vec<String>) -> Session {
        self.filter = Some(selectors);
        self
    }

    pub fn with_table(mut self, path: &Path) -> Session {
        self.table = Some(path.to_owned());
        self
    }

    pub fn with_pilot(mut self) -> Session {
        self.pilot = true;
        self
    }

    pub fn with_rival_records(mut self, dir: &Path) -> Session {
        self.rival_records = Some(dir.to_owned());
        self
    }

    pub fn with_rivals(mut self, prefix: &Path) -> Session {
        self.rivals = Some(prefix.to_owned());
        self
    }

    pub fn from_vars(
        root: &Path,
        var: impl Fn(&str) -> Option<OsString>,
    ) -> Result<Option<Session>, String> {
        let Some(bin) = var("ORBITAR_BIN") else {
            return Ok(None);
        };
        let text = |key: &str| var(key).map(|v| v.to_string_lossy().into_owned());
        let name = text("ORBITAR_TIER").unwrap_or_else(|| "push".into());
        let tier = Tier::parse(&name).ok_or_else(|| format!("unknown tier {name}"))?;
        let records = var("ORBITAR_RECORD_DIR")
            .map_or_else(|| root.join("target/benchmarks").join(&name), PathBuf::from);
        let mut session = Session::new(root, Path::new(&bin), tier, &records);
        if tier == Tier::Claim {
            session.load = Some(PathBuf::from("/proc"));
        }
        session.rivals = var("ORBITAR_RIVALS").map(PathBuf::from);
        session.held_out = var("ORBITAR_HELDOUT").map(PathBuf::from);
        if let Some(seed) = text("ORBITAR_SEED") {
            session.seed = seed.parse().map_err(|_| "ORBITAR_SEED must be a u64")?;
            session.seed_fixed = true;
        }
        if let Some(pilot) = text("ORBITAR_PILOT") {
            if pilot != "1" || tier != Tier::Claim {
                return Err(format!(
                    "ORBITAR_PILOT must be 1 and runs in the claim tier alone, not `{pilot}` in {name}"
                ));
            }
            session.pilot = true;
        }
        if let Some(dir) = var(reuse::VAR) {
            reuse::allowed(tier, session.pilot)?;
            session.rival_records = Some(PathBuf::from(dir));
        }
        if let Some(filter) = text("ORBITAR_CASE_FILTER") {
            if tier != Tier::Node {
                return Err(filter_refused(tier));
            }
            let selectors: Vec<String> = filter.split(',').map(|s| s.trim().to_owned()).collect();
            if selectors.iter().any(String::is_empty) {
                return Err(format!(
                    "ORBITAR_CASE_FILTER `{filter}` holds an empty selector; separate input names by commas"
                ));
            }
            session.filter = Some(selectors);
        }
        if let Some(table) = var("ORBITAR_DATASET_TABLE") {
            if tier != Tier::Node {
                return Err(format!(
                    "ORBITAR_DATASET_TABLE runs only in the node tier, where the tuning case runs, not in {name}"
                ));
            }
            session.table = Some(PathBuf::from(table));
        }
        if tier.policy().speed.is_some() {
            session.containment = engine::Containment::probe(&var, session.guard_bytes as u64);
            session.contain_required = tier == Tier::Claim && !session.pilot;
        }
        Ok(Some(session))
    }

    pub fn evaluate(&self, id: &str, measure: Measure) -> Outcome {
        let case = match Case::load(&self.root, id) {
            Ok(case) => case,
            Err(e) => return Outcome::Fail(e),
        };
        if !self.tier.includes(case.tier()) || case.status() == Status::Retired {
            return Outcome::Skipped;
        }
        let started = unix_ms();
        let mut trace = Trace::default();
        let mut failures = engine::contained(self.containment.clone(), || {
            self.attempt(id, &case, measure, &mut trace)
        });
        if self.pilot {
            failures.push(PILOT.to_owned());
        }
        let outcome = match (case.status(), failures.is_empty(), trace.faulted) {
            (_, _, true) | (Status::Active, false, _) => Outcome::Fail(failures.join("; ")),
            (_, true, _) if self.filter.is_some() || self.table.is_some() => Outcome::Shard,
            (Status::Planned, true, _) => Outcome::Promote,
            (Status::Planned, false, _) => Outcome::Planned(failures.join("; ")),
            (_, true, _) => Outcome::Pass,
            (_, false, _) => Outcome::Fail(failures.join("; ")),
        };
        let name = match &outcome {
            Outcome::Pass => "pass",
            Outcome::Promote => "promote",
            Outcome::Planned(_) => "planned",
            Outcome::Shard => "shard",
            _ => "fail",
        };
        let mut record = json!({
            "schema": record::SCHEMA,
            "case": id,
            "tier": self.tier.name(),
            "case_tier": case.tier().name(),
            "status": format!("{:?}", case.status()).to_lowercase(),
            "outcome": name,
            "failures": failures,
            "metrics": trace.metrics,
            "tolerance": case.tolerance(),
            "readouts": readouts(&trace.metrics, case.tolerance()),
            "inputs": trace.inputs,
            "filter": self.filter,
            "table": trace.table,
            "repeats": case.repeats(),
            "runs_s": trace.runs_s,
            "peak_rss_bytes": trace.peak_rss_bytes,
            "peak_pss_bytes": trace.peak_pss_bytes,
            "threads": self.tier.policy().speed.map(|s| s.threads),
            "speed": trace.speed,
            "skipped": trace.skipped,
            "versus": trace.versus,
            "held_out": trace.held_out,
            "load": trace.load,
            "tuned": trace.tuned,
            "relaxations": trace.relaxations,
            "rotation_s": trace.rotation_s,
            "rotation_max": trace.rotation.as_ref().map(|r| r.max),
            "rotation_used": trace.rotation.as_ref().map(|r| r.used),
            "rotation_field": trace.rotation.as_ref().and_then(|r| r.field.as_ref()).map(|f| &f.0),
            "spent_s": trace.spent_s,
            "started_unix_ms": started,
            "seed": self.seed.to_string(),
            "seed_fixed": self.seed_fixed,
            "pilot": self.pilot,
            "engine_sha256": self.engine_sha256,
            "lock": { "case": crate::lock::digest(&self.root, id), "harness": crate::lock::digest(&self.root, crate::lock::HARNESS) },
            "commit": git(&self.root, &["rev-parse", "HEAD"]),
            "dirty": !git(&self.root, &["status", "--porcelain"]).is_empty(),
            "rustc": rustc(),
            "node": crate::node::block(&self.root, self.rivals.as_deref()),
            "containment": self.containment.as_ref().map(engine::Containment::describe),
        });
        record["why"] = json!(case.why());
        record["rival_reuse"] = trace.rival_reuse.clone();
        if !trace.series.is_null() {
            record["series"] = trace.series.clone();
        }
        if let Err(e) = record::write(&self.records, id, &record) {
            return Outcome::Fail(format!("record: {e}"));
        }
        outcome
    }

    fn attempt(&self, id: &str, case: &Case, measure: Measure, trace: &mut Trace) -> Vec<String> {
        let Some(logs) = speed::Logs::of_schema(record::SCHEMA) else {
            return vec![format!(
                "the harness writes record schema {}, which names no summary arithmetic",
                record::SCHEMA
            )];
        };
        let dir = self.root.join("benchmarks").join(id);
        let (inputs, own) = match inputs(&self.root, &dir, self.table.as_deref()) {
            Ok((inputs, _)) if inputs.is_empty() => {
                return vec!["the case has no input yet".into()];
            }
            Ok(found) => found,
            Err(e) => return vec![trace.failed("inputs", engine::Failure::Harness(e))],
        };
        trace.table = own.as_ref().map(datasets::Table::named);
        let inputs = match (&self.filter, self.tier) {
            (None, _) => inputs,
            (Some(_), tier) if tier != Tier::Node => {
                return vec![
                    trace.failed("filter", engine::Failure::Harness(filter_refused(tier))),
                ];
            }
            (Some(filter), _) => {
                let names: Vec<&str> = inputs.iter().map(|(n, _)| n.as_str()).collect();
                let blind = match own {
                    Some(_) => acwf::Split::read(&self.root)
                        .and_then(|s| s.blind(filter.iter().map(String::as_str))),
                    None => Ok(()),
                };
                let chosen =
                    selected(&names, filter).map_err(|e| format!("ORBITAR_CASE_FILTER {e}"));
                match blind.and(chosen) {
                    Ok(chosen) => (inputs.into_iter())
                        .filter(|(n, _)| chosen.contains(n))
                        .collect(),
                    Err(e) => return vec![trace.failed("filter", engine::Failure::Harness(e))],
                }
            }
        };
        if let Some(why) =
            (self.rival_records.as_ref()).and_then(|_| reuse::allowed(self.tier, self.pilot).err())
        {
            return vec![trace.failed("rival reuse", engine::Failure::Harness(why))];
        }
        let HeldOut {
            inputs,
            held,
            tuned,
        } = match self.held_out(id, case, inputs, trace) {
            Ok(held_out) => held_out,
            Err(e) => return vec![trace.failed("held-out", engine::Failure::Harness(e))],
        };
        trace.tuned = tuned;
        let paths = RivalPaths { id, held: &held };
        let timeout = Duration::from_secs(case.timeout_s());
        let policy = self.tier.policy();
        let mut tables = Vec::new();
        let mut files = Vec::new();
        let mut atoms = Vec::new();
        for (name, text) in &inputs {
            trace.inputs.push(name.clone());
            let table = match toml::from_str::<toml::Table>(text) {
                Ok(table) => table,
                Err(e) => return vec![format!("{name}: {e}")],
            };
            match Input(&table).species().and_then(|s| {
                let found = datasets::files(&self.root, own.as_ref(), &Input(&table))?;
                Ok((s.len(), found))
            }) {
                Ok((n, found)) => {
                    atoms.push(n);
                    files.push(found);
                }
                Err(e) => return vec![trace.failed(name, engine::Failure::Harness(e))],
            }
            tables.push(table);
        }
        let mut warm = Vec::new();
        for (name, &kind) in case.relax() {
            let Some(i) = inputs.iter().position(|(n, _)| n == name) else {
                let why = format!("case.toml [relax] names {name}, which is no input");
                return vec![trace.failed("relax", engine::Failure::Harness(why))];
            };
            let clock = Instant::now();
            let relaxed = relax::run(&self.bin, &tables[i], &files[i], kind, timeout);
            trace.spend(clock);
            match relaxed {
                Ok(r) => {
                    trace.relaxations.push(json!({
                        "input": name, "kind": format!("{kind:?}").to_lowercase(), "steps": r.steps,
                        "geometries": r.geometries, "seconds": r.seconds,
                    }));
                    tables[i] = r.endpoint;
                    warm.push((warm_name(name), r.warm));
                }
                Err(failure) => return vec![trace.failed(name, failure)],
            }
        }
        let sweep: Vec<Option<NonZeroUsize>> = match &policy.speed {
            Some(speed) => speed.threads.iter().copied().map(Some).collect(),
            None => vec![None],
        };
        let rivals = match (&policy.speed, case.rivals()) {
            (Some(_), [_, ..]) => {
                let loaded = (self.rivals.as_deref())
                    .ok_or_else(|| "the case times rivals, but ORBITAR_RIVALS is unset".to_owned())
                    .and_then(|prefix| rival::Rivals::load(&self.root, prefix));
                match loaded {
                    Ok(mut rivals) => {
                        rivals.evidence_dir = self.records.join("rival-evidence");
                        if let Some(runs) = crate::bench::case_runs(id) {
                            rivals.runs = runs;
                        }
                        Some(rivals)
                    }
                    Err(e) => return vec![trace.failed("rivals", engine::Failure::Harness(e))],
                }
            }
            _ => None,
        };
        let stops = match (rivals.as_ref().map(|r| r.tuned.timed_stops(case.rivals()))).transpose()
        {
            Ok(stops) => stops.flatten(),
            Err(e) => return vec![trace.failed("rivals", engine::Failure::Harness(e))],
        };
        let mut blocks: Vec<Block> = Vec::new();
        for &threads in &sweep {
            for (i, (name, _)) in inputs.iter().enumerate() {
                let data = (&files[i][..], atoms[i]);
                let mut ours =
                    match Block::claimed(name, i, threads, &tables[i], rivals.as_ref(), data) {
                        Ok(block) => block,
                        Err(e) => return vec![trace.failed(name, engine::Failure::Harness(e))],
                    };
                if let Some(stops) = &stops {
                    ours.stop = Timed::Frozen(stops.orbitar);
                }
                for (&code, rivals) in case.rivals().iter().zip(std::iter::repeat(&rivals)) {
                    let Some(rivals) = rivals else { break };
                    if let Some(reason) = rivals.settings.skips(code, &paths.keyed(name)) {
                        if threads == sweep[0] {
                            let code = code.adapter().name();
                            trace
                                .skipped
                                .push(json!({ "code": code, "input": name, "reason": reason }));
                        }
                        continue;
                    }
                    if threads.is_some_and(|p| !rivals.settings.times(p.get())) {
                        continue;
                    }
                    match ours.rival(code, rivals) {
                        Ok(mut block) => {
                            if let Some(stops) = &stops {
                                block.stop = Timed::Frozen(stops.of(code));
                            }
                            blocks.push(block)
                        }
                        Err(e) => return vec![trace.failed(name, engine::Failure::Harness(e))],
                    }
                }
                blocks.push(ours);
            }
        }
        if policy.speed.is_some()
            && let Some(missing) = preflight(&dir, &inputs, &tables, &held, measure)
        {
            return vec![trace.failed("reference", engine::Failure::Harness(missing))];
        }
        let clock = Instant::now();
        let mut reserved = Metrics::new();
        let mut failures = Vec::new();
        let mut refused: BTreeSet<String> = BTreeSet::new();
        let guard = (case.claims().contains(&Claim::Memory)).then_some(self.guard_bytes);
        let ran = match &policy.speed {
            Some(speed) => {
                let pressures: RefCell<BTreeMap<(speed::Code, usize), Result<f64, String>>> =
                    RefCell::default();
                let pairs = RefCell::new(BTreeMap::new());
                let refused_pairs = RefCell::new(BTreeMap::<_, Vec<Value>>::new());
                let check_pressures: RefCell<BTreeMap<(speed::Code, usize), f64>> =
                    RefCell::default();
                let stressed = |b: &Block| match (&b.rival, &rivals) {
                    (_, None) => false,
                    (_, Some(_)) if b.exit_checked() => true,
                    (None, Some(_)) => true,
                    (Some(job), Some(rivals)) => {
                        job.code == rival::Rival::Abinit && borrows(&paths, b, rivals)
                    }
                };
                let measure_run = |b: &Block, stop: f64, pass: speed::Pass| {
                    let stress = pass == speed::Pass::Reference && stressed(b);
                    let printed = b.exit_checked() && pass != speed::Pass::Reference;
                    let at = (b.code(), b.index);
                    let ran = match (&b.rival, &rivals) {
                        (Some(job), Some(rivals)) => {
                            let mode = match printed && pass == speed::Pass::Timed {
                                true => rival::Mode::TimedStress,
                                false => rival::Mode::Energy,
                            };
                            let ran = rivals.run(
                                job,
                                b.datasets,
                                stop,
                                mode,
                                rival::Clocks::Loss,
                                timeout,
                            )?;
                            if stress {
                                let checked = rivals.measure_reference(
                                    job,
                                    b.datasets,
                                    b.stress_start(job.code, stop),
                                    rivals.pressure_observable(),
                                    (rival::Clocks::Loss, timeout),
                                );
                                pressures.borrow_mut().insert(
                                    at,
                                    checked.as_ref().map(|pair| pair.tight.pressure()).map_err(
                                        |reason| {
                                            reference::refusal_finding(
                                                reason,
                                                &json!(rivals.refusals.borrow().as_slice()),
                                            )
                                        },
                                    ),
                                );
                                if let Ok(pair) = checked {
                                    pairs.borrow_mut().insert(at, pair);
                                }
                            }
                            ran.run
                        }
                        _ => {
                            let input = if stress || printed {
                                b.stressed(stop)?
                            } else {
                                b.stopped(stop)?
                            };
                            let ran = engine::once(&self.bin, &input, b.datasets, timeout)?;
                            if printed && pass == speed::Pass::Check {
                                let checked =
                                    pressure_gpa(&ran.stdout).map_err(engine::Failure::Engine)?;
                                check_pressures.borrow_mut().insert(at, checked);
                            }
                            if stress {
                                pressures.borrow_mut().insert(
                                    at,
                                    pressure_gpa(&ran.stdout)
                                        .map_err(|e| format!("orbitaR's reference run: {e}")),
                                );
                            }
                            ran
                        }
                    };
                    Ok(ran)
                };
                let run = |b: &Block, stop: f64, pass: speed::Pass| {
                    let result = measure_run(b, stop, pass);
                    if let Some(rivals) = &rivals {
                        let events = rivals.take_refusals();
                        if !events.is_empty() {
                            let diagnostic = serde_json::json!(events);
                            refused_pairs
                                .borrow_mut()
                                .entry((b.code(), b.index, b.threads))
                                .or_default()
                                .extend(events);
                            return result.map_err(|e: engine::Failure| {
                                e.map(|s| reference::refusal_finding(&s, &diagnostic))
                            });
                        }
                    }
                    result
                };
                let (repeats, speed) = match self.pilot {
                    true => (1, &speed::never_grown(speed)),
                    false => (case.repeats() as usize, speed),
                };
                let gate = (self.load.as_deref())
                    .map(|proc| load::Gate::new(proc, &self.root, !self.pilot));
                let node = (rivals.as_ref())
                    .map(|_| crate::node::block(&self.root, self.rivals.as_deref()))
                    .unwrap_or_default();
                let identity = crate::node::identity(&self.root);
                let declared_host = (crate::node::declared(&self.root).ok())
                    .and_then(|t| serde_json::to_value(t.get("host")).ok())
                    .unwrap_or_default();
                let containment = (self.containment.as_ref()).map(engine::Containment::describe);
                let protocol = reuse::Protocol::of(&self.root, json!(containment), guard);
                let plan = reuse::Plan {
                    pilot: self.pilot,
                    repeats,
                    timeout_s: case.timeout_s(),
                    node: &node,
                    identity: &identity,
                    declared_host: &declared_host,
                    protocol: &protocol,
                };
                let digest = |name: &str| {
                    (inputs.iter())
                        .find(|(n, _)| n == name)
                        .map(|(_, text)| reuse::sha256(text.as_bytes()))
                };
                let held_out = |b: &Block, rivals: &rival::Rivals| {
                    let base = paths.held.get(b.input).cloned().flatten();
                    let paired = (paths.held.contains_key(b.input))
                        .then(|| b.input.strip_prefix(rival::HELD_OUT).unwrap_or(b.input));
                    let code = b.rival.as_ref().map(|j| j.code);
                    let calibration = (code.zip(rival::Cell::parse(&b.table).ok())).map(
                        |(code, cell)| match paths.calibration(rivals, code, b.input, &cell) {
                            Ok(row) => json!(row),
                            Err(e) => json!({ "unmeasured": e }),
                        },
                    );
                    json!({
                        "input": b.input, "input_sha256": digest(b.input), "variant": paths.variant(b.input),
                        "paired": paired, "paired_sha256": paired.and_then(digest), "base": base,
                        "base_sha256": base.as_deref().and_then(digest), "calibration": calibration,
                    })
                };
                let keys: Vec<Option<Result<reuse::Key, String>>> = (blocks.iter())
                    .map(|b| {
                        let rivals = rivals.as_ref().filter(|_| b.rival.is_some())?;
                        let identity = held_out(b, rivals);
                        Some(reuse::key(rivals, b, identity, stressed(b), &plan))
                    })
                    .collect();
                let commit = git(&self.root, &["rev-parse", "HEAD"]);
                let claimant = reuse::Claimant {
                    root: &self.root,
                    id,
                    case,
                    pilot: self.pilot,
                    repeats,
                    speed,
                    started_unix_ms: u64::try_from(unix_ms()).unwrap_or(u64::MAX),
                    commit: &commit,
                };
                let mut lookup = (self.rival_records.as_deref())
                    .filter(|_| rivals.is_some())
                    .map(|dir| {
                        let wants: Vec<Option<reuse::Want>> = (blocks.iter().zip(&keys))
                            .map(|(b, key)| {
                                Some(reuse::Want {
                                    code: b.code(),
                                    input: b.input.to_owned(),
                                    threads: b.threads.unwrap_or(NonZeroUsize::MIN),
                                    key: key.clone()?,
                                    needs_v2: (b.rival.as_ref())
                                        .is_some_and(|j| j.code == rival::Rival::Abinit),
                                    needs_pressure: stressed(b),
                                })
                            })
                            .collect();
                        reuse::Lookup::find(&claimant, dir, &node, &protocol, &wants)
                    });
                let guarded = match lookup.as_mut() {
                    Some(l) => l.guard(&blocks, &run, gate.as_ref(), speed),
                    None => Ok(()),
                };
                trace.rival_reuse = lookup.as_ref().map_or(Value::Null, reuse::Lookup::record);
                let found =
                    lookup.map_or_else(|| blocks.iter().map(|_| None).collect(), |l| l.found);
                let split = reuse::split(std::mem::take(&mut blocks), found);
                let budget_gpa = (rivals.as_ref()).map_or(0.0, |r| {
                    reference::pressure_budget(r.settings.target.pressure_gpa)
                });
                let exit = |b: &Block, run: &engine::Run| -> Result<speed::ExitReading, String> {
                    let at = (b.code(), b.index);
                    let energy_ha = (run.steps.last()).ok_or("no SCF step line")?.free_energy_ha;
                    let (energy_resolution_ha, pressure_gpa, pressure_resolution_gpa, reference) =
                        match &b.rival {
                            Some(job) => {
                                let resolution = reference::printed_energy(job.code, &run.stdout)
                                    .ok_or("no printed total energy")?
                                    .1;
                                let (p, p_resolution) =
                                    reference::printed_pressure(job.code, &run.stdout)
                                        .ok_or("no printed stress tensor")?;
                                let pairs = pairs.borrow();
                                let pair =
                                    pairs.get(&at).ok_or("no certified pressure reference")?;
                                (resolution, p, p_resolution, pair.pressure_reference())
                            }
                            None => {
                                let p_ref = (pressures.borrow().get(&at).cloned())
                                    .ok_or("no pressure reference")??;
                                let p_check = (check_pressures.borrow().get(&at).copied())
                                    .ok_or("no pressure at the check stop")?;
                                let reference = reference::PressureReference {
                                    pressure_gpa: p_ref,
                                    resolution_gpa: 0.0,
                                    scatter_gpa: (p_check - p_ref).abs(),
                                };
                                (0.0, pressure_gpa(&run.stdout)?, 0.0, reference)
                            }
                        };
                    Ok(speed::ExitReading {
                        energy_ha,
                        energy_resolution_ha,
                        pressure_gpa,
                        pressure_resolution_gpa,
                        reference,
                        budget_gpa,
                    })
                };
                let checks = speed::Checks {
                    guard,
                    exit: stops.is_some().then_some(&exit as speed::ExitCheck),
                    misses: match self.pilot {
                        true => speed::Misses::Collected,
                        false => speed::Misses::Fatal,
                    },
                };
                let ran = guarded.and_then(|()| {
                    speed::time(
                        &run,
                        &split.fresh,
                        speed,
                        repeats,
                        self.seed,
                        gate.as_ref(),
                        checks,
                    )
                });
                let ran = ran.map(|(timed, fatal)| {
                    let (all, mut timed) = split.merged(timed);
                    for (b, t) in all.iter().zip(&mut timed) {
                        if let Some(events) =
                            refused_pairs
                                .borrow_mut()
                                .remove(&(b.code(), b.index, b.threads))
                        {
                            t.record.refused_pairs = events;
                        }
                        if b.rival.is_some() && t.record.reused.is_none() {
                            let at = (b.code(), b.index);
                            t.record.pressure_reference = pairs.borrow().get(&at).cloned();
                            t.record.p_ref_gpa =
                                pressures.borrow().get(&at).and_then(|p| p.clone().ok());
                        }
                    }
                    blocks = all;
                    (timed, fatal)
                });
                trace.load = gate.as_ref().map(load::Gate::log).unwrap_or_default();
                let ran = ran.and_then(|(timed, fatal)| match fatal {
                    None => Ok(timed),
                    Some(failure) => {
                        trace.speed.extend(
                            timed
                                .iter()
                                .filter(|t| {
                                    matches!(failure, engine::Failure::Engine(_))
                                        || !t.record.refused_pairs.is_empty()
                                        || !t.record.exit_checks.is_empty()
                                })
                                .map(|t| json!(t.record)),
                        );
                        Err(failure)
                    }
                });
                ran.map(|mut timed| {
                    for (b, t) in blocks.iter().zip(&timed) {
                        if let (Some(_), Some(p)) = (&t.record.reused, t.record.p_ref_gpa) {
                            pressures.borrow_mut().insert((b.code(), b.index), Ok(p));
                        }
                    }
                    for t in &timed {
                        failures.extend(t.record.refused.clone());
                        if t.record.code == speed::Code::Orbitar && t.record.refused.is_some() {
                            refused.insert(t.record.input.clone());
                        }
                    }
                    if let Some(rivals) = &rivals {
                        let spin = spin_stress_case(&self.root);
                        let scale = rivals.settings.target.volume_scale;
                        let mut compressed = BTreeMap::new();
                        for (b, t) in blocks.iter().zip(timed.iter_mut()) {
                            let key = (b.code(), b.index);
                            let wanted = (b.rival.as_ref()).is_none_or(|j| j.code == rival::Rival::Abinit);
                            if let Some(why) = &t.record.refused {
                                compressed.insert(key, Err(why.clone()));
                            } else if let (true, false, Some(_), Some(e)) =
                                (wanted, compressed.contains_key(&key), &t.record.reused, t.record.e_v2_ha)
                            {
                                compressed.insert(key, Ok(e));
                            } else if wanted && !compressed.contains_key(&key) {
                                engine::forget_peaks();
                                compressed.insert(key, self.at_v2(b, scale, rivals, timeout));
                                if let Some(why) = past_guard(&b.at(), "V₂", guard) {
                                    t.record.refused = Some(why.clone());
                                    failures.push(why);
                                    if b.rival.is_none() {
                                        refused.insert(b.input.to_owned());
                                    }
                                }
                            }
                        }
                        for (i, (b, t)) in blocks.iter().zip(timed.iter_mut()).enumerate() {
                            if b.rival.is_some() && t.record.reused.is_none() {
                                let at = (b.code(), b.index);
                                t.record.e_v2_ha = compressed.get(&at).and_then(|e| e.clone().ok());
                                t.record.reuse_key = keys[i].clone().and_then(Result::ok);
                            }
                        }
                        failures.extend(accuracies(
                            &paths,
                            &blocks,
                            &mut timed,
                            rivals,
                            &pressures.borrow(),
                            &compressed,
                            spin,
                        ));
                        let records: Vec<&speed::BlockRecord> = timed.iter().map(|t| &t.record).collect();
                        let compared = speed::versus(&records, case.milestone(), logs);
                        compared.lines.iter().for_each(|line| println!("{line}"));
                        trace.versus = compared.entries;
                        failures.extend(compared.failures);
                    }
                    if case.claims().contains(&Claim::Memory) {
                        let records: Vec<&speed::BlockRecord> = timed.iter().map(|t| &t.record).collect();
                        reserved = speed::memory(&records, logs);
                        let mut codes = vec![speed::Code::Orbitar];
                        if rivals.is_some() {
                            codes.extend(case.rivals().iter().map(|&r| speed::Code::Rival(r)));
                        }
                        let skipped = |code: speed::Code, input: &str| match (code, &rivals) {
                            (speed::Code::Rival(r), Some(rivals)) => {
                                rivals.settings.skips(r, &rival::input_path(id, input))
                            }
                            _ => None,
                        };
                        let expected: Vec<speed::Expected> = (inputs.iter().enumerate())
                            .filter(|(_, (name, _))| !held.contains_key(name))
                            .flat_map(|(i, (name, _))| {
                                codes.iter().map(move |&code| (i, name.as_str(), code))
                            })
                            .map(|(i, input, code)| speed::Expected {
                                code,
                                input,
                                atoms: atoms[i],
                                skipped: skipped(code, input),
                            })
                            .collect();
                        let series = speed::series(&records, &expected, logs);
                        trace.series = series.entries;
                        reserved.extend(series.exponents);
                        if !self.pilot && !series.holes.is_empty() {
                            failures.push(format!(
                                "series: a full-series claim needs every code at every declared size; {}",
                                series.holes.join("; ")
                            ));
                        }
                    }
                    (blocks.iter().zip(timed))
                        .filter_map(|(b, t)| {
                            if t.record.noisy && case.timed() {
                                let (n, lost) = (t.runs.len(), t.record.losses.len());
                                failures.push(format!(
                                    "{}: T(δ) has CV {} over {n} runs and {lost} losses: under two judged times or no finite CV, so the judge refuses it",
                                    b.at(),
                                    (t.record.timing.as_ref()).and_then(|t| t.cv_t_delta).unwrap_or(f64::NAN),
                                ));
                            }
                            let loaded = t.record.load.iter().filter(|r| !r.quiet()).count();
                            let contended = (t.record.during.iter())
                                .filter(|d| !d.quiet())
                                .count();
                            if loaded + contended > 0 {
                                failures.push(format!(
                                    "{}: of its {} runs, the warm-up first, {loaded} began on a node that was not quiet and {contended} shared it with other tasks",
                                    b.at(),
                                    t.record.load.len()
                                ));
                            }
                            trace.speed.push(json!(t.record));
                            b.rival.is_none().then_some((t.stdout, t.runs))
                        })
                        .collect::<Vec<_>>()
                })
                .map_err(|failure| ("timing", failure))
            }
            None => (blocks.iter())
                .map(|b| {
                    let runs =
                        engine::repeat(&self.bin, &b.text, b.datasets, case.repeats(), timeout);
                    runs.map(|runs| (runs[0].stdout.clone(), runs))
                        .map_err(|failure| (b.input, failure))
                })
                .collect(),
        };
        trace.spend(clock);
        blocks.retain(|b| b.rival.is_none());
        let ran = match ran {
            Ok(ran) => ran,
            Err((name, failure)) => return vec![trace.failed(name, failure)],
        };
        for (_, runs) in &ran {
            trace.runs_s.extend(runs.iter().map(|r| r.seconds));
            trace
                .peak_rss_bytes
                .extend(runs.iter().map(|r| r.peak_rss_bytes));
            trace
                .peak_pss_bytes
                .extend(runs.iter().map(|r| r.peak_pss_bytes));
        }
        let mut own = Vec::new();
        if rivals.is_some() {
            let due: Vec<usize> = (0..inputs.len())
                .filter(|&i| !held.contains_key(&inputs[i].0) && !refused.contains(&inputs[i].0))
                .collect();
            for (i, name) in due.into_iter().map(|i| (i, &inputs[i].0)) {
                let b = match Block::new(name, i, sweep[0], tables[i].clone(), &files[i], atoms[i])
                {
                    Ok(b) => b,
                    Err(e) => return vec![trace.failed(name, engine::Failure::Harness(e))],
                };
                let clock = Instant::now();
                engine::forget_peaks();
                let run = engine::once(&self.bin, &b.text, b.datasets, timeout);
                trace.spend(clock);
                if let Some(why) = past_guard(&b.at(), "correctness", guard) {
                    mark_refused(&mut trace.speed, name, &why);
                    failures.push(why);
                    refused.insert(name.clone());
                    continue;
                }
                match run {
                    Ok(run) => own.push((b, run.stdout)),
                    Err(failure) => return vec![trace.failed(name, failure)],
                }
            }
        }
        let judged: Vec<(&Block, &String)> = match own.is_empty() {
            true => blocks
                .iter()
                .zip(ran.iter().map(|(stdout, _)| stdout))
                .filter(|(b, _)| !held.contains_key(b.input) && !refused.contains(b.input))
                .collect(),
            false => own.iter().map(|(b, stdout)| (b, stdout)).collect(),
        };
        let measured_inputs: Vec<String> = (trace.inputs.iter())
            .filter(|n| !held.contains_key(*n) && !refused.contains(*n))
            .cloned()
            .collect();
        let mut worst = engine::Change::default();
        let mut evidences: Vec<(Option<NonZeroUsize>, Evidence)> = Vec::new();
        for (b, stdout) in judged {
            let (turned, rotation) = match engine::rotated(&b.text, self.seed) {
                Ok(turned) => turned,
                Err(e) => return vec![trace.failed(b.input, engine::Failure::Harness(e))],
            };
            let clock = Instant::now();
            engine::forget_peaks();
            let rotated = engine::once(&self.bin, &turned, b.datasets, timeout);
            trace.spend(clock);
            if let Some(why) = past_guard(&b.at(), "rotation", guard) {
                mark_refused(&mut trace.speed, b.input, &why);
                failures.push(why);
            }
            let out = match rotated {
                Ok(run) => {
                    trace.rotation_s.push(run.seconds);
                    run.stdout
                }
                Err(failure) => return vec![trace.failed(b.input, failure)],
            };
            match engine::deviation(&b.text, stdout, &out, rotation) {
                Ok(change) => worst.add(change),
                Err(failure) => return vec![trace.failed(b.input, failure)],
            }
            let output = match serde_json::from_str(stdout) {
                Ok(output) => output,
                Err(e) => return vec![format!("{}: engine stdout is not JSON: {e}", b.input)],
            };
            let at = match evidences.iter().position(|(p, _)| *p == b.threads) {
                Some(at) => at,
                None => {
                    evidences.push((b.threads, Evidence::new(&dir, Vec::new(), Vec::new())));
                    evidences.len() - 1
                }
            };
            evidences[at]
                .1
                .inputs
                .push((b.input.to_owned(), b.table.clone()));
            evidences[at].1.outputs.push((b.input.to_owned(), output));
        }
        for (_, evidence) in &mut evidences {
            evidence.outputs.extend(warm.iter().cloned());
        }
        failures.extend(engine::excess(&worst));
        trace.rotation = Some(worst);
        let (own, measured): (BTreeMap<String, f64>, BTreeMap<String, f64>) =
            (case.tolerance().iter())
                .map(|(k, v)| (k.clone(), *v))
                .partition(|(key, _)| crate::case::is_reserved(key));
        failures.extend(record::judge(&own, &reserved));
        for (threads, evidence) in &evidences {
            let (judged, metrics) = self.judge(&measured, measure, evidence, &measured_inputs);
            trace.metrics = metrics;
            let prefix = threads
                .map(|p| format!("threads {p}: "))
                .unwrap_or_default();
            failures.extend(judged.into_iter().map(|f| format!("{prefix}{f}")));
        }
        trace.metrics.extend(reserved);
        failures
    }

    fn held_out(
        &self,
        id: &str,
        case: &Case,
        mut inputs: Vec<(String, String)>,
        trace: &mut Trace,
    ) -> Result<HeldOut, String> {
        let mut held = BTreeMap::new();
        if self.tier != Tier::Claim || case.rivals().is_empty() {
            return Ok(HeldOut {
                inputs,
                held,
                tuned: Vec::new(),
            });
        }
        let settings = rival::settings(&self.root)?;
        let cells: BTreeSet<&String> = (settings.calibration_cells.iter())
            .chain(&settings.layout_cells)
            .collect();
        let tuned = (inputs.iter())
            .map(|(name, _)| name)
            .filter(|name| cells.contains(&rival::input_path(id, name)))
            .cloned()
            .collect();
        let Some(base) = self.held_out.as_deref() else {
            return Ok(HeldOut {
                inputs,
                held,
                tuned,
            });
        };
        let sha = |text: &str| crate::lock::hex(&Sha256::digest(text));
        let mut known: BTreeMap<String, String> = BTreeMap::new();
        let committed = (crate::walk::files(&self.root, "benchmarks").into_iter())
            .chain(crate::walk::files(&self.root, crate::layout::TUNING))
            .filter(|file| file.ends_with(".toml"));
        let mut parsed: Vec<(toml::Table, String)> = Vec::new();
        for file in cells.into_iter().cloned().chain(committed) {
            let text =
                fs::read_to_string(self.root.join(&file)).map_err(|e| format!("{file}: {e}"))?;
            parsed.extend(toml::from_str(&text).ok().map(|t| (t, file.clone())));
            known.entry(sha(&text)).or_insert(file);
        }
        for (name, text) in &inputs {
            parsed.extend(
                toml::from_str(text)
                    .ok()
                    .map(|t| (t, format!("input {name}"))),
            );
            known.insert(sha(text), format!("input {name}"));
        }
        let dir = base.join(id);
        let named = |path: &Path, e: std::io::Error| format!("{}: {e}", path.display());
        let (inside, root) = (
            fs::canonicalize(&dir).map_err(|e| named(&dir, e))?,
            fs::canonicalize(&self.root),
        );
        if root.is_ok_and(|root| inside.starts_with(root)) {
            return Err(format!(
                "{}: held-out variants stay outside the repository",
                dir.display()
            ));
        }
        let mut files: Vec<PathBuf> = (fs::read_dir(&dir).map_err(|e| named(&dir, e))?)
            .map(|entry| entry.map(|e| e.path()))
            .collect::<Result<_, _>>()
            .map_err(|e| named(&dir, e))?;
        files.retain(|p| p.extension().is_some_and(|x| x == "toml"));
        files.sort();
        if files.is_empty() {
            return Err(format!(
                "{}: no held-out <stem>.toml for {id}",
                dir.display()
            ));
        }
        for path in files {
            let stem = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let text = fs::read_to_string(&path).map_err(|e| named(&path, e))?;
            let name = format!("{}{stem}", rival::HELD_OUT);
            if inputs.iter().any(|(n, _)| *n == name) {
                return Err(format!(
                    "{}: the case already holds an input {name}",
                    path.display()
                ));
            }
            let hash = sha(&text);
            if let Some(same) = known.get(&hash) {
                return Err(format!(
                    "{}: the same bytes as {same}; a held-out variant is new (CONTRIBUTING.md, rival cases)",
                    path.display()
                ));
            }
            let table = toml::from_str::<toml::Table>(&text).ok();
            if let Some((_, same)) = parsed.iter().find(|(t, _)| Some(t) == table.as_ref()) {
                return Err(format!(
                    "{}: the same input as {same} once parsed; a held-out variant is new (CONTRIBUTING.md, rival \
                     cases)",
                    path.display()
                ));
            }
            let base = (inputs.iter())
                .find(|(n, _)| *n == stem && !held.contains_key(n))
                .ok_or_else(|| {
                    format!(
                        "{}: a held-out variant takes the stem of the {id} input that it varies, and {id} has no input {stem}",
                        path.display()
                    )
                })?;
            same_identity(&base.1, &text).map_err(|e| {
                format!(
                    "{}: not a variant of {id}'s input {stem}: {e}",
                    path.display()
                )
            })?;
            let within = generated_from(&base.1, &text);
            let geometry = match &within {
                Ok((strain, shift)) => {
                    json!({ "cell_strain": strain, "largest_shift_bohr": shift })
                }
                Err(why) => json!({ "beyond_the_generators": why }),
            };
            let base = within.is_ok().then_some(stem);
            trace
                .held_out
                .push(json!({ "input": name, "base": base, "geometry": geometry, "sha256": hash }));
            held.insert(name.clone(), base);
            inputs.push((name, text));
        }
        Ok(HeldOut {
            inputs,
            held,
            tuned,
        })
    }

    fn judge(
        &self,
        tolerance: &BTreeMap<String, f64>,
        measure: Measure,
        evidence: &Evidence,
        names: &[String],
    ) -> (Vec<String>, Metrics) {
        let mut failures = Vec::new();
        let mut measured = Metrics::new();
        let mut bounds = tolerance.clone();
        match measure(evidence) {
            Ok(metrics) => {
                if self.filter.is_some() {
                    bounds = record::measured(tolerance, &metrics);
                }
                for name in metrics
                    .keys()
                    .filter(|name| crate::case::reserved_metric(name))
                {
                    failures.push(format!(
                        "measure: metric `{name}` is reserved; only the harness times the engine and reads its peak RSS"
                    ));
                }
                failures.extend(record::judge(&bounds, &metrics));
                measured = metrics;
            }
            Err(e) => failures.push(format!("measure: {e}")),
        }
        let judged = |metrics: Metrics| record::judge(&bounds, &metrics);
        let reads = evidence.reads.take();
        for name in names {
            if !reads.iter().any(|(input, _)| input == name) {
                failures.push(format!(
                    "measure never read the output of `{name}`; each input must matter"
                ));
            }
        }
        for (input, field) in &reads {
            let random = seeds(self.seed)
                .flat_map(|seed| [false, true].map(|mirror| Move::Random { seed, mirror }));
            let moves: Vec<Move> = [Move::Up, Move::Down].into_iter().chain(random).collect();
            let missed = moves
                .iter()
                .filter(
                    |&&how| match measure(&evidence.perturbed(input, field, how)) {
                        Ok(metrics) => judged(metrics).is_empty(),
                        Err(_) => false,
                    },
                )
                .count();
            if missed > 0 {
                failures.push(format!(
                    "measure passed {missed} of {} perturbed copies of `{input}.{field}`; its tolerance must reject a 1e-3 change",
                    moves.len()
                ));
            }
        }
        (failures, measured)
    }
}

fn past_guard(at: &str, run: &str, guard: Option<f64>) -> Option<String> {
    let limit = guard?;
    let bytes = speed::peak_bytes(engine::last_peaks()?) as f64;
    speed::past_the_guard(bytes, limit).then(|| {
        format!(
            "{at}: refused after its {run} run: its measured peak {:.2} GB passes the {} GB guard",
            bytes / 1e9,
            limit / 1e9
        )
    })
}

fn mark_refused(speed: &mut [Value], input: &str, why: &str) {
    for block in (speed.iter_mut())
        .filter(|b| b["code"] == "orbitar" && b["input"] == input && b["refused"].is_null())
    {
        block["refused"] = json!(why);
    }
}

fn readouts(metrics: &Metrics, tolerance: &BTreeMap<String, f64>) -> Vec<String> {
    let bounded: BTreeSet<&str> = (tolerance.keys())
        .filter_map(|key| crate::case::bounded(key).map(|(metric, _)| metric))
        .collect();
    (metrics.keys())
        .filter(|m| !bounded.contains(m.as_str()))
        .cloned()
        .collect()
}

const VARIANT_IDENTITY: [(&str, Option<&str>); 4] = [
    ("structure", Some("species")),
    ("kpoints", None),
    ("spin", None),
    ("occupations", None),
];

const RATTLE_MAX_ANGSTROM: f64 = 0.05;
const VARIANT_SHIFT_MAX_BOHR: f64 = 2.0 * RATTLE_MAX_ANGSTROM / acwf::BOHR_ANGSTROM;
const CELL_STRAIN_MAX: f64 = 1e-9;

fn generated_from(base: &str, variant: &str) -> Result<(f64, f64), String> {
    let cell = |text: &str| {
        let table: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
        rival::Cell::parse(&table)
    };
    let (strain, shift) = cell(variant)?.variation_from(&cell(base)?)?;
    if strain > CELL_STRAIN_MAX {
        return Err(format!(
            "its cell is strained by {strain} of the base's, past {CELL_STRAIN_MAX}"
        ));
    }
    if shift > VARIANT_SHIFT_MAX_BOHR {
        return Err(format!(
            "an atom moved {shift} Bohr along an axis from its base site, past {VARIANT_SHIFT_MAX_BOHR}"
        ));
    }
    Ok((strain, shift))
}

fn same_identity(base: &str, variant: &str) -> Result<(), String> {
    let parse = |text: &str| toml::from_str::<toml::Table>(text).map_err(|e| e.to_string());
    let (base, variant) = (parse(base)?, parse(variant)?);
    let shape = |t: &toml::Table| -> BTreeMap<String, BTreeSet<String>> {
        (t.iter())
            .map(|(k, v)| {
                let keys = v.as_table().map(|t| t.keys().cloned().collect());
                (k.clone(), keys.unwrap_or_default())
            })
            .collect()
    };
    if shape(&base) != shape(&variant) {
        return Err(format!(
            "its tables and keys {:?} differ from {:?}",
            shape(&variant),
            shape(&base)
        ));
    }
    for (table, key) in VARIANT_IDENTITY {
        let at = |t: &toml::Table| {
            let v = t.get(table);
            key.map_or(v, |key| v.and_then(|v| v.get(key))).cloned()
        };
        if at(&base) != at(&variant) {
            let key = key.map_or_else(String::new, |k| format!(".{k}"));
            return Err(format!("its {table}{key} differs"));
        }
    }
    Ok(())
}

fn preflight(
    dir: &Path,
    inputs: &[(String, String)],
    tables: &[toml::Table],
    held: &BTreeMap<String, Option<String>>,
    measure: Measure,
) -> Option<String> {
    let mut missing = BTreeSet::new();
    for ((name, _), table) in
        (inputs.iter().zip(tables)).filter(|((name, _), _)| !held.contains_key(name))
    {
        let evidence = Evidence::new(
            dir,
            vec![(name.clone(), table.clone())],
            vec![(name.clone(), Value::Null)],
        );
        let _ = measure(&evidence);
        missing.append(&mut evidence.missing.take());
    }
    (!missing.is_empty()).then(|| {
        let files: Vec<String> = missing.into_iter().collect();
        format!(
            "{} missing; the claim stops before it times anything",
            files.join(", ")
        )
    })
}

fn seeds(base: u64) -> impl Iterator<Item = u64> {
    (1..=RANDOM_SEEDS).map(move |k| base ^ k.wrapping_mul(0x9e37_79b9_7f4a_7c15))
}

fn unix_ms() -> u128 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis())
}

#[derive(Default)]
struct Trace {
    inputs: Vec<String>,
    runs_s: Vec<f64>,
    peak_rss_bytes: Vec<u64>,
    peak_pss_bytes: Vec<u64>,
    rotation_s: Vec<f64>,
    rotation: Option<engine::Change>,
    series: Value,
    speed: Vec<Value>,
    skipped: Vec<Value>,
    versus: Vec<Value>,
    held_out: Vec<Value>,
    load: Vec<Value>,
    tuned: Vec<String>,
    relaxations: Vec<Value>,
    table: Option<Value>,
    rival_reuse: Value,
    spent_s: f64,
    metrics: Metrics,
    faulted: bool,
}

impl Trace {
    fn spend(&mut self, clock: Instant) {
        self.spent_s += clock.elapsed().as_secs_f64();
    }

    fn failed(&mut self, input: &str, failure: engine::Failure) -> String {
        match failure {
            engine::Failure::Harness(e) => {
                self.faulted = true;
                format!("{input}: harness: {e}")
            }
            engine::Failure::Engine(e) => format!("{input}: {e}"),
        }
    }
}

pub(crate) struct Job {
    pub(crate) at: String,
    pub(crate) atoms: usize,
    table: toml::Table,
    files: Vec<(String, Vec<u8>)>,
    timeout: Duration,
}

impl Job {
    pub(crate) fn at_claim_cutoff(
        &self,
        cutoffs: &rival::ClaimCutoff,
    ) -> Result<(Job, (f64, f64)), String> {
        let named = |e: String| format!("{}: {e}", self.at);
        let (table, pair) = at_abinit_cutoff(&self.table, cutoffs).map_err(named)?;
        let job = Job {
            at: self.at.clone(),
            atoms: self.atoms,
            table,
            files: self.files.clone(),
            timeout: self.timeout,
        };
        Ok((job, pair))
    }

    pub(crate) fn run(
        &self,
        bin: &Path,
        threads: NonZeroUsize,
        steps: bool,
    ) -> Result<engine::Run, String> {
        let named = |e: String| format!("{}: {e}", self.at);
        let mut table = self.table.clone();
        at_threads(&mut table, threads, steps).map_err(named)?;
        let text = toml::to_string(&table).map_err(|e| named(e.to_string()))?;
        engine::once(bin, &text, &self.files, self.timeout).map_err(|f| match f {
            engine::Failure::Harness(e) => named(format!("harness: {e}")),
            engine::Failure::Engine(e) => named(e),
        })
    }
}

fn at_threads(table: &mut toml::Table, p: NonZeroUsize, steps: bool) -> Result<(), String> {
    engine::set(table, "parallel", "threads", (p.get() as i64).into())?;
    if steps {
        engine::set(table, "outputs", "step_energies", true.into())?;
    }
    Ok(())
}

pub(crate) fn jobs(root: &Path, id: &str) -> Result<Vec<Job>, String> {
    let timeout = Duration::from_secs(Case::load(root, id)?.timeout_s());
    let mut out = Vec::new();
    let (inputs, own) = inputs(root, &root.join("benchmarks").join(id), None)?;
    for (name, text) in inputs {
        let at = format!("{id}/{name}");
        let named = |e: String| format!("{at}: {e}");
        let table: toml::Table = toml::from_str(&text).map_err(|e| named(e.to_string()))?;
        let species = Input(&table).species().map_err(named)?;
        let files = datasets::files(root, own.as_ref(), &Input(&table)).map_err(named)?;
        out.push(Job {
            at,
            atoms: species.len(),
            table,
            files,
            timeout,
        });
    }
    Ok(out)
}

type Named = Vec<(String, String)>;

pub(crate) fn inputs(
    root: &Path,
    dir: &Path,
    candidate: Option<&Path>,
) -> Result<(Named, Option<datasets::Table>), String> {
    let table = datasets::Table::of_case(root, dir, candidate)?;
    let named = |path: &Path, e: std::io::Error| format!("{}: {e}", path.display());
    let mut out = Vec::new();
    let first = dir.join(crate::case::INPUT_FILE);
    match fs::read_to_string(&first) {
        Ok(text) => out.push(("input".to_owned(), text)),
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(named(&first, e)),
    }
    let folder = dir.join(crate::case::INPUTS_DIR);
    let mut more: Vec<PathBuf> = match fs::read_dir(&folder) {
        Ok(entries) => entries
            .map(|entry| entry.map(|e| e.path()))
            .collect::<Result<_, _>>()
            .map_err(|e| named(&folder, e))?,
        Err(e) if e.kind() == ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(named(&folder, e)),
    };
    more.sort();
    for path in more {
        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned());
        match (stem, path.extension().is_some_and(|x| x == "toml")) {
            (Some(stem), true) if stem == "input" => {
                return Err(format!(
                    "{}: the name `input` belongs to input.toml; rename this file",
                    path.display()
                ));
            }
            (Some(stem), true) if stem.contains('@') => {
                return Err(format!(
                    "{}: `@` marks the generated inputs of crystals.json; rename this file",
                    path.display()
                ));
            }
            (Some(stem), true) => {
                let text = fs::read_to_string(&path).map_err(|e| named(&path, e))?;
                out.push((stem, text));
            }
            _ => {
                return Err(format!(
                    "{}: inputs/ holds only .toml files",
                    path.display()
                ));
            }
        }
    }
    let crystals = dir.join(crate::case::CRYSTALS);
    match fs::read_to_string(&crystals) {
        Ok(text) => out.extend(acwf::expand(root, &text, table.as_ref())?),
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(named(&crystals, e)),
    }
    if let Some(table) = &table {
        acwf::Split::read(root)?.blind(out.iter().map(|(name, _)| name.as_str()))?;
        for (name, text) in &mut out {
            let parsed: toml::Table = toml::from_str(text).map_err(|e| format!("{name}: {e}"))?;
            let species = Input(&parsed)
                .species()
                .map_err(|e| format!("{name}: {e}"))?;
            *text = table
                .with_files(text, &species)
                .map_err(|e| format!("{name}: {e}"))?;
        }
    }
    Ok((out, table))
}

pub(crate) fn filter_refused(tier: Tier) -> String {
    format!(
        "ORBITAR_CASE_FILTER runs only in the node tier, where case 10's shards run; a {} run covers every input",
        tier.name()
    )
}

pub(crate) fn selected(names: &[&str], selectors: &[String]) -> Result<Vec<String>, String> {
    if selectors.is_empty() {
        return Err("names no selector".into());
    }
    let picks = |name: &str, s: &str| {
        let system = acwf::system_of(name);
        name == s
            || system == Some(s)
            || system
                .and_then(|n| n.split_once('-'))
                .is_some_and(|(e, _)| e == s)
    };
    let unknown: Vec<&str> = (selectors.iter())
        .filter(|s| !names.iter().any(|name| picks(name, s)))
        .map(String::as_str)
        .collect();
    if !unknown.is_empty() {
        return Err(format!(
            "names no input of this case: {}",
            unknown.join(", ")
        ));
    }
    Ok((names.iter())
        .filter(|name| selectors.iter().any(|s| picks(name, s)))
        .map(|name| (*name).to_owned())
        .collect())
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Discretization {
    pub operations: Vec<DiscreteOperation>,
    pub coarse_grid: [u32; 3],
    pub fine_grid: [u32; 3],
    pub plane_waves: String,
    pub density_spheres: [String; 2],
    pub nyquist: bool,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscreteOperation {
    pub rotation: [[i32; 3]; 3],
    pub translation: [f64; 3],
}

impl Discretization {
    pub fn of(value: &Value) -> Result<Self, String> {
        if value.is_null() {
            return Err("no discretization; set outputs.discretization".into());
        }
        let record: Discretization = serde_json::from_value(value.clone())
            .map_err(|e| format!("discretization is not a whole record: {e}"))?;
        let identity = [[1, 0, 0], [0, 1, 0], [0, 0, 1]];
        if !record.operations.is_empty()
            && !record.operations.iter().any(|o| o.rotation == identity)
        {
            return Err("discretization: operations without the identity".into());
        }
        if record.coarse_grid.contains(&0) || record.fine_grid.contains(&0) {
            return Err("discretization: a grid with a zero dimension".into());
        }
        let hex = |h: &String| h.len() == 16 && h.chars().all(|c| c.is_ascii_hexdigit());
        if !hex(&record.plane_waves) || !record.density_spheres.iter().all(hex) {
            return Err("discretization: a signature that is not 16 hex digits".into());
        }
        Ok(record)
    }
}

pub use record::{readout, union, verify};
pub use reuse::PROTOCOL_FILES as REUSE_PROTOCOL;
pub use speed::{
    G_MIN, G_RESAMPLES, G_SEED, Logs, ORBITAR_SOLVES_IN_FLIGHT, PEAK_PSS_GUARD_BYTES, Peak,
    estimated_peak, g_interval, log_log_slope, past_the_guard,
};

pub struct Summaries {
    pub versus: Value,
    pub series: Value,
    pub skipped: Value,
    pub derived: Metrics,
    pub judged: Vec<String>,
}

pub fn replay(root: &Path, record: &Value) -> Result<Summaries, String> {
    let made = claim_summaries(root, record)?;
    if (record["schema"].as_u64()).and_then(speed::Logs::of_schema) != Some(speed::Logs::Pinned) {
        return Err(format!(
            "its schema {} sums up its speed blocks with the platform's logarithms, so no replay can check its readouts to the last bit; run the claim again",
            record["schema"]
        ));
    }
    let versus = match record["schema"].as_u64() {
        Some(schema) if schema < record::SCHEMA => before_wall_to_exit(&made.versus),
        _ => made.versus.clone(),
    };
    for (key, want) in [
        ("versus", &versus),
        ("skipped", &made.skipped),
        ("series", &made.series),
    ] {
        if !same_text(&record[key], want) {
            return Err(differs(key, &record[key], want));
        }
    }
    for (name, value) in &made.derived {
        let (got, want) = (&record["metrics"][name], json!(value));
        if !same_text(got, &want) {
            return Err(format!(
                "the record's metrics.{name} is {got}, but its speed blocks give {want}"
            ));
        }
    }
    if !made.judged.is_empty() {
        return Err(format!(
            "its speed blocks fail the case's reserved bounds: {}",
            made.judged.join("; ")
        ));
    }
    Ok(made)
}

fn before_wall_to_exit(made: &Value) -> Value {
    let mut made = made.clone();
    for v in made.as_array_mut().into_iter().flatten() {
        for key in ["g_wall", "wall_stop"] {
            let _ = v.as_object_mut().map(|v| v.remove(key));
        }
        for p in v["pairs"].as_array_mut().into_iter().flatten() {
            for key in ["medians_wall_s", "wall_ratio"] {
                let _ = p.as_object_mut().map(|p| p.remove(key));
            }
        }
    }
    made
}

fn same_text(got: &Value, want: &Value) -> bool {
    serde_json::to_string(got).ok() == serde_json::to_string(want).ok()
}

fn differs(key: &str, got: &Value, want: &Value) -> String {
    let (Some(given), Some(made)) = (got.as_array(), want.as_array()) else {
        return format!("the record's {key} is {got}, but its speed blocks give {want}");
    };
    if given.len() != made.len() {
        return format!(
            "the record's {key} holds {} entries, but its speed blocks give {}",
            given.len(),
            made.len()
        );
    }
    let Some(i) = (0..made.len()).find(|&i| !same_text(&given[i], &made[i])) else {
        return format!("the record's {key} is not what its speed blocks give");
    };
    let name = made[i]["code"]
        .as_str()
        .or(made[i]["input"].as_str())
        .unwrap_or("");
    let field = (made[i].as_object().into_iter().flatten())
        .find(|(k, v)| !same_text(&given[i][k.as_str()], v))
        .map_or_else(String::new, |(k, v)| {
            format!(": {k} is {}, but they give {v}", given[i][k.as_str()])
        });
    format!("the record's {key} for {name} is not what its speed blocks give{field}")
}

pub fn claim_summaries(root: &Path, record: &Value) -> Result<Summaries, String> {
    let id = record["case"].as_str().ok_or("the record names no case")?;
    let logs = (record["schema"].as_u64())
        .and_then(speed::Logs::of_schema)
        .ok_or(format!(
            "the record's schema {} has no summary arithmetic",
            record["schema"]
        ))?;
    let case = Case::load(root, id)?;
    let settings = rival::settings(root)?;
    let sweep = (Tier::Claim.policy().speed).map_or(&[][..], |s| &s.threads[..]);
    let (declared, _) = inputs(root, &root.join("benchmarks").join(id), None)?;
    let mut atoms: BTreeMap<&str, usize> = BTreeMap::new();
    for (name, text) in &declared {
        let table: toml::Table = toml::from_str(text).map_err(|e| format!("{name}: {e}"))?;
        atoms.insert(name, Input(&table).species()?.len());
    }
    let mut atoms_of: BTreeMap<String, usize> = atoms
        .iter()
        .map(|(name, size)| ((*name).to_owned(), *size))
        .collect();
    let mut sizes_of_held = Vec::new();
    let mut manifest: Vec<String> = declared.iter().map(|(name, _)| name.clone()).collect();
    let mut held: BTreeMap<String, Option<String>> = BTreeMap::new();
    for h in record["held_out"].as_array().into_iter().flatten() {
        let name = h["input"]
            .as_str()
            .ok_or(format!("a held-out entry names no input: {h}"))?;
        let stem = name.strip_prefix(rival::HELD_OUT).unwrap_or(name);
        let size = *atoms.get(stem).ok_or(format!(
            "the held-out {name} varies {stem}, which is no input of {id}"
        ))?;
        held.insert(name.to_owned(), h["base"].as_str().map(str::to_owned));
        manifest.push(name.to_owned());
        sizes_of_held.push((name.to_owned(), size));
    }
    for (name, size) in sizes_of_held {
        atoms_of.insert(name, size);
    }
    let paths = RivalPaths { id, held: &held };
    if record["inputs"] != json!(manifest) {
        return Err(format!(
            "the record's inputs {} are not the case's inputs and held-out names {manifest:?}",
            record["inputs"]
        ));
    }
    let mut blocks: Vec<speed::BlockRecord> = Vec::new();
    for b in record["speed"].as_array().into_iter().flatten() {
        blocks.push(
            serde_json::from_value(b.clone())
                .map_err(|e| format!("a speed block does not parse: {e}"))?,
        );
    }
    let ran: BTreeSet<(String, String)> = (blocks.iter())
        .filter_map(|b| {
            let identity = &b.reuse_key.as_ref()?.identity;
            Some((
                b.input.clone(),
                identity["input_sha256"].as_str()?.to_owned(),
            ))
        })
        .collect();
    for b in blocks.iter_mut().filter(|b| b.timed_stop.is_none()) {
        let stop = (declared.iter())
            .find(|(name, text)| {
                *name == b.input && ran.contains(&(b.input.clone(), reuse::sha256(text.as_bytes())))
            })
            .and_then(|(_, text)| toml::from_str::<toml::Table>(text).ok())
            .and_then(|t| t.get("scf")?.get("energy_tolerance_ha")?.as_float());
        b.timed_stop_source = stop.map(|_| speed::INPUT_STOP.to_owned());
        b.timed_stop = stop;
    }
    let mut wanted = BTreeSet::new();
    let mut skipped = Vec::new();
    for name in &manifest {
        for &r in case.rivals() {
            if let Some(why) = settings.skips(r, &paths.keyed(name)) {
                skipped.push(json!({
                    "code": r.adapter().name(), "input": name, "reason": why,
                }));
            }
        }
    }
    for p in sweep.iter().map(|p| p.get()) {
        for name in &manifest {
            wanted.insert((speed::Code::Orbitar, name.as_str(), p));
            for &r in case.rivals() {
                if settings.times(p) && settings.skips(r, &paths.keyed(name)).is_none() {
                    wanted.insert((speed::Code::Rival(r), name.as_str(), p));
                }
            }
        }
    }
    let mut seen = BTreeSet::new();
    for b in &blocks {
        let at = format!("{} {} at {} threads", b.code, b.input, b.threads);
        let key = (b.code, b.input.as_str(), b.threads.get());
        if !wanted.contains(&key) {
            return Err(format!(
                "the speed block of {at} is not in the case's manifest"
            ));
        }
        if !seen.insert(key) {
            return Err(format!("the record holds the speed block of {at} twice"));
        }
        let declared = atoms_of.get(b.input.as_str()).copied().unwrap_or(0);
        if b.atoms != declared {
            return Err(format!(
                "the speed block of {at} holds {} atoms, but its cell holds {declared}",
                b.atoms
            ));
        }
        speed::samples_hold(root, b, speed::ExitRows::Proven)?;
    }
    speed::one_stop_source(&blocks)?;
    if let Some((code, input, p)) = wanted.iter().find(|k| !seen.contains(*k)) {
        return Err(format!(
            "the case's manifest calls for a speed block of {code} {input} at {p} threads, which the record lacks"
        ));
    }
    let records: Vec<&speed::BlockRecord> = blocks.iter().collect();
    let compared = speed::versus(&records, case.milestone(), logs);
    if !compared.failures.is_empty() {
        return Err(compared.failures.join("; "));
    }
    let mut reserved = Metrics::new();
    let series = match case.claims().contains(&Claim::Memory) {
        false => Value::Null,
        true => {
            let codes: Vec<speed::Code> = std::iter::once(speed::Code::Orbitar)
                .chain(case.rivals().iter().map(|&r| speed::Code::Rival(r)))
                .collect();
            let expected: Vec<speed::Expected> = (declared.iter())
                .flat_map(|(name, _)| codes.iter().map(move |&code| (name.as_str(), code)))
                .map(|(input, code)| speed::Expected {
                    code,
                    input,
                    atoms: atoms[input],
                    skipped: match code {
                        speed::Code::Rival(r) => settings.skips(r, &rival::input_path(id, input)),
                        speed::Code::Orbitar => None,
                    },
                })
                .collect();
            reserved = speed::memory(&records, logs);
            let series = speed::series(&records, &expected, logs);
            reserved.extend(series.exponents);
            series.entries
        }
    };
    let bounds: BTreeMap<String, f64> = (case.tolerance().iter())
        .filter(|(key, _)| crate::case::is_reserved(key))
        .map(|(key, limit)| (key.clone(), *limit))
        .collect();
    let judged = record::judge(&bounds, &reserved);
    let read_out = |name: &str| {
        (record["readouts"].as_array().into_iter().flatten()).any(|r| r == name)
            || !record["metrics"][name].is_null()
            || (bounds.keys()).any(|key| crate::case::bounded(key).is_some_and(|(m, _)| m == name))
    };
    reserved.retain(|name, _| read_out(name));
    Ok(Summaries {
        versus: Value::Array(compared.entries),
        series,
        skipped: Value::Array(skipped),
        judged,
        derived: reserved,
    })
}

pub fn trial(session: Session, id: &'static str, measure: Measure) -> Trial {
    Trial::ignorable_test(id, move || match session.evaluate(id, measure) {
        Outcome::Pass => Ok(Completion::Completed),
        Outcome::Skipped => {
            println!("{id}: skipped: this tier does not run it, or it is retired");
            Ok(Completion::ignored_with("skipped"))
        }
        Outcome::Planned(why) => {
            println!("{id}: planned, still fails: {why}");
            Ok(Completion::Completed)
        }
        Outcome::Shard => {
            println!("{id}: shard passes; `cargo xtask shards` judges the case on every shard");
            Ok(Completion::Completed)
        }
        Outcome::Promote => Err(Failed::from(
            "planned case passes: set status = \"active\" and lock it",
        )),
        Outcome::Fail(why) => Err(Failed::from(why)),
    })
}

pub fn tally(ran: &Conclusion) -> String {
    format!(
        "benchmarks: {} case(s) ran, {} skipped",
        ran.num_passed + ran.num_failed,
        ran.num_ignored
    )
}

pub fn main(cases: &[(&'static str, Measure)]) -> ! {
    let args = Arguments::from_args();
    let session =
        crate::root().and_then(|root| Session::from_vars(&root, |key: &str| std::env::var_os(key)));
    let trials = match session {
        Ok(Some(session)) if session.contained().is_err() => {
            let refused = session.contained().err().unwrap_or_default();
            (cases.iter())
                .map(|&(id, _)| {
                    let refused = refused.clone();
                    Trial::test(id, move || Err(Failed::from(refused.clone())))
                })
                .collect()
        }
        Ok(Some(session)) => (cases.iter())
            .map(|&(id, measure)| trial(session.clone(), id, measure))
            .collect(),
        Ok(None) => {
            eprintln!("benchmarks: ORBITAR_BIN is unset; run `cargo xtask smoke`");
            cases
                .iter()
                .map(|&(id, _)| Trial::test(id, || Ok(())).with_ignored_flag(true))
                .collect()
        }
        Err(e) => vec![Trial::test("session", move || Err(Failed::from(e.clone())))],
    };
    let ran = libtest_mimic::run(&args, trials);
    println!("{}", tally(&ran));
    ran.exit()
}

fn git(root: &Path, args: &[&str]) -> String {
    crate::git(root, args).unwrap_or_else(|_| "unknown".into())
}

fn rustc() -> String {
    Command::new("rustc").arg("--version").output().map_or_else(
        |_| "unknown".into(),
        |o| String::from_utf8_lossy(&o.stdout).trim().to_owned(),
    )
}
