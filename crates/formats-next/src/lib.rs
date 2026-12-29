//! Readers for the NEXT three open file formats per Quarter app.
//!
//! `crates/readers` covers the top "Now" integrations per app (and detects a
//! few more). This crate takes, per app, the next three rows of the
//! integrations map (v1.1, 2026-12-13) that are open file formats and that
//! `crates/readers` does not already detect. Proprietary binary formats
//! (MATLAB .mat, LabVIEW TDMS, NASTRAN .op2, Vector BLF) and anything that
//! needs an SDK or an account (Onshape, W&B, CI and cloud APIs) are skipped.
//!
//! Every format has detection ([`detect`]: file name plus magic bytes or a
//! header) and a small real parser ([`read`]) that returns a [`Summary`]:
//! version fields, record counts, columns and timestamps. Values that may be
//! secret (config values, parameters) are never returned, only their names.

mod entropy;
mod flatbuf;
mod kernel;
mod pilot;
pub mod sqlite;
mod statics;
mod util;
mod voltage;

use std::fmt;
use std::path::Path;

/// The five apps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum App {
    Voltage,
    Pilot,
    Statics,
    Kernel,
    Entropy,
}

/// One of the fifteen formats this crate reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Format {
    // Voltage (electrical).
    /// PlatformIO project config (`platformio.ini`).
    PlatformioIni,
    /// SocketCAN `candump -l` log.
    CandumpLog,
    /// Kconfig `.config` (Zephyr, Linux, any Kconfig build).
    KconfigConfig,
    // Pilot (aerospace).
    /// ArduPilot DataFlash log (.bin).
    DataflashBin,
    /// MAVLink telemetry log (.tlog).
    MavlinkTlog,
    /// OpenMDAO case recorder file (SQLite).
    OpenmdaoCases,
    // Statics (mechanical).
    /// STL mesh, binary or ASCII.
    Stl,
    /// OpenFOAM dictionary or postProcessing table.
    Openfoam,
    /// HDF5 file.
    Hdf5,
    // Kernel (software).
    /// Any SQLite 3 database.
    Sqlite,
    /// Terraform plan JSON, `terraform show -json` state, or a raw .tfstate.
    TerraformJson,
    /// Kubernetes manifests (one or more YAML documents).
    KubernetesYaml,
    // Entropy (data science).
    /// DuckDB database file.
    Duckdb,
    /// Arrow IPC file (also Feather v2) or Arrow IPC stream.
    ArrowIpc,
    /// MLflow local run directory (`mlruns/<exp>/<run>/meta.yaml`).
    MlflowRun,
}

impl Format {
    pub const ALL: [Format; 15] = [
        Format::PlatformioIni,
        Format::CandumpLog,
        Format::KconfigConfig,
        Format::DataflashBin,
        Format::MavlinkTlog,
        Format::OpenmdaoCases,
        Format::Stl,
        Format::Openfoam,
        Format::Hdf5,
        Format::Sqlite,
        Format::TerraformJson,
        Format::KubernetesYaml,
        Format::Duckdb,
        Format::ArrowIpc,
        Format::MlflowRun,
    ];

    pub fn app(self) -> App {
        use Format::*;
        match self {
            PlatformioIni | CandumpLog | KconfigConfig => App::Voltage,
            DataflashBin | MavlinkTlog | OpenmdaoCases => App::Pilot,
            Stl | Openfoam | Hdf5 => App::Statics,
            Sqlite | TerraformJson | KubernetesYaml => App::Kernel,
            Duckdb | ArrowIpc | MlflowRun => App::Entropy,
        }
    }

    pub fn name(self) -> &'static str {
        use Format::*;
        match self {
            PlatformioIni => "PlatformIO platformio.ini",
            CandumpLog => "SocketCAN candump log",
            KconfigConfig => "Kconfig .config",
            DataflashBin => "ArduPilot DataFlash log",
            MavlinkTlog => "MAVLink telemetry log",
            OpenmdaoCases => "OpenMDAO case recorder",
            Stl => "STL mesh",
            Openfoam => "OpenFOAM dictionary or postProcessing table",
            Hdf5 => "HDF5",
            Sqlite => "SQLite database",
            TerraformJson => "Terraform plan or state JSON",
            KubernetesYaml => "Kubernetes manifests",
            Duckdb => "DuckDB database",
            ArrowIpc => "Arrow IPC (Feather v2)",
            MlflowRun => "MLflow run directory",
        }
    }
}

impl fmt::Display for Format {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// What a reader found. Every field is optional: a reader fills what its
/// format carries.
#[derive(Debug, Clone, PartialEq)]
pub struct Summary {
    pub format: Format,
    /// The format or tool version written in the file.
    pub version: Option<String>,
    /// The main record count (frames, messages, rows, triangles, resources).
    pub records: Option<u64>,
    /// Column, channel, table, section or member names.
    pub columns: Vec<String>,
    /// First and last timestamp, as written or as seconds.
    pub first_time: Option<String>,
    pub last_time: Option<String>,
    /// Other named facts, in a stable order.
    pub fields: Vec<(String, String)>,
}

impl Summary {
    pub fn new(format: Format) -> Self {
        Summary {
            format,
            version: None,
            records: None,
            columns: Vec::new(),
            first_time: None,
            last_time: None,
            fields: Vec::new(),
        }
    }

    pub fn field(&self, key: &str) -> Option<&str> {
        self.fields.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    pub(crate) fn set(&mut self, key: &str, value: impl ToString) {
        self.fields.push((key.to_string(), value.to_string()));
    }
}

#[derive(Debug)]
pub enum ReadError {
    Io(std::io::Error),
    /// The bytes are not this format (or not any of the fifteen).
    NotRecognised,
    /// The file is this format but broken or cut short.
    Malformed(String),
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReadError::Io(e) => write!(f, "io: {e}"),
            ReadError::NotRecognised => f.write_str("not a recognised format"),
            ReadError::Malformed(m) => write!(f, "malformed: {m}"),
        }
    }
}

impl std::error::Error for ReadError {}

impl From<std::io::Error> for ReadError {
    fn from(e: std::io::Error) -> Self {
        ReadError::Io(e)
    }
}

pub(crate) fn bad(msg: impl Into<String>) -> ReadError {
    ReadError::Malformed(msg.into())
}

/// Bytes [`detect`] looks at.
pub const SNIFF_LEN: usize = 8192;

/// Detect a format from a file name and its first bytes (up to [`SNIFF_LEN`]).
/// `size` is the full file length when known; binary STL needs it.
pub fn detect(name: &str, head: &[u8], size: Option<u64>) -> Option<Format> {
    let lower = name.to_ascii_lowercase();
    let base = lower.rsplit(['/', '\\']).next().unwrap_or(&lower).to_string();
    let ext = base.rsplit_once('.').map(|(_, e)| e.to_string()).unwrap_or_default();

    // Magic bytes first: they do not lie about names.
    if head.starts_with(sqlite::MAGIC) {
        return Some(if pilot::looks_openmdao(head) { Format::OpenmdaoCases } else { Format::Sqlite });
    }
    if statics::hdf5_magic_at_start(head) {
        return Some(Format::Hdf5);
    }
    if head.len() >= 12 && &head[8..12] == b"DUCK" {
        return Some(Format::Duckdb);
    }
    if head.starts_with(b"ARROW1") || entropy::looks_arrow_stream(head) {
        return Some(Format::ArrowIpc);
    }
    if head.starts_with(&[0xA3, 0x95, 0x80]) {
        return Some(Format::DataflashBin);
    }
    if pilot::looks_tlog(head) && (ext == "tlog" || ext.is_empty() || ext == "bin" || ext == "log") {
        return Some(Format::MavlinkTlog);
    }
    if statics::looks_stl(head, size) {
        return Some(Format::Stl);
    }

    let text = util::head_text(head);
    if base == "platformio.ini" || (ext == "ini" && voltage::looks_platformio(&text)) {
        return Some(Format::PlatformioIni);
    }
    if voltage::looks_candump(&text) {
        return Some(Format::CandumpLog);
    }
    if voltage::looks_kconfig(&base, &text) {
        return Some(Format::KconfigConfig);
    }
    if statics::looks_openfoam(&lower, &text) {
        return Some(Format::Openfoam);
    }
    if ext == "tfstate" || ((ext == "json" || ext.is_empty()) && kernel::looks_terraform(&text)) {
        return Some(Format::TerraformJson);
    }
    if (ext == "yaml" || ext == "yml") && kernel::looks_kubernetes(&text) {
        return Some(Format::KubernetesYaml);
    }
    if base == "meta.yaml" && entropy::looks_mlflow_meta(&text) {
        return Some(Format::MlflowRun);
    }
    if (ext == "arrow" || ext == "feather" || ext == "arrows") && head.len() >= 4 {
        // Old Feather v1 starts with FEA1: not Arrow IPC, so not ours.
        if !head.starts_with(b"FEA1") && entropy::looks_arrow_stream(head) {
            return Some(Format::ArrowIpc);
        }
    }
    None
}

/// Detect and read a file. An MLflow run is read from its directory or its
/// `meta.yaml`.
pub fn read(path: &Path) -> Result<Summary, ReadError> {
    if path.is_dir() && path.join("meta.yaml").is_file() {
        return entropy::read_mlflow(path);
    }
    let bytes = std::fs::read(path)?;
    let name = path.to_string_lossy();
    let head = &bytes[..bytes.len().min(SNIFF_LEN)];
    let format = detect(&name, head, Some(bytes.len() as u64)).ok_or(ReadError::NotRecognised)?;
    read_as(format, path, &bytes)
}

/// Read bytes as a given format. `path` is used only by MLflow (a directory).
pub fn read_as(format: Format, path: &Path, bytes: &[u8]) -> Result<Summary, ReadError> {
    use Format::*;
    match format {
        PlatformioIni => voltage::read_platformio(&util::text(bytes)),
        CandumpLog => voltage::read_candump(&util::text(bytes)),
        KconfigConfig => voltage::read_kconfig(&util::text(bytes)),
        DataflashBin => pilot::read_dataflash(bytes),
        MavlinkTlog => pilot::read_tlog(bytes),
        OpenmdaoCases => pilot::read_openmdao(bytes),
        Stl => statics::read_stl(bytes),
        Openfoam => statics::read_openfoam(&util::text(bytes)),
        Hdf5 => statics::read_hdf5(bytes),
        Sqlite => kernel::read_sqlite(bytes),
        TerraformJson => kernel::read_terraform(bytes),
        KubernetesYaml => kernel::read_kubernetes(&util::text(bytes)),
        Duckdb => entropy::read_duckdb(bytes),
        ArrowIpc => entropy::read_arrow(bytes),
        MlflowRun => {
            let dir = if path.is_dir() { path } else { path.parent().unwrap_or(path) };
            entropy::read_mlflow(dir)
        }
    }
}
