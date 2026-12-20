//! Command-line parsing for the driver.
//!
//! The parser recognizes the full M6 command surface. Online-change options
//! select the runtime store, a live control host, an explicit diff baseline,
//! and the rename/watch controls (`--dry-run`, `--watch-timeout`).

use stc_manifest::{DebugProtocol, LintLevel};
use stc_runtime::ethercat::{
    authoring::{Edit, Exposure, Product},
    config::ChannelExposure,
    esi::model::PdoDirection,
    pdo::EntryKey,
};

use crate::build::{BuildMode, Emit, Request};
use crate::report::{ColorChoice, DiagnosticPaths, Format, LintOverrides};

/// A driver command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Command {
    /// Lex and parse one file, optionally dumping the CST/AST.
    Parse,
    /// Analyze a project (or the manifest-free file list).
    Check,
    /// Build a project (or the manifest-free file list).
    Build,
    /// Scaffold a new project.
    New,
    /// Build and execute a project.
    Run,
    /// Build and run a project under a debug session, or attach to one.
    Debug,
    /// Build and run the test suite.
    Test,
    /// Format sources.
    Fmt,
    /// Remove the configured output directory.
    Clean,
    /// Print the build metadata summary.
    Metadata,
    /// Print the conformance/feature summary.
    Compliance,
    /// Export the active manifest.
    OnlineDownload,
    /// Compare a candidate manifest with the active baseline.
    OnlineDiff,
    /// Serve a persistent remote-debug runtime on the host.
    Serve,
    /// Query a remote debug session from the development host.
    Remote,
    /// Source-, manifest-, and profile-aware tracked rename.
    Rename,
    /// Serve the Language Server Protocol over standard input and output.
    Lsp,
    /// Serve the Debug Adapter Protocol over standard input and output.
    Dap,
    /// Emit or verify the canonical core-HIR dump (P0.6).
    HirDump,
    Verify,
    EmitLean,
    /// Inspect EtherCAT device descriptions (WL-7).
    Ethercat,
    Io,
}

/// `stc hir-dump` options.
#[derive(Clone, Debug, Default)]
pub(crate) struct HirDumpOptions {
    /// `--output <path>`: write the dump instead of stdout.
    pub(crate) output: Option<String>,
    /// `--verify <path>`: validate a dump without emitting one.
    pub(crate) verify: Option<String>,
}

/// `stc ethercat` options (WL-7 phases 1-4).
#[derive(Clone, Debug, Default)]
pub(crate) struct EthercatOptions {
    pub(crate) pdos: Vec<u16>,
    /// `--esi-dir <dir>`: ESI library root.
    pub(crate) esi_dir: Option<String>,
    /// `--vendor <id>`: identity filter for `esi inspect`.
    pub(crate) vendor: Option<u32>,
    /// `--product <id>`: identity filter for `esi inspect`.
    pub(crate) product: Option<u32>,
    /// Exact ESI type for a physical-only module.
    pub(crate) invisible: Option<String>,
    /// `--revision <id>`: optional revision pin for `esi inspect`.
    pub(crate) revision: Option<u32>,
    /// `--topology <path>`: desired topology draft.
    pub(crate) topology: Option<String>,
    /// `--observed <path>`: recorded observation instead of a live scan.
    pub(crate) observed: Option<String>,
    /// `--session <path>`: setup-mode session descriptor.
    pub(crate) session: Option<String>,
    /// `--master <index>`: managed master for setup mode.
    pub(crate) master: Option<u16>,
    /// `--pin-serial`: capture the observed serial as an instance check.
    pub(crate) pin_serial: bool,
    /// `--pin-alias`: capture the observed alias as an instance check.
    pub(crate) pin_alias: bool,
    /// `--config <path>`: desired engineering configuration draft.
    pub(crate) config: Option<String>,
    /// `--observed-config <path>`: recorded configuration observation.
    pub(crate) observed_config: Option<String>,
    /// `--profile <path>`: machine profile to cross-check the projection.
    pub(crate) profile: Option<String>,
    /// `--object <position:index:subindex>`: explicit capture target.
    pub(crate) targets: Vec<(u16, u16, u8)>,
    /// `--out <path>`: output path for `config project`.
    pub(crate) out: Option<String>,
    /// `--type <name>`: typed startup value spelling for `sdo save-startup`.
    pub(crate) value_type: Option<String>,
    /// `--state <preop|safeop>`: state a saved startup operation runs in.
    pub(crate) state: Option<String>,
    /// `--verify <none|best-effort|required>`: saved verification policy.
    pub(crate) verify: Option<String>,
    /// `--timeout-ms <ms>`: saved startup operation timeout.
    pub(crate) timeout_ms: Option<u32>,
    /// `--width <8|16|32>`: saved startup SDO wire width.
    pub(crate) width: Option<u16>,
    /// `--bound-channel <device:channel>`: a channel `stc.toml` binds.
    pub(crate) bound_channels: Vec<String>,
    /// `--cycle-ns <ns>`: runtime cycle used to resolve declared DC factors.
    pub(crate) cycle_ns: Option<u64>,
    /// Parsed action.
    pub(crate) action: Option<EthercatAction>,
}

/// The `stc ethercat` action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum EthercatAction {
    DriverStatus,
    DriverInstall(Option<String>),
    ConfigInit,
    ConfigEdit(Edit),
    /// List every description in the library.
    List,
    /// Search the library.
    Search {
        /// Query string.
        query: String,
    },
    /// Inspect an explicit ESI source file.
    InspectSource {
        /// Source path.
        source: String,
    },
    /// Inspect the description one identity resolves to.
    InspectIdentity,
    /// Show and validate the desired topology.
    TopologyShow,
    /// Scan the bus and report the observed topology.
    TopologyScan,
    /// Compare the desired topology with the observed topology.
    TopologyDiff,
    /// Capture the observed topology into a new draft.
    TopologyCapture {
        /// Output draft path.
        output: String,
    },
    /// Inspect one position on the bus.
    SlaveInspect {
        /// Machine slot to inspect.
        position: u16,
    },
    /// Read back the live PDO assignment/mapping of one position.
    SlavePdos {
        /// Machine slot to inspect.
        position: u16,
    },
    /// List the merged object dictionary of one position.
    SdoList {
        /// Machine slot to inspect.
        position: u16,
    },
    /// Inspect one object/subindex of the merged dictionary.
    SdoInspect {
        /// Machine slot to inspect.
        position: u16,
        /// Object index.
        index: u16,
        /// Object subindex.
        subindex: u8,
    },
    /// Read one SDO value from the connected device.
    SdoRead {
        /// Machine slot to read.
        position: u16,
        /// Object index.
        index: u16,
        /// Object subindex.
        subindex: u8,
    },
    /// Write one SDO value to the connected device.
    SdoWrite {
        /// Machine slot to write.
        position: u16,
        /// Object index.
        index: u16,
        /// Object subindex.
        subindex: u8,
        /// Typed literal, parsed against the declared object type.
        value: String,
    },
    /// Show the desired engineering configuration draft.
    ConfigShow,
    /// Validate the desired engineering configuration offline.
    ConfigValidate,
    /// Compare the desired configuration with a recorded observation.
    ConfigDiff,
    /// Capture recorded object values as startup settings.
    ConfigCapture {
        /// Output configuration path.
        output: String,
    },
    /// Save the configuration in canonical form.
    ConfigSave,
    /// Print the compiler-facing projection of the selected modes.
    ConfigProject,
    /// Save one value as a startup setting of the selected mode.
    SdoSaveStartup {
        /// Machine slot the operation targets.
        position: u16,
        /// Object index.
        index: u16,
        /// Object subindex.
        subindex: u8,
        /// Typed literal.
        value: String,
    },
    /// Enter setup mode.
    SetupEnter,
    /// Leave setup mode.
    SetupLeave,
    /// Report the setup-mode state.
    SetupStatus,
}

/// `stc test` options.
#[derive(Clone, Debug, Default)]
pub(crate) struct TestOptions {
    /// `--list`: print discovered tests without building.
    pub list: bool,
    /// `--exact`: match positional filters against complete test names.
    pub exact: bool,
    /// `--no-run`: build test artifacts without executing them.
    pub no_run: bool,
    /// `--timeout <duration>` override in nanoseconds.
    pub timeout_ns: Option<u64>,
    /// `-- --nocapture`: forward test-host output.
    pub nocapture: bool,
    /// `--coverage`/`--no-coverage`; `None` uses `[test] coverage`.
    pub coverage: Option<bool>,
    /// `--coverage-out <dir>` report directory.
    pub coverage_out: Option<String>,
}

/// Online-change command options.
#[derive(Clone, Debug, Default)]
pub(crate) struct OnlineOptions {
    /// `--out`: download envelope output path; stdout when absent.
    pub(crate) out: Option<String>,
    /// `--binary`: optional binary manifest projection output path.
    pub(crate) binary: Option<String>,
    /// `--store`: runtime manifest-store directory.
    pub(crate) store: Option<String>,
    /// `--host`: live control endpoint.
    pub(crate) host: Option<String>,
    /// `--nonce`: live control nonce.
    pub(crate) nonce: Option<String>,
    /// `--baseline`: explicit diff baseline manifest.
    pub(crate) baseline: Option<String>,
}

/// `stc serve` actions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ServeAction {
    /// Start a persistent runtime.
    #[default]
    Start,
    /// Print the running session status.
    Status,
    /// Deploy a module/manifest pair through the control channel.
    Deploy,
    /// Release a launch-paused serve host.
    Release,
    /// Stop the running session.
    Stop,
}

/// `stc serve` options.
#[derive(Clone, Debug, Default)]
pub(crate) struct ServeOptions {
    /// Selected action.
    pub(crate) action: ServeAction,
    /// Remote work directory; defaults to the current directory.
    pub(crate) work_dir: Option<String>,
    /// Session descriptor path; defaults under the work directory.
    pub(crate) session: Option<String>,
    /// Control endpoint path; defaults under the work directory.
    pub(crate) control_endpoint: Option<String>,
    /// Start from existing artifacts without building.
    pub(crate) no_build: bool,
    /// Start paused and wait for `stc serve release`.
    pub(crate) start_paused: bool,
    /// Deploy module path.
    pub(crate) deploy_module: Option<String>,
    /// Deploy GOT manifest path.
    pub(crate) deploy_manifest: Option<String>,
}

/// `stc remote` actions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum RemoteAction {
    /// Report the remote/local source identity and deployment options.
    #[default]
    Status,
}

/// `stc remote` options.
#[derive(Clone, Debug, Default)]
pub(crate) struct RemoteOptions {
    /// Selected action.
    pub(crate) action: RemoteAction,
    /// SSH destination.
    pub(crate) remote: Option<String>,
    /// Remote work directory.
    pub(crate) remote_dir: Option<String>,
    /// Remote `stc` program or path.
    pub(crate) remote_stc: Option<String>,
    /// Attach-time deployment choice.
    pub(crate) remote_deploy: Option<String>,
    /// Remote session descriptor.
    pub(crate) remote_session: Option<String>,
}

/// Debug-session options shared by `stc debug` and `stc run --debug-server`.
#[derive(Clone, Debug, Default)]
pub(crate) struct DebugOptions {
    /// `stc debug --attach <endpoint-file>`.
    pub(crate) attach: Option<String>,
    /// `stc debug --endpoint <path>`.
    pub(crate) endpoint: Option<String>,
    /// `stc debug --batch <file>|-`.
    pub(crate) batch: Option<String>,
    /// Initial `--break <file>:<line>[:<column>]` entries.
    pub(crate) breaks: Vec<String>,
    /// Initial `--watch <target>` entries.
    pub(crate) watches: Vec<String>,
    /// `--allow-write`.
    pub(crate) allow_write: bool,
    /// `--allow-force`.
    pub(crate) allow_force: bool,
    /// `--session-timeout` in nanoseconds; `None` inherits the manifest
    /// setting and zero disables the bound.
    pub(crate) session_timeout_ns: Option<u64>,
    /// `--debug-protocol`.
    pub(crate) protocol: Option<DebugProtocol>,
    /// `stc run --debug-server`.
    pub(crate) server: bool,
    /// `stc run --debug-endpoint <path>`.
    pub(crate) server_endpoint: Option<String>,
    /// SSH destination for a remote `stc debug` session (`user@host`).
    pub(crate) remote: Option<String>,
    /// Remote work directory.
    pub(crate) remote_dir: Option<String>,
    /// Remote `stc` program or path.
    pub(crate) remote_stc: Option<String>,
    /// Attach-time deployment choice.
    pub(crate) remote_deploy: Option<String>,
    /// Remote session descriptor.
    pub(crate) remote_session: Option<String>,
}

/// A parsed invocation.
pub(crate) struct Invocation {
    /// Selected command.
    pub(crate) command: Command,
    /// Positional arguments (files, a scaffold path, test filters, or rename keys).
    pub(crate) paths: Vec<String>,
    /// Diagnostic message format.
    pub(crate) format: Format,
    /// How project-mode diagnostics name source files.
    pub(crate) diagnostic_paths: DiagnosticPaths,
    /// Color selection.
    pub(crate) color: ColorChoice,
    /// `-q`.
    pub(crate) quiet: bool,
    /// `-v` count; 0, 1, or 2.
    pub(crate) verbosity: u8,
    /// `--relaxed`.
    pub(crate) relaxed: bool,
    /// `--ast` (parse only).
    pub(crate) ast: bool,
    /// `--manifest-path`.
    pub(crate) manifest: Option<String>,
    /// `--locked`.
    pub(crate) locked: bool,
    /// CLI lint overrides.
    pub(crate) lints: LintOverrides,
    /// `run --watch`.
    pub(crate) watch: bool,
    /// Optional `--watch-timeout` in nanoseconds.
    pub(crate) watch_timeout_ns: Option<u64>,
    /// `rename --dry-run`.
    pub(crate) dry_run: bool,
    /// Online-change options.
    pub(crate) online: OnlineOptions,
    /// `stc serve` options.
    pub(crate) serve: ServeOptions,
    /// `stc remote` options.
    pub(crate) remote: RemoteOptions,
    /// `fmt --check`.
    pub(crate) fmt_check: bool,
    /// `clean --test`: remove only the test artifact tree.
    pub(crate) clean_test: bool,
    /// Build settings and overrides.
    pub(crate) build: Request,
    /// `stc test` options.
    pub(crate) test: TestOptions,
    /// Debug-session options.
    pub(crate) debug: DebugOptions,
    pub(crate) lean_with_hir: bool,
    pub(crate) lean_roots: Vec<String>,
    /// `stc hir-dump` options.
    pub(crate) hir_dump: HirDumpOptions,
    /// `stc ethercat` options.
    pub(crate) ethercat: EthercatOptions,
    pub(crate) io: IoOptions,
}

/// Parses argv.
///
/// Returns `Ok(None)` when `--help`/`--version` was handled.
///
/// # Errors
///
/// Returns a usage message for unknown commands/options, missing values, and
/// options used with the wrong command.
pub(crate) fn parse(args: &[String]) -> Result<Option<Invocation>, String> {
    if args.is_empty()
        || (args[0] == "online"
            && args
                .get(1)
                .is_some_and(|a| matches!(a.as_str(), "-h" | "--help")))
        || ((args[0] == "--color" || args[0].starts_with("--color="))
            && args.iter().any(|a| matches!(a.as_str(), "-h" | "--help")))
    {
        help::show(args)?;
        return Ok(None);
    }
    let mut index = 0;
    let command = match args[index].as_str() {
        "help" | "--help" | "-h" => {
            help::show(args)?;
            return Ok(None);
        }
        "--version" | "-V" => {
            println!("stc {}", env!("CARGO_PKG_VERSION"));
            return Ok(None);
        }
        "parse" => Command::Parse,
        "check" => Command::Check,
        "build" => Command::Build,
        "new" => Command::New,
        "run" => Command::Run,
        "debug" => Command::Debug,
        "serve" => Command::Serve,
        "remote" => Command::Remote,
        "test" => Command::Test,
        "fmt" => Command::Fmt,
        "clean" => Command::Clean,
        "metadata" => Command::Metadata,
        "compliance" => Command::Compliance,
        "rename" => Command::Rename,
        "lsp" => Command::Lsp,
        "dap" => Command::Dap,
        "verify" => Command::Verify,
        "emit-lean" => Command::EmitLean,
        "hir-dump" => Command::HirDump,
        "ethercat" => Command::Ethercat,
        "io" => Command::Io,
        "online" => {
            let subcommand = args
                .get(1)
                .ok_or_else(|| "`online` needs `download` or `diff`".to_string())?;
            index = 1;
            match subcommand.as_str() {
                "download" => Command::OnlineDownload,
                "diff" => Command::OnlineDiff,
                other => {
                    return Err(format!(
                        "unknown online subcommand `{other}` (expected `download` or `diff`)"
                    ));
                }
            }
        }
        other => return Err(format!("unknown command `{other}`")),
    };
    index += 1;

    if command == Command::Lsp {
        return parse_lsp(args, index);
    }
    if command == Command::Dap {
        return parse_dap(args, index);
    }
    if command == Command::Serve {
        return parse_serve(args, index);
    }
    if command == Command::Remote {
        return parse_remote(args, index);
    }

    let mut format = Format::Human;
    let mut diagnostic_paths = DiagnosticPaths::Package;
    let mut diagnostic_paths_explicit = false;
    let mut color = ColorChoice::Auto;
    let mut quiet = false;
    let mut verbosity = 0_u8;
    let mut relaxed = false;
    let mut ast = false;
    let mut manifest = None;
    let mut locked = false;
    let mut lints = LintOverrides::default();
    let mut watch = false;
    let mut watch_timeout_ns = None;
    let mut dry_run = false;
    let mut online = OnlineOptions::default();
    let mut fmt_check = false;
    let mut clean_test = false;
    let mut test = TestOptions::default();
    let mut debug = DebugOptions::default();
    let mut lean_with_hir = false;
    let mut lean_roots = Vec::new();
    let mut hir_dump = HirDumpOptions::default();
    let mut ethercat = EthercatOptions::default();
    let mut io = IoOptions::default();
    let mut paths = Vec::new();
    let mut build = Request::default();

    while index < args.len() {
        let argument = args[index].as_str();
        match argument {
            "--help" | "-h" => {
                help::show(args)?;
                return Ok(None);
            }
            "--version" | "-V" => {
                println!("stc {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "--relaxed" => relaxed = true,
            "--ast" => ast = true,
            "--locked" => locked = true,
            "--watch" if command == Command::Debug => {
                debug.watches.push(next_value(args, &mut index, "--watch")?);
            }
            other if command == Command::Debug && other.starts_with("--watch=") => {
                debug.watches.push(other["--watch=".len()..].to_owned());
            }
            "--watch" => watch = true,
            "--watch-timeout" => {
                watch_timeout_ns = Some(parse_cycle_time(&next_value(
                    args,
                    &mut index,
                    "--watch-timeout",
                )?)?);
            }
            other if other.starts_with("--watch-timeout=") => {
                watch_timeout_ns = Some(parse_cycle_time(&other["--watch-timeout=".len()..])?);
            }
            "--dry-run" => dry_run = true,
            "--check" => fmt_check = true,
            "--test" => clean_test = true,
            "--list" => test.list = true,
            "--exact" => test.exact = true,
            "--no-run" => test.no_run = true,
            "--with-hir" if command == Command::EmitLean => lean_with_hir = true,
            "--pou" if command == Command::EmitLean => {
                lean_roots.push(next_value(args, &mut index, "--pou")?);
            }
            other if command == Command::EmitLean && other.starts_with("--pou=") => {
                lean_roots.push(other["--pou=".len()..].to_owned());
            }
            "--coverage" => {
                if test.coverage == Some(false) {
                    return Err(
                        "STC-E-PROJECT-010: `--coverage` and `--no-coverage` are mutually exclusive"
                            .into(),
                    );
                }
                test.coverage = Some(true);
            }
            "--no-coverage" => {
                if test.coverage == Some(true) {
                    return Err(
                        "STC-E-PROJECT-010: `--coverage` and `--no-coverage` are mutually exclusive"
                            .into(),
                    );
                }
                test.coverage = Some(false);
            }
            "--coverage-out" => {
                test.coverage_out = Some(next_value(args, &mut index, "--coverage-out")?);
            }
            other if other.starts_with("--coverage-out=") => {
                test.coverage_out = Some(other["--coverage-out=".len()..].to_owned());
            }
            "--timeout" => {
                test.timeout_ns = Some(parse_cycle_time(&next_value(
                    args,
                    &mut index,
                    "--timeout",
                )?)?);
            }
            other if other.starts_with("--timeout=") => {
                test.timeout_ns = Some(parse_cycle_time(&other["--timeout=".len()..])?);
            }
            "--" => {
                if command != Command::Test {
                    return Err("`--` is only valid with `stc test`".into());
                }
                for passthrough in &args[index + 1..] {
                    match passthrough.as_str() {
                        "--nocapture" => test.nocapture = true,
                        other => {
                            return Err(format!(
                                "unknown test argument `{other}` (expected `--nocapture`)"
                            ));
                        }
                    }
                }
                break;
            }
            "-q" | "--quiet" => quiet = true,
            "-v" | "--verbose" => verbosity = verbosity.max(1),
            "-vv" => verbosity = 2,
            "--debug" => select_build_mode(&mut build, BuildMode::Debug)?,
            "--release" => select_build_mode(&mut build, BuildMode::Release)?,
            "--debug-server" => debug.server = true,
            "--debug-endpoint" => {
                debug.server_endpoint = Some(next_value(args, &mut index, "--debug-endpoint")?);
            }
            other if other.starts_with("--debug-endpoint=") => {
                debug.server_endpoint = Some(other["--debug-endpoint=".len()..].to_owned());
            }
            "--debug-protocol" => {
                debug.protocol = Some(parse_debug_protocol(&next_value(
                    args,
                    &mut index,
                    "--debug-protocol",
                )?)?);
            }
            other if other.starts_with("--debug-protocol=") => {
                debug.protocol = Some(parse_debug_protocol(&other["--debug-protocol=".len()..])?);
            }
            "--attach" => {
                // A remote attach has no local endpoint file, so the value is
                // optional; a local attach still requires one at run time.
                if args
                    .get(index + 1)
                    .is_some_and(|value| !value.starts_with('-'))
                {
                    debug.attach = Some(next_value(args, &mut index, "--attach")?);
                } else {
                    debug.attach = Some(String::new());
                }
            }
            other if other.starts_with("--attach=") => {
                debug.attach = Some(other["--attach=".len()..].to_owned());
            }
            "--remote" => {
                debug.remote = Some(next_value(args, &mut index, "--remote")?);
            }
            other if other.starts_with("--remote=") => {
                debug.remote = Some(other["--remote=".len()..].to_owned());
            }
            "--remote-dir" => {
                debug.remote_dir = Some(next_value(args, &mut index, "--remote-dir")?);
            }
            other if other.starts_with("--remote-dir=") => {
                debug.remote_dir = Some(other["--remote-dir=".len()..].to_owned());
            }
            "--remote-stc" => {
                debug.remote_stc = Some(next_value(args, &mut index, "--remote-stc")?);
            }
            other if other.starts_with("--remote-stc=") => {
                debug.remote_stc = Some(other["--remote-stc=".len()..].to_owned());
            }
            "--remote-deploy" => {
                debug.remote_deploy = Some(next_value(args, &mut index, "--remote-deploy")?);
            }
            other if other.starts_with("--remote-deploy=") => {
                debug.remote_deploy = Some(other["--remote-deploy=".len()..].to_owned());
            }
            "--remote-session" => {
                debug.remote_session = Some(next_value(args, &mut index, "--remote-session")?);
            }
            other if other.starts_with("--remote-session=") => {
                debug.remote_session = Some(other["--remote-session=".len()..].to_owned());
            }
            "--endpoint" => {
                debug.endpoint = Some(next_value(args, &mut index, "--endpoint")?);
            }
            other if other.starts_with("--endpoint=") => {
                debug.endpoint = Some(other["--endpoint=".len()..].to_owned());
            }
            "--batch" => {
                debug.batch = Some(next_value(args, &mut index, "--batch")?);
            }
            other if other.starts_with("--batch=") => {
                debug.batch = Some(other["--batch=".len()..].to_owned());
            }
            "--break" => {
                debug.breaks.push(next_value(args, &mut index, "--break")?);
            }
            other if other.starts_with("--break=") => {
                debug.breaks.push(other["--break=".len()..].to_owned());
            }
            "--allow-write" => debug.allow_write = true,
            "--allow-force" => debug.allow_force = true,
            "--session-timeout" => {
                debug.session_timeout_ns = Some(parse_debug_timeout(&next_value(
                    args,
                    &mut index,
                    "--session-timeout",
                )?)?);
            }
            other if other.starts_with("--session-timeout=") => {
                debug.session_timeout_ns =
                    Some(parse_debug_timeout(&other["--session-timeout=".len()..])?);
            }
            "--cold" => build.cold = true,
            "--allow-untracked-removal" => build.allow_untracked_removal = true,
            "--deny" => {
                let value = next_value(args, &mut index, "--deny")?;
                if value != "warnings" {
                    return Err(format!("`--deny` expects `warnings`, found `{value}`"));
                }
                lints.set("warnings", LintLevel::Deny)?;
            }
            "-D" | "-W" | "-A" => {
                let flag = argument.as_bytes()[1] as char;
                let value = next_value(args, &mut index, argument)?;
                apply_lint(&mut lints, flag, &value)?;
            }
            other if is_attached_lint(other) => {
                let flag = other.as_bytes()[1] as char;
                apply_lint(&mut lints, flag, &other[2..])?;
            }
            "--message-format" => {
                let value = next_value(args, &mut index, "--message-format")?;
                format = parse_format(&value)?;
            }
            other if other.starts_with("--message-format=") => {
                format = parse_format(&other["--message-format=".len()..])?;
            }
            "--diagnostic-paths" => {
                let value = next_value(args, &mut index, "--diagnostic-paths")?;
                diagnostic_paths = DiagnosticPaths::parse(&value)?;
                diagnostic_paths_explicit = true;
            }
            other if other.starts_with("--diagnostic-paths=") => {
                diagnostic_paths = DiagnosticPaths::parse(&other["--diagnostic-paths=".len()..])?;
                diagnostic_paths_explicit = true;
            }
            "--color" => {
                let value = next_value(args, &mut index, "--color")?;
                color = ColorChoice::parse(&value)?;
            }
            other if other.starts_with("--color=") => {
                color = ColorChoice::parse(&other["--color=".len()..])?;
            }
            "--manifest-path" => {
                manifest = Some(next_value(args, &mut index, "--manifest-path")?);
            }
            other if other.starts_with("--manifest-path=") => {
                manifest = Some(other["--manifest-path=".len()..].to_owned());
            }
            "--name" => build.name = Some(next_value(args, &mut index, "--name")?),
            other if other.starts_with("--name=") => {
                build.name = Some(other["--name=".len()..].to_owned());
            }
            "--emit" => {
                build.emit = parse_emit(&next_value(args, &mut index, "--emit")?)?;
            }
            other if other.starts_with("--emit=") => {
                build.emit = parse_emit(&other["--emit=".len()..])?;
            }
            "--out-dir" => {
                build.out_dir = Some(next_value(args, &mut index, "--out-dir")?);
                build.out_dir_explicit = true;
            }
            other if other.starts_with("--out-dir=") => {
                build.out_dir = Some(other["--out-dir=".len()..].to_owned());
                build.out_dir_explicit = true;
            }
            "--output" => {
                hir_dump.output = Some(next_value(args, &mut index, "--output")?);
            }
            other if other.starts_with("--output=") => {
                hir_dump.output = Some(other["--output=".len()..].to_owned());
            }
            "--verify" if command != Command::Ethercat => {
                hir_dump.verify = Some(next_value(args, &mut index, "--verify")?);
            }
            other if command != Command::Ethercat && other.starts_with("--verify=") => {
                hir_dump.verify = Some(other["--verify=".len()..].to_owned());
            }
            "--out" if command != Command::Ethercat => {
                online.out = Some(next_value(args, &mut index, "--out")?);
            }
            other if command != Command::Ethercat && other.starts_with("--out=") => {
                online.out = Some(other["--out=".len()..].to_owned());
            }
            "--binary" => online.binary = Some(next_value(args, &mut index, "--binary")?),
            other if other.starts_with("--binary=") => {
                online.binary = Some(other["--binary=".len()..].to_owned());
            }
            "--store" => online.store = Some(next_value(args, &mut index, "--store")?),
            other if other.starts_with("--store=") => {
                online.store = Some(other["--store=".len()..].to_owned());
            }
            "--host" => online.host = Some(next_value(args, &mut index, "--host")?),
            other if other.starts_with("--host=") => {
                online.host = Some(other["--host=".len()..].to_owned());
            }
            "--nonce" => online.nonce = Some(next_value(args, &mut index, "--nonce")?),
            other if other.starts_with("--nonce=") => {
                online.nonce = Some(other["--nonce=".len()..].to_owned());
            }
            "--baseline" => online.baseline = Some(next_value(args, &mut index, "--baseline")?),
            other if other.starts_with("--baseline=") => {
                online.baseline = Some(other["--baseline=".len()..].to_owned());
            }
            "--target" => build.target = Some(next_value(args, &mut index, "--target")?),
            other if other.starts_with("--target=") => {
                build.target = Some(other["--target=".len()..].to_owned());
            }
            "--clang" => build.clang = Some(next_value(args, &mut index, "--clang")?),
            other if other.starts_with("--clang=") => {
                build.clang = Some(other["--clang=".len()..].to_owned());
            }
            "--runtime" => build.runtime = Some(next_value(args, &mut index, "--runtime")?),
            other if other.starts_with("--runtime=") => {
                build.runtime = Some(other["--runtime=".len()..].to_owned());
            }
            "--got-manifest" => {
                build.got_manifest = Some(next_value(args, &mut index, "--got-manifest")?);
            }
            other if other.starts_with("--got-manifest=") => {
                build.got_manifest = Some(other["--got-manifest=".len()..].to_owned());
            }
            "--rename" => {
                let value = next_value(args, &mut index, "--rename")?;
                build.renames.push(parse_rename(&value)?);
            }
            other if other.starts_with("--rename=") => {
                build
                    .renames
                    .push(parse_rename(&other["--rename=".len()..])?);
            }
            "--cycles" => {
                build.run.cycles = Some(parse_cycles(&next_value(args, &mut index, "--cycles")?)?);
            }
            other if other.starts_with("--cycles=") => {
                build.run.cycles = Some(parse_cycles(&other["--cycles=".len()..])?);
            }
            "--cycle-time" => {
                build.run.cycle_time_ns = Some(parse_cycle_time(&next_value(
                    args,
                    &mut index,
                    "--cycle-time",
                )?)?);
            }
            other if other.starts_with("--cycle-time=") => {
                build.run.cycle_time_ns = Some(parse_cycle_time(&other["--cycle-time=".len()..])?);
            }
            "--io" => {
                build.run.io = Some(parse_io(&next_value(args, &mut index, "--io")?)?);
            }
            other if other.starts_with("--io=") => {
                build.run.io = Some(parse_io(&other["--io=".len()..])?);
            }
            "--io-file" => {
                build.run.io_file = Some(next_value(args, &mut index, "--io-file")?);
            }
            other if other.starts_with("--io-file=") => {
                build.run.io_file = Some(other["--io-file=".len()..].to_owned());
            }
            "--state-file" => {
                build.run.state_file = Some(next_value(args, &mut index, "--state-file")?);
            }
            other if other.starts_with("--state-file=") => {
                build.run.state_file = Some(other["--state-file=".len()..].to_owned());
            }
            "--reset-retain" => build.run.reset_retain = true,
            "--no-retain" => build.run.no_retain = true,
            "--mock-clock" => {
                build.run.mock_clock_ns = Some(parse_cycle_time(&next_value(
                    args,
                    &mut index,
                    "--mock-clock",
                )?)?);
            }
            other if other.starts_with("--mock-clock=") => {
                build.run.mock_clock_ns = Some(parse_cycle_time(&other["--mock-clock=".len()..])?);
            }
            "--rt" => build.run.rt = true,
            "--rt-priority" => {
                require_linux_rt_option("--rt-priority")?;
                build.run.rt_priority = Some(parse_rt_priority(&next_value(
                    args,
                    &mut index,
                    "--rt-priority",
                )?)?);
            }
            other if other.starts_with("--rt-priority=") => {
                require_linux_rt_option("--rt-priority")?;
                build.run.rt_priority = Some(parse_rt_priority(&other["--rt-priority=".len()..])?);
            }
            "--rt-cpu" => {
                require_linux_rt_option("--rt-cpu")?;
                build.run.rt_cpu = Some(parse_rt_cpu(&next_value(args, &mut index, "--rt-cpu")?)?);
            }
            other if other.starts_with("--rt-cpu=") => {
                require_linux_rt_option("--rt-cpu")?;
                build.run.rt_cpu = Some(parse_rt_cpu(&other["--rt-cpu=".len()..])?);
            }
            "--rt-metrics" => {
                build.run.rt_metrics = Some(parse_rt_metrics(&next_value(
                    args,
                    &mut index,
                    "--rt-metrics",
                )?)?);
            }
            other if other.starts_with("--rt-metrics=") => {
                build.run.rt_metrics = Some(parse_rt_metrics(&other["--rt-metrics=".len()..])?);
            }
            "--tree" if command == Command::Io => io.tree = true,
            "--flat" if command == Command::Io => io.flat = true,
            "--physical" if command == Command::Io => io.physical = true,
            "--ungrouped" if command == Command::Io => io.ungrouped = true,
            "--bound" if command == Command::Io => io.bound = true,
            "--unbound" if command == Command::Io => io.unbound = true,
            "--depth" if command == Command::Io => {
                io.depth = Some(
                    next_value(args, &mut index, "--depth")?
                        .parse::<usize>()
                        .ok()
                        .filter(|v| *v > 0)
                        .ok_or("expected positive --depth")?,
                )
            }
            "--backend" if command == Command::Io => {
                io.backend = Some(next_value(args, &mut index, "--backend")?)
            }
            "--device" if command == Command::Io => {
                io.device = Some(next_value(args, &mut index, "--device")?)
            }
            "--search" if command == Command::Io => {
                io.search = Some(next_value(args, &mut index, "--search")?)
            }
            "--direction" if command == Command::Io => {
                io.direction = Some(next_value(args, &mut index, "--direction")?)
            }
            "--pdos" if command == Command::Ethercat => {
                ethercat.pdos = parse_pdos(&next_value(args, &mut index, "--pdos")?)?;
            }
            other if command == Command::Ethercat && other.starts_with("--pdos=") => {
                ethercat.pdos = parse_pdos(&other["--pdos=".len()..])?;
            }
            "--esi-dir" if command == Command::Ethercat => {
                ethercat.esi_dir = Some(next_value(args, &mut index, "--esi-dir")?);
            }
            other if command == Command::Ethercat && other.starts_with("--esi-dir=") => {
                ethercat.esi_dir = Some(other["--esi-dir=".len()..].to_owned());
            }
            "--vendor" if command == Command::Ethercat => {
                ethercat.vendor = Some(parse_esi_identity(&next_value(
                    args, &mut index, "--vendor",
                )?)?);
            }
            other if command == Command::Ethercat && other.starts_with("--vendor=") => {
                ethercat.vendor = Some(parse_esi_identity(&other["--vendor=".len()..])?);
            }
            "--invisible" if command == Command::Ethercat => {
                ethercat.invisible = Some(next_value(args, &mut index, "--invisible")?.to_string());
            }
            other if command == Command::Ethercat && other.starts_with("--invisible=") => {
                ethercat.invisible = Some(other["--invisible=".len()..].to_owned());
            }
            "--product" if command == Command::Ethercat => {
                ethercat.product = Some(parse_esi_identity(&next_value(
                    args,
                    &mut index,
                    "--product",
                )?)?);
            }
            other if command == Command::Ethercat && other.starts_with("--product=") => {
                ethercat.product = Some(parse_esi_identity(&other["--product=".len()..])?);
            }
            "--revision" if command == Command::Ethercat => {
                ethercat.revision = Some(parse_esi_identity(&next_value(
                    args,
                    &mut index,
                    "--revision",
                )?)?);
            }
            other if command == Command::Ethercat && other.starts_with("--revision=") => {
                ethercat.revision = Some(parse_esi_identity(&other["--revision=".len()..])?);
            }
            "--topology" if command == Command::Ethercat => {
                ethercat.topology = Some(next_value(args, &mut index, "--topology")?);
            }
            other if command == Command::Ethercat && other.starts_with("--topology=") => {
                ethercat.topology = Some(other["--topology=".len()..].to_owned());
            }
            "--observed" if command == Command::Ethercat => {
                ethercat.observed = Some(next_value(args, &mut index, "--observed")?);
            }
            other if command == Command::Ethercat && other.starts_with("--observed=") => {
                ethercat.observed = Some(other["--observed=".len()..].to_owned());
            }
            "--session" if command == Command::Ethercat => {
                ethercat.session = Some(next_value(args, &mut index, "--session")?);
            }
            other if command == Command::Ethercat && other.starts_with("--session=") => {
                ethercat.session = Some(other["--session=".len()..].to_owned());
            }
            "--master" if command == Command::Ethercat => {
                ethercat.master = Some(parse_master(&next_value(args, &mut index, "--master")?)?);
            }
            other if command == Command::Ethercat && other.starts_with("--master=") => {
                ethercat.master = Some(parse_master(&other["--master=".len()..])?);
            }
            "--pin-serial" if command == Command::Ethercat => ethercat.pin_serial = true,
            "--pin-alias" if command == Command::Ethercat => ethercat.pin_alias = true,
            "--config" if command == Command::Ethercat => {
                ethercat.config = Some(next_value(args, &mut index, "--config")?);
            }
            other if command == Command::Ethercat && other.starts_with("--config=") => {
                ethercat.config = Some(other["--config=".len()..].to_owned());
            }
            "--observed-config" if command == Command::Ethercat => {
                ethercat.observed_config = Some(next_value(args, &mut index, "--observed-config")?);
            }
            other if command == Command::Ethercat && other.starts_with("--observed-config=") => {
                ethercat.observed_config = Some(other["--observed-config=".len()..].to_owned());
            }
            "--profile" if command == Command::Ethercat => {
                ethercat.profile = Some(next_value(args, &mut index, "--profile")?);
            }
            other if command == Command::Ethercat && other.starts_with("--profile=") => {
                ethercat.profile = Some(other["--profile=".len()..].to_owned());
            }
            "--object" if command == Command::Ethercat => {
                let text = next_value(args, &mut index, "--object")?;
                ethercat.targets.push(parse_capture_target(&text)?);
            }
            other if command == Command::Ethercat && other.starts_with("--object=") => {
                ethercat
                    .targets
                    .push(parse_capture_target(&other["--object=".len()..])?);
            }
            "--out" if command == Command::Ethercat => {
                ethercat.out = Some(next_value(args, &mut index, "--out")?);
            }
            other if command == Command::Ethercat && other.starts_with("--out=") => {
                ethercat.out = Some(other["--out=".len()..].to_owned());
            }
            "--type" if command == Command::Ethercat => {
                ethercat.value_type = Some(next_value(args, &mut index, "--type")?);
            }
            other if command == Command::Ethercat && other.starts_with("--type=") => {
                ethercat.value_type = Some(other["--type=".len()..].to_owned());
            }
            "--state" if command == Command::Ethercat => {
                ethercat.state = Some(next_value(args, &mut index, "--state")?);
            }
            other if command == Command::Ethercat && other.starts_with("--state=") => {
                ethercat.state = Some(other["--state=".len()..].to_owned());
            }
            "--verify" if command == Command::Ethercat => {
                ethercat.verify = Some(next_value(args, &mut index, "--verify")?);
            }
            other if command == Command::Ethercat && other.starts_with("--verify=") => {
                ethercat.verify = Some(other["--verify=".len()..].to_owned());
            }
            "--timeout-ms" if command == Command::Ethercat => {
                ethercat.timeout_ms = Some(parse_timeout_ms(&next_value(
                    args,
                    &mut index,
                    "--timeout-ms",
                )?)?);
            }
            other if command == Command::Ethercat && other.starts_with("--timeout-ms=") => {
                ethercat.timeout_ms = Some(parse_timeout_ms(&other["--timeout-ms=".len()..])?);
            }
            "--width" if command == Command::Ethercat => {
                ethercat.width = Some(parse_startup_width(&next_value(
                    args, &mut index, "--width",
                )?)?);
            }
            other if command == Command::Ethercat && other.starts_with("--width=") => {
                ethercat.width = Some(parse_startup_width(&other["--width=".len()..])?);
            }
            "--bound-channel" if command == Command::Ethercat => {
                ethercat
                    .bound_channels
                    .push(next_value(args, &mut index, "--bound-channel")?);
            }
            other if command == Command::Ethercat && other.starts_with("--bound-channel=") => {
                ethercat
                    .bound_channels
                    .push(other["--bound-channel=".len()..].to_owned());
            }
            "--cycle-ns" if command == Command::Ethercat => {
                ethercat.cycle_ns = Some(parse_cycle_ns(&next_value(
                    args,
                    &mut index,
                    "--cycle-ns",
                )?)?);
            }
            other if command == Command::Ethercat && other.starts_with("--cycle-ns=") => {
                ethercat.cycle_ns = Some(parse_cycle_ns(&other["--cycle-ns=".len()..])?);
            }
            other
                if other.starts_with('-')
                    && other != "-"
                    && !(command == Command::Ethercat && is_negative_literal(other)) =>
            {
                return Err(format!("unknown option `{other}`"));
            }
            other => paths.push(other.to_owned()),
        }
        index += 1;
    }

    build.relaxed = relaxed;
    validate(
        command,
        &paths,
        manifest.as_deref(),
        locked,
        relaxed,
        ast,
        watch,
        watch_timeout_ns,
        dry_run,
        &online,
        fmt_check,
        clean_test,
        &build,
        &test,
        format,
        &debug,
        &hir_dump,
    )?;
    if diagnostic_paths_explicit
        && !matches!(
            command,
            Command::Check | Command::Build | Command::Run | Command::Test
        )
    {
        return Err(
            "`--diagnostic-paths` is only valid with `stc check`, `stc build`, `stc run`, or \
             `stc test`"
                .into(),
        );
    }
    for spec in &debug.breaks {
        parse_break_spec(spec)?;
    }
    if command == Command::Debug && debug.batch.is_some() {
        // The batch file is a client-side automation format; its output is
        // always one JSON object per line (CLI-and-Manifest §1.7).
        format = Format::Json;
    }

    let ethercat = finish_ethercat(command, ethercat, &paths)?;
    if command == Command::Io {
        io.action = Some(finish_io(&paths, &io)?);
    }

    Ok(Some(Invocation {
        command,
        paths,
        format,
        diagnostic_paths,
        color,
        quiet,
        verbosity,
        relaxed,
        ast,
        manifest,
        locked,
        lints,
        watch,
        watch_timeout_ns,
        dry_run,
        online,
        serve: ServeOptions::default(),
        remote: RemoteOptions::default(),
        fmt_check,
        clean_test,
        build,
        test,
        debug,
        lean_with_hir,
        lean_roots,
        hir_dump,
        ethercat,
        io,
    }))
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct IoOptions {
    pub action: Option<IoAction>,
    pub tree: bool,
    pub flat: bool,
    pub physical: bool,
    pub ungrouped: bool,
    pub bound: bool,
    pub unbound: bool,
    pub depth: Option<usize>,
    pub backend: Option<String>,
    pub device: Option<String>,
    pub search: Option<String>,
    pub direction: Option<String>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IoAction {
    List,
    Variables,
    Bindings,
    Bind,
    Unbind,
    Validate,
    Create,
    Add,
    Remove,
    Move,
    Delete,
}

fn finish_io(paths: &[String], io: &IoOptions) -> Result<IoAction, String> {
    let words = paths.iter().map(String::as_str).collect::<Vec<_>>();
    let action = match words.as_slice() {
        ["list"] | ["list", _] => IoAction::List,
        ["variables"] | ["variables", _] => IoAction::Variables,
        ["bindings"] | ["bindings", _] => IoAction::Bindings,
        ["bind", _, _] => IoAction::Bind,
        ["unbind", _] | ["unbind", _, _] => IoAction::Unbind,
        ["validate"] => IoAction::Validate,
        ["group", "create", _] => IoAction::Create,
        ["group", "delete", _] => IoAction::Delete,
        ["group", "move", _, _] => IoAction::Move,
        ["group", "add", _, _, ..] => IoAction::Add,
        ["group", "remove", _, _, ..] => IoAction::Remove,
        _ => return Err("invalid I/O command or arguments, see `stc io --help`".into()),
    };
    if action == IoAction::Bindings
        && (io.flat || io.physical || io.tree || io.depth.is_some() || io.bound || io.unbound)
    {
        return Err("bindings displays one row per connection; use --device, --backend, --search, --direction or --ungrouped".into());
    }
    if !matches!(
        action,
        IoAction::List | IoAction::Variables | IoAction::Bindings
    ) && io != &IoOptions::default()
    {
        return Err("list options require `stc io list` or `stc io variables`".into());
    }
    if io.flat && (io.tree || io.depth.is_some() || io.physical)
        || io.bound && io.unbound
        || io.physical && words.len() > 1
    {
        return Err("incompatible I/O list options or group path".into());
    }
    if !matches!(
        io.direction.as_deref(),
        None | Some("input" | "output" | "inout")
    ) {
        return Err("expected input, output or inout".into());
    }
    Ok(action)
}

/// Validates the `stc ethercat` action and its options.
fn finish_ethercat(
    command: Command,
    mut ethercat: EthercatOptions,
    paths: &[String],
) -> Result<EthercatOptions, String> {
    if command != Command::Ethercat {
        return Ok(ethercat);
    }
    let (family, action, rest) = match paths {
        [family, action, rest @ ..] => (family.as_str(), action.as_str(), rest),
        _ => return Err(ethercat_usage()),
    };
    if family == "config" && action == "init" {
        ethercat
            .config
            .get_or_insert_with(|| "ethercat/engineering.json".into());
        if ethercat.topology.is_some() {
            require_esi_dir(&ethercat)?;
            if ethercat.master.is_some() {
                return Err("a captured topology already specifies the master".into());
            }
        }
    }
    let product = || -> Result<Product, String> {
        require_esi_dir(&ethercat)?;
        Ok(Product {
            vendor: ethercat.vendor.ok_or("supply --vendor <id>")?,
            product: ethercat.product.ok_or("supply --product <id>")?,
            revision: ethercat.revision,
            pdos: ethercat.pdos.clone(),
        })
    };
    ethercat.action = Some(match (family, action, rest) {
        ("driver", "status", []) => EthercatAction::DriverStatus,
        ("driver", "install", []) => EthercatAction::DriverInstall(None),
        ("driver", "install", [path]) => EthercatAction::DriverInstall(Some(path.clone())),
        ("config", "init", []) => EthercatAction::ConfigInit,
        ("config", "add", [name]) => {
            if let Some(ty) = &ethercat.invisible {
                require_esi_dir(&ethercat)?;
                if ty.is_empty() || ethercat.product.is_some() || !ethercat.pdos.is_empty() {
                    return Err("use --invisible <type> without --product or --pdos".into());
                }
                EthercatAction::ConfigEdit(Edit::AddInvisible(
                    name.clone(),
                    ethercat.vendor.ok_or("supply --vendor <id>")?,
                    ty.clone(),
                    ethercat.revision,
                ))
            } else {
                EthercatAction::ConfigEdit(Edit::Add(name.clone(), product()?))
            }
        }
        ("config", "replace", [pos]) => {
            EthercatAction::ConfigEdit(Edit::Replace(parse_position(pos)?, product()?))
        }
        ("config", "edit", [pos, name]) => {
            EthercatAction::ConfigEdit(Edit::Rename(parse_position(pos)?, name.clone()))
        }
        ("config", "pin", [pos, serial, alias]) => EthercatAction::ConfigEdit(Edit::Pin(
            parse_position(pos)?,
            if serial == "none" {
                None
            } else {
                Some(parse_esi_identity(serial)?)
            },
            if alias == "none" {
                None
            } else {
                Some(parse_object_index(alias)?)
            },
        )),
        ("config", "remove", [pos]) => {
            EthercatAction::ConfigEdit(Edit::Remove(parse_position(pos)?))
        }
        ("config", "move", [from, to]) => {
            EthercatAction::ConfigEdit(Edit::Move(parse_position(from)?, parse_position(to)?))
        }
        ("config", "clone-mode", [pos, name]) => {
            EthercatAction::ConfigEdit(Edit::CloneMode(parse_position(pos)?, name.clone()))
        }
        ("config", "select", [pos, name]) => {
            EthercatAction::ConfigEdit(Edit::Select(parse_position(pos)?, name.clone()))
        }
        ("config", "pdos", [pos, indices]) => {
            require_esi_dir(&ethercat)?;
            EthercatAction::ConfigEdit(Edit::Pdos(
                parse_position(pos)?,
                if indices == "all" {
                    vec![]
                } else {
                    parse_pdos(indices)?
                },
            ))
        }
        ("config", "expose", [pos, style, tail @ ..]) => {
            let exposure = match (style.as_str(), tail) {
                ("entries", []) => Exposure::Entries,
                ("bits", []) => Exposure::Bits(None),
                ("bits", [limit]) => Exposure::Bits(Some(positive(limit)?)),
                ("none", []) => Exposure::None,
                _ => return Err("choose entries, bits [count], or none".into()),
            };
            EthercatAction::ConfigEdit(Edit::Expose(parse_position(pos)?, exposure))
        }
        ("config", "channel", [pos, name, direction, pdo, index, sub, bit, width]) => {
            let direction = match direction.as_str() {
                "input" => PdoDirection::Tx,
                "output" => PdoDirection::Rx,
                _ => return Err("direction must be input or output".into()),
            };
            EthercatAction::ConfigEdit(Edit::Channel(
                parse_position(pos)?,
                ChannelExposure {
                    name: name.clone(),
                    direction,
                    pdo: parse_object_index(pdo)?,
                    entry: EntryKey::new(parse_object_index(index)?, parse_subindex(sub)?),
                    bit: bit
                        .parse()
                        .map_err(|_| "expected a non-negative start bit")?,
                    width: positive(width)?,
                },
            ))
        }
        ("config", "hide", [pos, name]) => {
            EthercatAction::ConfigEdit(Edit::Hide(parse_position(pos)?, name.clone()))
        }
        ("esi", "list", []) => {
            require_esi_dir(&ethercat)?;
            EthercatAction::List
        }
        ("esi", "search", [query]) if !query.trim().is_empty() => {
            require_esi_dir(&ethercat)?;
            EthercatAction::Search {
                query: query.clone(),
            }
        }
        ("esi", "inspect", [source]) => {
            if ethercat.vendor.is_some()
                || ethercat.product.is_some()
                || ethercat.revision.is_some()
            {
                return Err(
                    "`stc ethercat esi inspect <file>` does not accept `--vendor`, `--product`, \
                     or `--revision`"
                        .into(),
                );
            }
            EthercatAction::InspectSource {
                source: source.clone(),
            }
        }
        ("esi", "inspect", []) => {
            if ethercat.vendor.is_none() || ethercat.product.is_none() {
                return Err(
                    "`stc ethercat esi inspect` needs a source file or `--vendor <id> \
                     --product <id>`"
                        .into(),
                );
            }
            require_esi_dir(&ethercat)?;
            EthercatAction::InspectIdentity
        }
        ("topology", "show", []) => {
            require_topology(&ethercat)?;
            EthercatAction::TopologyShow
        }
        ("topology", "scan", []) => EthercatAction::TopologyScan,
        ("topology", "diff", []) => {
            require_topology(&ethercat)?;
            EthercatAction::TopologyDiff
        }
        ("topology", "capture", [output]) if !output.trim().is_empty() => {
            EthercatAction::TopologyCapture {
                output: output.clone(),
            }
        }
        ("slave", "inspect", [position]) => EthercatAction::SlaveInspect {
            position: parse_position(position)?,
        },
        ("slave", "pdos", [position]) => EthercatAction::SlavePdos {
            position: parse_position(position)?,
        },
        ("sdo", "list", [position]) => {
            require_config(&ethercat)?;
            EthercatAction::SdoList {
                position: parse_position(position)?,
            }
        }
        ("sdo", "inspect", [position, index]) => {
            require_config(&ethercat)?;
            EthercatAction::SdoInspect {
                position: parse_position(position)?,
                index: parse_object_index(index)?,
                subindex: 0,
            }
        }
        ("sdo", "inspect", [position, index, subindex]) => {
            require_config(&ethercat)?;
            EthercatAction::SdoInspect {
                position: parse_position(position)?,
                index: parse_object_index(index)?,
                subindex: parse_subindex(subindex)?,
            }
        }
        ("sdo", "read", [position, index]) => {
            require_config(&ethercat)?;
            EthercatAction::SdoRead {
                position: parse_position(position)?,
                index: parse_object_index(index)?,
                subindex: 0,
            }
        }
        ("sdo", "read", [position, index, subindex]) => {
            require_config(&ethercat)?;
            EthercatAction::SdoRead {
                position: parse_position(position)?,
                index: parse_object_index(index)?,
                subindex: parse_subindex(subindex)?,
            }
        }
        ("sdo", "write", [position, index, value]) => {
            require_config(&ethercat)?;
            EthercatAction::SdoWrite {
                position: parse_position(position)?,
                index: parse_object_index(index)?,
                subindex: 0,
                value: value.clone(),
            }
        }
        ("sdo", "write", [position, index, subindex, value]) => {
            require_config(&ethercat)?;
            EthercatAction::SdoWrite {
                position: parse_position(position)?,
                index: parse_object_index(index)?,
                subindex: parse_subindex(subindex)?,
                value: value.clone(),
            }
        }
        ("config", "show", []) => {
            require_config(&ethercat)?;
            EthercatAction::ConfigShow
        }
        ("config", "validate", []) => {
            require_config(&ethercat)?;
            EthercatAction::ConfigValidate
        }
        ("config", "diff", []) => {
            require_config(&ethercat)?;
            require_observed_config(&ethercat)?;
            EthercatAction::ConfigDiff
        }
        ("config", "capture", [output]) if !output.trim().is_empty() => {
            require_config(&ethercat)?;
            require_observed_config(&ethercat)?;
            if ethercat.targets.is_empty() {
                return Err(
                    "`stc ethercat config capture` needs at least one `--object \
                     <position:index:subindex>`"
                        .into(),
                );
            }
            EthercatAction::ConfigCapture {
                output: output.clone(),
            }
        }
        ("config", "save", []) => {
            require_config(&ethercat)?;
            EthercatAction::ConfigSave
        }
        ("config", "project", []) => {
            require_config(&ethercat)?;
            EthercatAction::ConfigProject
        }
        ("sdo", "save-startup", [position, index, value]) => {
            require_config(&ethercat)?;
            EthercatAction::SdoSaveStartup {
                position: parse_position(position)?,
                index: parse_object_index(index)?,
                subindex: 0,
                value: value.clone(),
            }
        }
        ("sdo", "save-startup", [position, index, subindex, value]) => {
            require_config(&ethercat)?;
            EthercatAction::SdoSaveStartup {
                position: parse_position(position)?,
                index: parse_object_index(index)?,
                subindex: parse_subindex(subindex)?,
                value: value.clone(),
            }
        }
        ("setup", "enter", []) => EthercatAction::SetupEnter,
        ("setup", "leave", []) => EthercatAction::SetupLeave,
        ("setup", "status", []) => EthercatAction::SetupStatus,
        _ => return Err(ethercat_usage()),
    });
    validate_ethercat_options(&ethercat)?;
    Ok(ethercat)
}

fn validate_ethercat_options(ethercat: &EthercatOptions) -> Result<(), String> {
    let action = ethercat.action.as_ref().expect("action is set");
    if matches!(action, EthercatAction::ConfigEdit(_)) {
        require_config(ethercat)?;
    }
    if ethercat.invisible.is_some()
        && !matches!(action, EthercatAction::ConfigEdit(Edit::AddInvisible(..)))
    {
        return Err("--invisible requires config add".into());
    }
    let product = matches!(
        action,
        EthercatAction::ConfigEdit(Edit::Add(..) | Edit::Replace(..) | Edit::AddInvisible(..))
    );
    if !product && !ethercat.pdos.is_empty() {
        return Err("--pdos needs config add or config replace".into());
    }
    if !product
        && !matches!(action, EthercatAction::InspectIdentity)
        && (ethercat.vendor.is_some() || ethercat.product.is_some() || ethercat.revision.is_some())
    {
        return Err("identity options require esi inspect, config add or config replace".into());
    }
    let esi = matches!(
        action,
        EthercatAction::List
            | EthercatAction::Search { .. }
            | EthercatAction::InspectSource { .. }
            | EthercatAction::InspectIdentity
    );
    let topology = matches!(
        action,
        EthercatAction::ConfigInit
            | EthercatAction::TopologyShow
            | EthercatAction::TopologyDiff
            | EthercatAction::TopologyCapture { .. }
            | EthercatAction::SlaveInspect { .. }
    );
    let observed = matches!(
        action,
        EthercatAction::TopologyDiff
            | EthercatAction::TopologyCapture { .. }
            | EthercatAction::SlaveInspect { .. }
    );
    if ethercat.topology.is_some() && !topology {
        return Err(
            "`--topology` is only valid with `topology show`, `topology diff`, \
             `topology capture`, or `slave inspect`"
                .into(),
        );
    }
    if ethercat.observed.is_some() && !observed {
        return Err(
            "`--observed` is only valid with `topology diff`, `topology capture`, \
             or `slave inspect`"
                .into(),
        );
    }
    if (ethercat.pin_serial || ethercat.pin_alias)
        && !matches!(action, EthercatAction::TopologyCapture { .. })
    {
        return Err(
            "`--pin-serial` and `--pin-alias` are only valid with `topology capture`".into(),
        );
    }
    if ethercat.master.is_some()
        && !matches!(
            action,
            EthercatAction::SetupEnter | EthercatAction::ConfigInit
        )
    {
        return Err("`--master` is only valid with `setup enter` or empty `config init`".into());
    }
    if ethercat.session.is_some() && esi {
        return Err("`--session` is not valid with `stc ethercat esi`".into());
    }
    if ethercat.config.is_some()
        && !matches!(
            action,
            EthercatAction::ConfigInit
                | EthercatAction::ConfigEdit(_)
                | EthercatAction::ConfigShow
                | EthercatAction::ConfigValidate
                | EthercatAction::ConfigDiff
                | EthercatAction::ConfigCapture { .. }
                | EthercatAction::ConfigSave
                | EthercatAction::ConfigProject
                | EthercatAction::SdoList { .. }
                | EthercatAction::SdoInspect { .. }
                | EthercatAction::SdoRead { .. }
                | EthercatAction::SdoWrite { .. }
                | EthercatAction::SdoSaveStartup { .. }
        )
    {
        return Err(
            "`--config` is only valid with `config show|validate|diff|capture|save|project` or \
             `sdo`"
                .into(),
        );
    }
    if ethercat.observed_config.is_some()
        && !matches!(
            action,
            EthercatAction::ConfigDiff | EthercatAction::ConfigCapture { .. }
        )
    {
        return Err(
            "`--observed-config` is only valid with `config diff` or `config capture`".into(),
        );
    }
    if ethercat.profile.is_some() && !matches!(action, EthercatAction::ConfigValidate) {
        return Err("`--profile` is only valid with `config validate`".into());
    }
    if !ethercat.targets.is_empty() && !matches!(action, EthercatAction::ConfigCapture { .. }) {
        return Err("`--object` is only valid with `config capture`".into());
    }
    if ethercat.out.is_some() && !matches!(action, EthercatAction::ConfigProject) {
        return Err("`--out` is only valid with `config project`".into());
    }
    if (ethercat.value_type.is_some()
        || ethercat.state.is_some()
        || ethercat.verify.is_some()
        || ethercat.timeout_ms.is_some()
        || ethercat.width.is_some())
        && !matches!(action, EthercatAction::SdoSaveStartup { .. })
    {
        return Err(
            "`--type`, `--width`, `--state`, `--verify` and `--timeout-ms` are only valid with \
             `sdo save-startup`"
                .into(),
        );
    }
    if let Some(value_type) = ethercat.value_type.as_deref()
        && !matches!(
            value_type,
            "bool" | "unsigned" | "signed" | "f32" | "f64" | "string" | "bytes"
        )
    {
        return Err(format!(
            "`{value_type}` is not a startup value type; use `bool`, `unsigned`, `signed`, `f32`, \
             `f64`, `string` or `bytes`"
        ));
    }
    if let Some(state) = ethercat.state.as_deref()
        && !matches!(state, "preop" | "safeop")
    {
        return Err(format!(
            "`{state}` is not a startup state; use `preop` or `safeop`"
        ));
    }
    if let Some(verify) = ethercat.verify.as_deref()
        && !matches!(verify, "none" | "best-effort" | "required")
    {
        return Err(format!(
            "`{verify}` is not a verification policy; use `none`, `best-effort` or `required`"
        ));
    }
    if (!ethercat.bound_channels.is_empty() || ethercat.cycle_ns.is_some())
        && !matches!(action, EthercatAction::ConfigValidate)
    {
        return Err(
            "`--bound-channel` and `--cycle-ns` are only valid with `config validate`".into(),
        );
    }
    for channel in &ethercat.bound_channels {
        let Some((device, name)) = channel.split_once(':') else {
            return Err(format!(
                "`{channel}` is not a bound channel; use `<device>:<channel>`"
            ));
        };
        if device.trim().is_empty() || name.trim().is_empty() {
            return Err(format!(
                "`{channel}` is not a bound channel; use `<device>:<channel>`"
            ));
        }
    }
    Ok(())
}

fn parse_pdos(text: &str) -> Result<Vec<u16>, String> {
    text.split(',').map(parse_object_index).collect()
}

fn positive(text: &str) -> Result<u32, String> {
    text.parse::<u32>()
        .ok()
        .filter(|v| *v > 0)
        .ok_or_else(|| format!("expected a positive number, got {text}"))
}

fn require_config(ethercat: &EthercatOptions) -> Result<(), String> {
    if ethercat.config.is_none() {
        return Err("`stc ethercat config` needs `--config <file>`".into());
    }
    Ok(())
}

fn require_observed_config(ethercat: &EthercatOptions) -> Result<(), String> {
    if ethercat.observed_config.is_none() {
        return Err("`stc ethercat config` needs `--observed-config <file>`".into());
    }
    Ok(())
}

fn parse_capture_target(text: &str) -> Result<(u16, u16, u8), String> {
    let parts: Vec<&str> = text.split(':').collect();
    let [position, index, subindex] = parts.as_slice() else {
        return Err(format!(
            "`{text}` is not a capture target; use `<position>:<index>:<subindex>`"
        ));
    };
    Ok((
        parse_position(position)?,
        parse_object_index(index)?,
        parse_subindex(subindex)?,
    ))
}

fn parse_startup_width(text: &str) -> Result<u16, String> {
    match text {
        "8" => Ok(8),
        "16" => Ok(16),
        "32" => Ok(32),
        _ => Err(format!("`--width` must be `8`, `16` or `32`, not `{text}`")),
    }
}

fn parse_timeout_ms(text: &str) -> Result<u32, String> {
    match text.parse::<u32>() {
        Ok(value) if (1..=600_000).contains(&value) => Ok(value),
        _ => Err(format!(
            "`{text}` is not a startup timeout; use milliseconds in 1..=600000"
        )),
    }
}

fn require_esi_dir(ethercat: &EthercatOptions) -> Result<(), String> {
    if ethercat.esi_dir.is_none() {
        return Err("`stc ethercat esi` needs `--esi-dir <dir>`".into());
    }
    Ok(())
}

fn require_topology(ethercat: &EthercatOptions) -> Result<(), String> {
    if ethercat.topology.is_none() {
        return Err("`stc ethercat topology` needs `--topology <file>`".into());
    }
    Ok(())
}

fn ethercat_usage() -> String {
    "missing or invalid EtherCAT command or arguments".into()
}
fn parse_esi_identity(text: &str) -> Result<u32, String> {
    stc_runtime::ethercat::esi::catalog::parse_identity(text)
        .ok_or_else(|| format!("`{text}` is not a numeric identity; use `#x00000002` or `2`"))
}

fn parse_position(text: &str) -> Result<u16, String> {
    text.parse::<u16>()
        .map_err(|_| format!("`{text}` is not a slave position; use a number in 0..=65535"))
}

fn parse_object_index(text: &str) -> Result<u16, String> {
    u16::try_from(parse_esi_identity(text)?).map_err(|_| {
        format!("`{text}` is not an object index; use `0x1018`, `#x1018` or a number in 0..=65535")
    })
}

fn parse_subindex(text: &str) -> Result<u8, String> {
    u8::try_from(parse_esi_identity(text)?)
        .map_err(|_| format!("`{text}` is not an object subindex; use a number in 0..=255"))
}

/// Whether a dash-prefixed argument is a negative number rather than an option.
///
/// Every option is spelled `--long`, so a single leading dash would otherwise be
/// rejected as an unknown option. SDO commissioning has to write negative values
/// (`sdo write 0 0x2000 1 -3`), so a signed literal is treated as a positional
/// value for `stc ethercat`.
fn is_negative_literal(text: &str) -> bool {
    let Some(rest) = text.strip_prefix('-') else {
        return false;
    };
    if rest.is_empty() || rest.starts_with('-') {
        return false;
    }
    let rest = rest
        .strip_prefix("0x")
        .or_else(|| rest.strip_prefix("0X"))
        .or_else(|| rest.strip_prefix("#x"));
    match rest {
        Some(digits) => !digits.is_empty() && digits.chars().all(|c| c.is_ascii_hexdigit()),
        None => text.parse::<f64>().is_ok(),
    }
}

fn parse_master(text: &str) -> Result<u16, String> {
    u16::try_from(parse_esi_identity(text)?)
        .map_err(|_| format!("`{text}` is not a master index in 0..=65535"))
}

fn parse_cycle_ns(text: &str) -> Result<u64, String> {
    match text.parse::<u64>() {
        Ok(value) if value > 0 => Ok(value),
        _ => Err(format!(
            "`{text}` is not a runtime cycle in nanoseconds; use a positive integer"
        )),
    }
}

/// Parses the options `stc lsp` accepts.
///
/// The language server owns standard input and output, so it takes no
/// diagnostic, build, or formatting options. `--manifest-path` is the only
/// accepted argument.
fn parse_lsp(args: &[String], mut index: usize) -> Result<Option<Invocation>, String> {
    let mut manifest = None;
    while index < args.len() {
        let argument = args[index].as_str();
        match argument {
            "--help" | "-h" => {
                help::show(args)?;
                return Ok(None);
            }
            "--version" | "-V" => {
                println!("stc {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "--manifest-path" => {
                manifest = Some(next_value(args, &mut index, "--manifest-path")?);
            }
            other if other.starts_with("--manifest-path=") => {
                manifest = Some(other["--manifest-path=".len()..].to_owned());
            }
            other => {
                return Err(format!(
                    "`stc lsp` only accepts `--manifest-path <path>`, found `{other}`"
                ));
            }
        }
        index += 1;
    }
    Ok(Some(Invocation {
        command: Command::Lsp,
        paths: Vec::new(),
        format: Format::Human,
        diagnostic_paths: DiagnosticPaths::Package,
        color: ColorChoice::Auto,
        quiet: false,
        verbosity: 0,
        relaxed: false,
        ast: false,
        manifest,
        locked: false,
        lints: LintOverrides::default(),
        watch: false,
        watch_timeout_ns: None,
        dry_run: false,
        online: OnlineOptions::default(),
        serve: ServeOptions::default(),
        remote: RemoteOptions::default(),
        fmt_check: false,
        clean_test: false,
        build: Request::default(),
        test: TestOptions::default(),
        debug: DebugOptions::default(),
        lean_with_hir: false,
        lean_roots: Vec::new(),
        hir_dump: HirDumpOptions::default(),
        ethercat: EthercatOptions::default(),
        io: IoOptions::default(),
    }))
}

/// Parses the options `stc dap` accepts.
///
/// The debug adapter owns standard input and output, so it takes no
/// diagnostic, build, or formatting options. `--manifest-path` is the only
/// accepted argument; launch/attach settings arrive as DAP messages.
fn parse_dap(args: &[String], mut index: usize) -> Result<Option<Invocation>, String> {
    let mut manifest = None;
    while index < args.len() {
        let argument = args[index].as_str();
        match argument {
            "--help" | "-h" => {
                help::show(args)?;
                return Ok(None);
            }
            "--version" | "-V" => {
                println!("stc {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "--manifest-path" => {
                manifest = Some(next_value(args, &mut index, "--manifest-path")?);
            }
            other if other.starts_with("--manifest-path=") => {
                manifest = Some(other["--manifest-path=".len()..].to_owned());
            }
            other => {
                return Err(format!(
                    "`stc dap` only accepts `--manifest-path <path>`, found `{other}`"
                ));
            }
        }
        index += 1;
    }
    Ok(Some(Invocation {
        command: Command::Dap,
        paths: Vec::new(),
        format: Format::Human,
        diagnostic_paths: DiagnosticPaths::Package,
        color: ColorChoice::Auto,
        quiet: false,
        verbosity: 0,
        relaxed: false,
        ast: false,
        manifest,
        locked: false,
        lints: LintOverrides::default(),
        watch: false,
        watch_timeout_ns: None,
        dry_run: false,
        online: OnlineOptions::default(),
        serve: ServeOptions::default(),
        remote: RemoteOptions::default(),
        fmt_check: false,
        clean_test: false,
        build: Request::default(),
        test: TestOptions::default(),
        debug: DebugOptions::default(),
        lean_with_hir: false,
        lean_roots: Vec::new(),
        hir_dump: HirDumpOptions::default(),
        ethercat: EthercatOptions::default(),
        io: IoOptions::default(),
    }))
}

/// Parses `stc remote`.
///
/// The only action is `status`: it reports whether the remote serve matches
/// the local source graph and whether an online change is compatible. The
/// extension uses it before offering the attach-time deployment choice.
fn parse_remote(args: &[String], mut index: usize) -> Result<Option<Invocation>, String> {
    let mut remote = RemoteOptions::default();
    if let Some(action) = args.get(index)
        && action == "status"
    {
        remote.action = RemoteAction::Status;
        index += 1;
    }
    let mut format = Format::Human;
    let mut color = ColorChoice::Auto;
    let mut quiet = false;
    let mut verbosity = 0_u8;
    let mut manifest = None;
    while index < args.len() {
        let argument = args[index].as_str();
        match argument {
            "--help" | "-h" => {
                help::show(args)?;
                return Ok(None);
            }
            "--version" | "-V" => {
                println!("stc {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "--remote" => remote.remote = Some(next_value(args, &mut index, "--remote")?),
            other if other.starts_with("--remote=") => {
                remote.remote = Some(other["--remote=".len()..].to_owned());
            }
            "--remote-dir" => {
                remote.remote_dir = Some(next_value(args, &mut index, "--remote-dir")?);
            }
            other if other.starts_with("--remote-dir=") => {
                remote.remote_dir = Some(other["--remote-dir=".len()..].to_owned());
            }
            "--remote-stc" => {
                remote.remote_stc = Some(next_value(args, &mut index, "--remote-stc")?);
            }
            other if other.starts_with("--remote-stc=") => {
                remote.remote_stc = Some(other["--remote-stc=".len()..].to_owned());
            }
            "--remote-deploy" => {
                remote.remote_deploy = Some(next_value(args, &mut index, "--remote-deploy")?);
            }
            other if other.starts_with("--remote-deploy=") => {
                remote.remote_deploy = Some(other["--remote-deploy=".len()..].to_owned());
            }
            "--remote-session" => {
                remote.remote_session = Some(next_value(args, &mut index, "--remote-session")?);
            }
            other if other.starts_with("--remote-session=") => {
                remote.remote_session = Some(other["--remote-session=".len()..].to_owned());
            }
            "--manifest-path" => {
                manifest = Some(next_value(args, &mut index, "--manifest-path")?);
            }
            other if other.starts_with("--manifest-path=") => {
                manifest = Some(other["--manifest-path=".len()..].to_owned());
            }
            "--message-format" => {
                format = parse_format(&next_value(args, &mut index, "--message-format")?)?;
            }
            other if other.starts_with("--message-format=") => {
                format = parse_format(&other["--message-format=".len()..])?;
            }
            "--color" => color = ColorChoice::parse(&next_value(args, &mut index, "--color")?)?,
            other if other.starts_with("--color=") => {
                color = ColorChoice::parse(&other["--color=".len()..])?;
            }
            "-q" | "--quiet" => quiet = true,
            "-v" | "--verbose" => verbosity = verbosity.max(1),
            "-vv" => verbosity = 2,
            other => return Err(format!("`stc remote` does not accept `{other}`")),
        }
        index += 1;
    }
    if remote.remote.is_none() {
        return Err("`stc remote status` requires `--remote <user@host>`".into());
    }
    if format == Format::Short {
        return Err("`stc remote` supports `--message-format human` or `json`".into());
    }
    Ok(Some(Invocation {
        command: Command::Remote,
        paths: Vec::new(),
        format,
        diagnostic_paths: DiagnosticPaths::Package,
        color,
        quiet,
        verbosity,
        relaxed: false,
        ast: false,
        manifest,
        locked: false,
        lints: LintOverrides::default(),
        watch: false,
        watch_timeout_ns: None,
        dry_run: false,
        online: OnlineOptions::default(),
        serve: ServeOptions::default(),
        remote,
        fmt_check: false,
        clean_test: false,
        build: Request::default(),
        test: TestOptions::default(),
        debug: DebugOptions::default(),
        lean_with_hir: false,
        lean_roots: Vec::new(),
        hir_dump: HirDumpOptions::default(),
        ethercat: EthercatOptions::default(),
        io: IoOptions::default(),
    }))
}
/// Parses the `stc serve` command and its actions.
///
/// `stc serve` is the remote-host runtime entry point. Its start action accepts
/// the project build/run surface; `status`, `deploy`, `release`, and `stop`
/// accept only the session/control/output options.
fn parse_serve(args: &[String], mut index: usize) -> Result<Option<Invocation>, String> {
    let mut serve = ServeOptions::default();
    if let Some(action) = args.get(index) {
        match action.as_str() {
            "start" => {
                serve.action = ServeAction::Start;
                index += 1;
            }
            "status" => {
                serve.action = ServeAction::Status;
                index += 1;
            }
            "deploy" => {
                serve.action = ServeAction::Deploy;
                index += 1;
            }
            "release" => {
                serve.action = ServeAction::Release;
                index += 1;
            }
            "stop" => {
                serve.action = ServeAction::Stop;
                index += 1;
            }
            _ => {}
        }
    }

    let mut format = Format::Human;
    let mut diagnostic_paths = DiagnosticPaths::Package;
    let mut color = ColorChoice::Auto;
    let mut quiet = false;
    let mut verbosity = 0_u8;
    let mut manifest = None;
    let mut locked = false;
    let mut build = Request::default();
    let mut debug = DebugOptions::default();
    let mut operation_option = false;

    while index < args.len() {
        let argument = args[index].as_str();
        match argument {
            "--help" | "-h" => {
                help::show(args)?;
                return Ok(None);
            }
            "--version" | "-V" => {
                println!("stc {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "--manifest-path" => {
                manifest = Some(next_value(args, &mut index, "--manifest-path")?);
                operation_option = true;
            }
            other if other.starts_with("--manifest-path=") => {
                manifest = Some(other["--manifest-path=".len()..].to_owned());
                operation_option = true;
            }
            "--locked" => {
                locked = true;
                operation_option = true;
            }
            "--debug" => {
                select_build_mode(&mut build, BuildMode::Debug)?;
                operation_option = true;
            }
            "--release" => {
                select_build_mode(&mut build, BuildMode::Release)?;
                operation_option = true;
            }
            "--out-dir" => {
                build.out_dir = Some(next_value(args, &mut index, "--out-dir")?);
                build.out_dir_explicit = true;
                operation_option = true;
            }
            other if other.starts_with("--out-dir=") => {
                build.out_dir = Some(other["--out-dir=".len()..].to_owned());
                build.out_dir_explicit = true;
                operation_option = true;
            }
            "--target" => {
                build.target = Some(next_value(args, &mut index, "--target")?);
                operation_option = true;
            }
            other if other.starts_with("--target=") => {
                build.target = Some(other["--target=".len()..].to_owned());
                operation_option = true;
            }
            "--clang" => {
                build.clang = Some(next_value(args, &mut index, "--clang")?);
                operation_option = true;
            }
            other if other.starts_with("--clang=") => {
                build.clang = Some(other["--clang=".len()..].to_owned());
                operation_option = true;
            }
            "--runtime" => {
                build.runtime = Some(next_value(args, &mut index, "--runtime")?);
                operation_option = true;
            }
            other if other.starts_with("--runtime=") => {
                build.runtime = Some(other["--runtime=".len()..].to_owned());
                operation_option = true;
            }
            "--got-manifest" => {
                build.got_manifest = Some(next_value(args, &mut index, "--got-manifest")?);
                operation_option = true;
            }
            other if other.starts_with("--got-manifest=") => {
                build.got_manifest = Some(other["--got-manifest=".len()..].to_owned());
                operation_option = true;
            }
            "--cold" => {
                build.cold = true;
                operation_option = true;
            }
            "--cycles" => {
                build.run.cycles = Some(parse_cycles(&next_value(args, &mut index, "--cycles")?)?);
                operation_option = true;
            }
            "--cycle-time" => {
                build.run.cycle_time_ns = Some(parse_cycle_time(&next_value(
                    args,
                    &mut index,
                    "--cycle-time",
                )?)?);
                operation_option = true;
            }
            "--io" => {
                build.run.io = Some(parse_io(&next_value(args, &mut index, "--io")?)?);
                operation_option = true;
            }
            "--io-file" => {
                build.run.io_file = Some(next_value(args, &mut index, "--io-file")?);
                operation_option = true;
            }
            "--state-file" => {
                build.run.state_file = Some(next_value(args, &mut index, "--state-file")?);
                operation_option = true;
            }
            "--reset-retain" => {
                build.run.reset_retain = true;
                operation_option = true;
            }
            "--no-retain" => {
                build.run.no_retain = true;
                operation_option = true;
            }
            "--mock-clock" => {
                build.run.mock_clock_ns = Some(parse_cycle_time(&next_value(
                    args,
                    &mut index,
                    "--mock-clock",
                )?)?);
                operation_option = true;
            }
            "--debug-endpoint" => {
                debug.server_endpoint = Some(next_value(args, &mut index, "--debug-endpoint")?);
                operation_option = true;
            }
            other if other.starts_with("--debug-endpoint=") => {
                debug.server_endpoint = Some(other["--debug-endpoint=".len()..].to_owned());
                operation_option = true;
            }
            "--debug-protocol" => {
                debug.protocol = Some(parse_debug_protocol(&next_value(
                    args,
                    &mut index,
                    "--debug-protocol",
                )?)?);
                operation_option = true;
            }
            "--allow-write" => {
                debug.allow_write = true;
                operation_option = true;
            }
            "--allow-force" => {
                debug.allow_force = true;
                operation_option = true;
            }
            "--session-timeout" => {
                debug.session_timeout_ns = Some(parse_debug_timeout(&next_value(
                    args,
                    &mut index,
                    "--session-timeout",
                )?)?);
                operation_option = true;
            }
            "--work-dir" => serve.work_dir = Some(next_value(args, &mut index, "--work-dir")?),
            other if other.starts_with("--work-dir=") => {
                serve.work_dir = Some(other["--work-dir=".len()..].to_owned());
            }
            "--session" => serve.session = Some(next_value(args, &mut index, "--session")?),
            other if other.starts_with("--session=") => {
                serve.session = Some(other["--session=".len()..].to_owned());
            }
            "--control-endpoint" => {
                serve.control_endpoint = Some(next_value(args, &mut index, "--control-endpoint")?);
            }
            other if other.starts_with("--control-endpoint=") => {
                serve.control_endpoint = Some(other["--control-endpoint=".len()..].to_owned());
            }
            "--no-build" => serve.no_build = true,
            "--start-paused" => serve.start_paused = true,
            "--module" => serve.deploy_module = Some(next_value(args, &mut index, "--module")?),
            other if other.starts_with("--module=") => {
                serve.deploy_module = Some(other["--module=".len()..].to_owned());
            }
            "--deploy-manifest" => {
                serve.deploy_manifest = Some(next_value(args, &mut index, "--deploy-manifest")?);
            }
            other if other.starts_with("--deploy-manifest=") => {
                serve.deploy_manifest = Some(other["--deploy-manifest=".len()..].to_owned());
            }
            "--message-format" => {
                format = parse_format(&next_value(args, &mut index, "--message-format")?)?;
            }
            other if other.starts_with("--message-format=") => {
                format = parse_format(&other["--message-format=".len()..])?;
            }
            "--diagnostic-paths" => {
                let value = next_value(args, &mut index, "--diagnostic-paths")?;
                diagnostic_paths = parse_diagnostic_paths(&value)?;
                operation_option = true;
            }
            other if other.starts_with("--diagnostic-paths=") => {
                diagnostic_paths = parse_diagnostic_paths(&other["--diagnostic-paths=".len()..])?;
                operation_option = true;
            }
            "--color" => color = ColorChoice::parse(&next_value(args, &mut index, "--color")?)?,
            other if other.starts_with("--color=") => {
                color = ColorChoice::parse(&other["--color=".len()..])?;
            }
            "-q" | "--quiet" => quiet = true,
            "-v" | "--verbose" => verbosity = verbosity.max(1),
            "-vv" => verbosity = 2,
            other => return Err(format!("`stc serve` does not accept `{other}`")),
        }
        index += 1;
    }

    if serve.action != ServeAction::Start {
        if operation_option || serve.no_build || serve.start_paused {
            return Err(
                "`stc serve status/deploy/release/stop` does not accept build, run, or debug options"
                    .into(),
            );
        }
        if serve.deploy_module.is_some() != serve.deploy_manifest.is_some() {
            return Err(
                "`stc serve deploy` needs both `--module <path>` and `--deploy-manifest <path>`"
                    .into(),
            );
        }
        if serve.action != ServeAction::Deploy
            && (serve.deploy_module.is_some() || serve.deploy_manifest.is_some())
        {
            return Err(
                "`--module` and `--deploy-manifest` are only valid with `stc serve deploy`".into(),
            );
        }
        if serve.action == ServeAction::Deploy
            && (serve.deploy_module.is_none() || serve.deploy_manifest.is_none())
        {
            return Err(
                "`stc serve deploy` needs both `--module <path>` and `--deploy-manifest <path>`"
                    .into(),
            );
        }
    } else {
        if serve.deploy_module.is_some() || serve.deploy_manifest.is_some() {
            return Err(
                "`--module` and `--deploy-manifest` are only valid with `stc serve deploy`".into(),
            );
        }
        if debug.protocol.is_none() {
            debug.protocol = Some(DebugProtocol::Socket);
        }
        if debug.protocol != Some(DebugProtocol::Socket) {
            return Err(
                "`stc serve` requires `--debug-protocol socket` for the remote transport".into(),
            );
        }
        if format == Format::Short {
            return Err("`stc serve` supports `--message-format human` or `json`".into());
        }
    }

    Ok(Some(Invocation {
        command: Command::Serve,
        paths: Vec::new(),
        format,
        diagnostic_paths,
        color,
        quiet,
        verbosity,
        relaxed: false,
        ast: false,
        manifest,
        locked,
        lints: LintOverrides::default(),
        watch: false,
        watch_timeout_ns: None,
        dry_run: false,
        online: OnlineOptions::default(),
        serve,
        remote: RemoteOptions::default(),
        fmt_check: false,
        clean_test: false,
        build,
        test: TestOptions::default(),
        debug,
        lean_with_hir: false,
        lean_roots: Vec::new(),
        hir_dump: HirDumpOptions::default(),
        ethercat: EthercatOptions::default(),
        io: IoOptions::default(),
    }))
}

fn parse_diagnostic_paths(value: &str) -> Result<DiagnosticPaths, String> {
    match value {
        "package" => Ok(DiagnosticPaths::Package),
        "absolute" => Ok(DiagnosticPaths::Absolute),
        other => Err(format!(
            "unsupported diagnostic path style `{other}` (expected `package` or `absolute`)"
        )),
    }
}

fn select_build_mode(request: &mut Request, mode: BuildMode) -> Result<(), String> {
    if let Some(previous) = request.mode_override
        && previous != mode
    {
        return Err(
            "STC-E-PROJECT-010: `--debug` and `--release` are mutually exclusive; select one build \
             mode"
                .into(),
        );
    }
    request.mode_override = Some(mode);
    Ok(())
}

fn is_attached_lint(argument: &str) -> bool {
    argument.len() > 2
        && matches!(argument.as_bytes()[0], b'-')
        && matches!(argument.as_bytes()[1], b'D' | b'W' | b'A')
}

fn apply_lint(lints: &mut LintOverrides, flag: char, value: &str) -> Result<(), String> {
    let level = match flag {
        'D' => LintLevel::Deny,
        'W' => LintLevel::Warn,
        'A' => LintLevel::Allow,
        _ => return Err(format!("unknown lint option `-{flag}`")),
    };
    lints.set(value, level)
}

#[allow(clippy::too_many_arguments)]
fn validate(
    command: Command,
    paths: &[String],
    manifest: Option<&str>,
    locked: bool,
    relaxed: bool,
    ast: bool,
    watch: bool,
    watch_timeout_ns: Option<u64>,
    dry_run: bool,
    online: &OnlineOptions,
    fmt_check: bool,
    clean_test: bool,
    build: &Request,
    test: &TestOptions,
    format: Format,
    debug: &DebugOptions,
    hir_dump: &HirDumpOptions,
) -> Result<(), String> {
    let debug_command_only = debug.attach.is_some()
        || debug.endpoint.is_some()
        || debug.batch.is_some()
        || !debug.breaks.is_empty()
        || !debug.watches.is_empty();
    let debug_remote = debug.remote.is_some()
        || debug.remote_dir.is_some()
        || debug.remote_stc.is_some()
        || debug.remote_deploy.is_some()
        || debug.remote_session.is_some();
    if debug_remote && debug.remote.is_none() {
        return Err(
            "`--remote-dir`, `--remote-stc`, `--remote-deploy`, and `--remote-session` require \
             `--remote <user@host>`"
                .into(),
        );
    }
    if debug_remote && command != Command::Debug {
        return Err("`--remote` is only valid with `stc debug`".into());
    }
    if debug.remote.is_some() && debug.endpoint.is_some() {
        return Err("`--remote` cannot be combined with a local `--endpoint`".into());
    }
    if debug.remote.is_some()
        && debug
            .protocol
            .is_some_and(|protocol| protocol != DebugProtocol::Socket)
    {
        return Err("remote debugging requires `--debug-protocol socket`".into());
    }
    let debug_server = debug.server
        || debug.server_endpoint.is_some()
        || debug.protocol.is_some()
        || debug.allow_write
        || debug.allow_force
        || debug.session_timeout_ns.is_some();
    if command == Command::Test && debug_server {
        return Err(
            "STC-E-PROJECT-010: `stc test` always builds the hook-free debug form and rejects \
             `--release`, `--debug-server`, `--debug-protocol`, and the server-grant options"
                .into(),
        );
    }
    if command == Command::Test && debug_command_only {
        return Err(
            "STC-E-PROJECT-010: `stc test` does not run debug sessions; the `stc debug` options are \
             not valid"
                .into(),
        );
    }
    if command == Command::Run {
        if debug_command_only {
            return Err(
                "`--attach`, `--endpoint`, `--batch`, `--break`, and `--watch <target>` are only \
                 valid with `stc debug`"
                    .into(),
            );
        }
        if !debug.server
            && (debug.server_endpoint.is_some()
                || debug.protocol.is_some()
                || debug.allow_write
                || debug.allow_force
                || debug.session_timeout_ns.is_some())
        {
            return Err(
                "`--debug-endpoint`, `--allow-write`, `--allow-force`, `--session-timeout`, and \
                 `--debug-protocol` require `stc run --debug-server`"
                    .into(),
            );
        }
    }
    if command == Command::Debug {
        if debug.server || debug.server_endpoint.is_some() {
            return Err(
                "`--debug-server` and `--debug-endpoint` are only valid with `stc run`".into(),
            );
        }
        if debug.attach.is_some() {
            let build_option = build.mode_override.is_some()
                || build.name.is_some()
                || !build.emit.is_empty()
                || build.target.is_some()
                || build.clang.is_some()
                || build.runtime.is_some()
                || build.got_manifest.is_some()
                || build.cold
                || !build.renames.is_empty()
                || build.allow_untracked_removal
                || build.out_dir.is_some()
                || manifest.is_some()
                || locked
                || relaxed;
            let launch_option = debug.endpoint.is_some()
                || debug.allow_write
                || debug.allow_force
                || debug.session_timeout_ns.is_some()
                || debug.protocol.is_some()
                || build.run.cycles.is_some()
                || build.run.cycle_time_ns.is_some()
                || build.run.io.is_some()
                || build.run.io_file.is_some()
                || build.run.state_file.is_some()
                || build.run.reset_retain
                || build.run.no_retain
                || build.run.mock_clock_ns.is_some();
            if build_option || launch_option {
                return Err(
                    "STC-E-PROJECT-010: `--attach` cannot be combined with build, launch, or \
                     server-grant options"
                        .into(),
                );
            }
        }
        if format == Format::Short {
            return Err("`stc debug` supports `--message-format human` or `json`".into());
        }
    }
    if debug_command_only && !matches!(command, Command::Debug | Command::Run) {
        return Err(
            "`--attach`, `--endpoint`, `--batch`, `--break`, and `--watch <target>` are only valid \
             with `stc debug`"
                .into(),
        );
    }
    if debug_server && !matches!(command, Command::Debug | Command::Run) {
        return Err(
            "`--debug-server`, `--debug-endpoint`, `--debug-protocol`, and the debug server grants \
             are only valid with `stc run --debug-server`"
                .into(),
        );
    }
    let build_only = build.name.is_some()
        || !build.emit.is_empty()
        || build.target.is_some()
        || build.clang.is_some()
        || build.runtime.is_some()
        || build.got_manifest.is_some()
        || build.cold
        || !build.renames.is_empty()
        || build.allow_untracked_removal;
    if build_only
        && !matches!(
            command,
            Command::Build | Command::Metadata | Command::Run | Command::Test | Command::Debug
        )
    {
        return Err(
            "build options are only valid with `stc build`, `stc metadata`, `stc run`, `stc test`, \
             or `stc debug`"
                .into(),
        );
    }
    if build.mode_override.is_some()
        && !matches!(
            command,
            Command::Build
                | Command::Metadata
                | Command::Run
                | Command::Test
                | Command::Clean
                | Command::OnlineDownload
                | Command::OnlineDiff
                | Command::Debug
        )
    {
        return Err(
            "`--debug` and `--release` are only valid with `stc build`, `stc metadata`, `stc run`, \
             `stc test`, `stc clean`, `stc online`, or `stc debug`"
                .into(),
        );
    }
    if command == Command::Test {
        if build.mode_override == Some(BuildMode::Release) {
            return Err(
                "STC-E-PROJECT-010: `stc test` always builds the hook-free debug form and rejects \
                 `--release`"
                    .into(),
            );
        }
        if build.name.is_some() || !build.emit.is_empty() {
            return Err(
                "`stc test` builds one test artifact per test; `--name`/`--emit` are not valid"
                    .into(),
            );
        }
        if build.got_manifest.is_some()
            || build.cold
            || !build.renames.is_empty()
            || build.allow_untracked_removal
        {
            return Err(
                "`stc test` builds cold test artifacts and never uses a baseline; \
                 `--got-manifest`, `--cold`, `--rename`, and `--allow-untracked-removal` are not valid"
                    .into(),
            );
        }
    }
    if command == Command::Run && (build.name.is_some() || !build.emit.is_empty()) {
        return Err(
            "`stc run` builds `exe,module,metadata`; `--name`/`--emit` are not valid".into(),
        );
    }
    if command == Command::Debug && (build.name.is_some() || !build.emit.is_empty()) {
        return Err(
            "`stc debug` builds the launcher and module; `--name`/`--emit` are not valid".into(),
        );
    }
    let run_only = build.run.cycles.is_some()
        || build.run.cycle_time_ns.is_some()
        || build.run.state_file.is_some()
        || build.run.reset_retain
        || build.run.no_retain
        || build.run.mock_clock_ns.is_some();
    if run_only && !matches!(command, Command::Run | Command::Debug) {
        return Err(
            "`--cycles`, `--cycle-time`, `--state-file`, `--mock-clock`, and the retain options \
             are only valid with `stc run` or `stc debug`"
                .into(),
        );
    }
    let rt_only = build.run.rt
        || build.run.rt_priority.is_some()
        || build.run.rt_cpu.is_some()
        || build.run.rt_metrics.is_some();
    if rt_only && command != Command::Run {
        return Err(
            "`--rt`, `--rt-priority`, `--rt-cpu`, and `--rt-metrics` are only valid with `stc run`"
                .into(),
        );
    }
    if !build.run.rt
        && (build.run.rt_priority.is_some()
            || build.run.rt_cpu.is_some()
            || build.run.rt_metrics.is_some())
    {
        return Err("`--rt-priority`, `--rt-cpu`, and `--rt-metrics` require `--rt`".into());
    }
    if build.run.rt && build.run.mock_clock_ns.is_some() {
        return Err("`--rt` cannot be combined with `--mock-clock`".into());
    }
    if build.run.rt && build.run.cycle_time_ns == Some(0) {
        return Err("`--rt` requires a positive `--cycle-time`".into());
    }
    let io_override = build.run.io.is_some() || build.run.io_file.is_some();
    if io_override && !matches!(command, Command::Run | Command::Test | Command::Debug) {
        return Err(
            "`--io` and `--io-file` are only valid with `stc run`, `stc test`, or `stc debug`"
                .into(),
        );
    }
    if command == Command::Verify && test.coverage != Some(true) {
        return Err("`stc verify` requires `--coverage`".into());
    }
    let coverage_flags =
        (test.coverage.is_some() && command != Command::Verify) || test.coverage_out.is_some();
    if (test.list
        || test.exact
        || test.no_run
        || test.timeout_ns.is_some()
        || test.nocapture
        || coverage_flags)
        && command != Command::Test
    {
        return Err(
            "`--list`, `--exact`, `--no-run`, `--timeout`, `--coverage`, `--no-coverage`, \
             `--coverage-out`, and `-- --nocapture` are only valid with `stc test`"
                .into(),
        );
    }
    if command == Command::Test && test.list && test.coverage == Some(true) {
        return Err("STC-E-PROJECT-010: `--coverage` cannot be combined with `--list`".into());
    }
    if command == Command::Test && test.list && test.coverage_out.is_some() {
        return Err("STC-E-PROJECT-010: `--coverage-out` cannot be combined with `--list`".into());
    }
    if command == Command::Test && test.coverage_out.is_some() && test.coverage == Some(false) {
        return Err("STC-E-PROJECT-010: `--coverage-out` requires coverage to be enabled".into());
    }
    if build.out_dir.is_some()
        && !matches!(
            command,
            Command::Build
                | Command::Metadata
                | Command::Clean
                | Command::Run
                | Command::Test
                | Command::Debug
        )
    {
        return Err(
            "`--out-dir` is only valid with `stc build`, `stc metadata`, `stc clean`, `stc run`, \
             `stc test`, or `stc debug`"
                .into(),
        );
    }
    if ast && command != Command::Parse {
        return Err("`--ast` is only valid with `stc parse`".into());
    }
    if watch && command != Command::Run {
        return Err("`--watch` is only valid with `stc run`".into());
    }
    if watch_timeout_ns.is_some() && !(command == Command::Run && watch) {
        return Err("`--watch-timeout` requires `stc run --watch`".into());
    }
    if watch && build.cold {
        return Err(
            "`--cold` cannot be combined with `--watch`; the watcher deploys online".into(),
        );
    }
    if dry_run && command != Command::Rename {
        return Err("`--dry-run` is only valid with `stc rename`".into());
    }
    if hir_dump.output.is_some() && command != Command::HirDump {
        return Err("`--output` is only valid with `stc hir-dump`".into());
    }
    if hir_dump.verify.is_some() && command != Command::HirDump {
        return Err("`--verify` is only valid with `stc hir-dump`".into());
    }
    if hir_dump.output.is_some() && hir_dump.verify.is_some() {
        return Err("`--output` and `--verify` are mutually exclusive".into());
    }
    if command == Command::HirDump {
        if hir_dump.verify.is_some() && !paths.is_empty() {
            return Err("`stc hir-dump --verify` does not accept input files".into());
        }
        if hir_dump.verify.is_none() && paths.is_empty() {
            return Err("`stc hir-dump` needs at least one input file".into());
        }
    }
    if online.out.is_some() && command != Command::OnlineDownload {
        return Err("`--out` is only valid with `stc online download`".into());
    }
    if online.binary.is_some() && command != Command::OnlineDownload {
        return Err("`--binary` is only valid with `stc online download`".into());
    }
    if online.baseline.is_some() && command != Command::OnlineDiff {
        return Err("`--baseline` is only valid with `stc online diff`".into());
    }
    let online_command = matches!(command, Command::OnlineDownload | Command::OnlineDiff);
    if online.host.is_some() && !online_command {
        return Err("`--host` is only valid with `stc online download/diff`".into());
    }
    if online.nonce.is_some() && !online_command {
        return Err("`--nonce` is only valid with `stc online download/diff`".into());
    }
    if online.store.is_some()
        && !matches!(command, Command::OnlineDownload | Command::OnlineDiff)
        && !(command == Command::Run && watch)
    {
        return Err(
            "`--store` is only valid with `stc online download/diff` or `stc run --watch`".into(),
        );
    }
    if fmt_check && command != Command::Fmt {
        return Err("`--check` is only valid with `stc fmt`".into());
    }
    if clean_test && command != Command::Clean {
        return Err("`--test` is only valid with `stc clean`".into());
    }
    if clean_test && build.mode_override.is_some() {
        return Err(
            "STC-E-PROJECT-010: `stc clean --test` cannot be combined with `--debug` or `--release`"
                .into(),
        );
    }
    if relaxed
        && !matches!(
            command,
            Command::Parse
                | Command::Verify
                | Command::EmitLean
                | Command::Check
                | Command::Build
                | Command::Metadata
                | Command::Test
                | Command::Rename
                | Command::Debug
                | Command::HirDump
        )
    {
        return Err(
            "`--relaxed` is only valid with parse, check, build, metadata, test, rename, \
             debug, verify, emit-lean, or hir-dump"
                .into(),
        );
    }
    if manifest.is_some() {
        if !matches!(
            command,
            Command::Verify
                | Command::EmitLean
                | Command::Check
                | Command::Build
                | Command::Clean
                | Command::Metadata
                | Command::Run
                | Command::Test
                | Command::Fmt
                | Command::OnlineDownload
                | Command::OnlineDiff
                | Command::Rename
                | Command::Io
                | Command::Debug
        ) {
            return Err("`--manifest-path` is not valid with this command".into());
        }
        if !paths.is_empty()
            && matches!(
                command,
                Command::Verify
                    | Command::EmitLean
                    | Command::Check
                    | Command::Build
                    | Command::Fmt
            )
        {
            return Err("`--manifest-path` cannot be combined with input files".into());
        }
    }
    if locked
        && !matches!(
            command,
            Command::Verify
                | Command::EmitLean
                | Command::Check
                | Command::Build
                | Command::Clean
                | Command::Metadata
                | Command::Run
                | Command::Test
                | Command::Fmt
                | Command::OnlineDownload
                | Command::OnlineDiff
                | Command::Rename
                | Command::Debug
        )
    {
        return Err("`--locked` is not valid with this command".into());
    }
    if locked
        && !paths.is_empty()
        && matches!(
            command,
            Command::Verify | Command::EmitLean | Command::Check | Command::Build | Command::Fmt
        )
    {
        return Err("`--locked` requires a project manifest".into());
    }

    let path_count = paths.len();
    let allowed = match command {
        Command::Parse | Command::New => path_count == 1,
        Command::Rename => path_count == 2,
        Command::OnlineDiff => path_count == 1,
        // Test positional arguments are substring filters.
        Command::Verify
        | Command::EmitLean
        | Command::Check
        | Command::Build
        | Command::Fmt
        | Command::Test => true,
        // Input files in emit mode; verify mode is checked above.
        Command::HirDump => true,
        // The `esi` family validates its own positionals.
        Command::Io | Command::Ethercat => true,
        Command::Run
        | Command::Clean
        | Command::Metadata
        | Command::Compliance
        | Command::OnlineDownload
        | Command::Debug => path_count == 0,
        // `stc lsp`, `stc dap`, `stc serve`, and `stc remote` are parsed
        // separately and never reach validation.
        Command::Lsp | Command::Dap | Command::Serve | Command::Remote => false,
    };
    if !allowed {
        return Err(match command {
            Command::Parse => "`stc parse` accepts exactly one input file".into(),
            Command::New => "`stc new` accepts exactly one project path".into(),
            Command::Rename => "`stc rename` accepts `<old> <new>`".into(),
            Command::OnlineDiff => "`stc online diff` accepts one candidate manifest".into(),
            Command::Verify
            | Command::EmitLean
            | Command::Check
            | Command::Build
            | Command::Fmt
            | Command::Test => "unexpected positional arguments".into(),
            _ => format!(
                "`stc {}` does not accept positional arguments",
                command_name(command)
            ),
        });
    }
    Ok(())
}

fn next_value(args: &[String], index: &mut usize, option: &str) -> Result<String, String> {
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| format!("`{option}` needs a value"))
}

fn parse_rename(value: &str) -> Result<(String, String), String> {
    let Some((old, new)) = value.split_once('=') else {
        return Err(format!("`--rename` expects `old=new`, found `{value}`"));
    };
    if old.is_empty() || new.is_empty() {
        return Err(format!(
            "`--rename` expects non-empty keys, found `{value}`"
        ));
    }
    Ok((old.to_owned(), new.to_owned()))
}

fn parse_cycles(value: &str) -> Result<u64, String> {
    value
        .parse::<u64>()
        .map_err(|_| format!("invalid cycle count `{value}` (expected a non-negative integer)"))
}

fn parse_cycle_time(value: &str) -> Result<u64, String> {
    stc_manifest::parse_duration(value)
        .map(stc_manifest::DurationNs::as_nanos)
        .ok_or_else(|| {
            format!(
                "invalid cycle time `{value}`; expected an integer and one of `ns`, `us`, `ms`, `s`, `m`, or `h`"
            )
        })
}

fn parse_rt_priority(value: &str) -> Result<u8, String> {
    let priority: u8 = value
        .parse()
        .map_err(|_| format!("invalid RT priority `{value}`"))?;
    if !(1..=99).contains(&priority) {
        return Err("`--rt-priority` must be between 1 and 99".into());
    }
    Ok(priority)
}

fn parse_rt_cpu(value: &str) -> Result<u32, String> {
    let cpu: u32 = value
        .parse()
        .map_err(|_| format!("invalid RT CPU `{value}`"))?;
    if cpu > 63 {
        return Err("`--rt-cpu` must be between 0 and 63".into());
    }
    Ok(cpu)
}

fn parse_rt_metrics(value: &str) -> Result<String, String> {
    if value.is_empty() {
        return Err("`--rt-metrics` requires a non-empty path".into());
    }
    Ok(value.to_owned())
}

fn parse_debug_protocol(value: &str) -> Result<DebugProtocol, String> {
    match value {
        "pipe" => Ok(DebugProtocol::Pipe),
        "socket" => Ok(DebugProtocol::Socket),
        other => Err(format!(
            "unsupported debug protocol `{other}` (expected `pipe` or `socket`)"
        )),
    }
}

fn parse_debug_timeout(value: &str) -> Result<u64, String> {
    const MAX_SESSION_TIMEOUT_NS: u64 = 24 * 3_600 * 1_000_000_000;
    let ns = stc_manifest::parse_duration(value)
        .map(stc_manifest::DurationNs::as_nanos)
        .ok_or_else(|| {
            format!(
                "STC-E-PROJECT-010: invalid session timeout `{value}`; expected an integer and one \
                 of `ns`, `us`, `ms`, `s`, `m`, or `h`"
            )
        })?;
    if ns > MAX_SESSION_TIMEOUT_NS {
        return Err(
            "STC-E-PROJECT-010: `--session-timeout` must be zero or a positive duration and at \
             most 24 hours"
                .into(),
        );
    }
    Ok(ns)
}

/// Parses `--break <file>:<line>[:<column>]` into its three fields.
pub(crate) fn parse_break_spec(value: &str) -> Result<(String, u32, u32), String> {
    let mut rest = value;
    let mut tail = Vec::new();
    for _ in 0..2 {
        let Some((head, number)) = rest.rsplit_once(':') else {
            break;
        };
        if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
            break;
        }
        tail.push(number);
        rest = head;
    }
    let (file, line, column) = match tail.as_slice() {
        [line] => (rest, *line, "0"),
        [column, line] => (rest, *line, *column),
        _ => {
            return Err(format!(
                "`--break` expects `<file>:<line>[:<column>]`, found `{value}`"
            ));
        }
    };
    if file.is_empty() {
        return Err(format!(
            "`--break` expects `<file>:<line>[:<column>]`, found `{value}`"
        ));
    }
    let line = line.parse::<u32>().map_err(|_| {
        format!("`--break` line and column must be positive integers, found `{value}`")
    })?;
    let column = column.parse::<u32>().map_err(|_| {
        format!("`--break` line and column must be positive integers, found `{value}`")
    })?;
    if line == 0 {
        return Err(format!(
            "`--break` line and column must be positive integers, found `{value}`"
        ));
    }
    Ok((file.to_owned(), line, column))
}

fn parse_io(value: &str) -> Result<String, String> {
    match value {
        "null" | "memory" | "file" | "ethercat" => Ok(value.to_owned()),
        other => Err(format!(
            "unknown I/O backend `{other}` (expected `null`, `memory`, `file`, or `ethercat`)"
        )),
    }
}

fn parse_emit(value: &str) -> Result<std::collections::BTreeSet<Emit>, String> {
    let mut emit = std::collections::BTreeSet::new();
    for part in value.split(',') {
        let kind = match part {
            "ir" => Emit::Ir,
            "obj" => Emit::Obj,
            "module" => Emit::Module,
            "exe" => Emit::Exe,
            "lib" => Emit::Lib,
            "metadata" => Emit::Metadata,
            "" => continue,
            other => {
                return Err(format!(
                    "unknown emit kind `{other}` (expected ir, obj, module, exe, lib, or metadata)"
                ));
            }
        };
        emit.insert(kind);
    }
    if emit.is_empty() {
        return Err("`--emit` needs at least one artifact".into());
    }
    Ok(emit)
}

fn parse_format(value: &str) -> Result<Format, String> {
    match value {
        "human" => Ok(Format::Human),
        "json" => Ok(Format::Json),
        "short" => Ok(Format::Short),
        other => Err(format!(
            "unsupported message format `{other}` (expected `human`, `json`, or `short`)"
        )),
    }
}

fn command_name(command: Command) -> &'static str {
    match command {
        Command::Parse => "parse",
        Command::Check => "check",
        Command::Build => "build",
        Command::New => "new",
        Command::Run => "run",
        Command::Debug => "debug",
        Command::Test => "test",
        Command::Fmt => "fmt",
        Command::Clean => "clean",
        Command::Metadata => "metadata",
        Command::Compliance => "compliance",
        Command::OnlineDownload => "online download",
        Command::OnlineDiff => "online diff",
        Command::Serve => "serve",
        Command::Remote => "remote",
        Command::Rename => "rename",
        Command::Lsp => "lsp",
        Command::Dap => "dap",
        Command::Verify => "verify",
        Command::EmitLean => "emit-lean",
        Command::HirDump => "hir-dump",
        Command::Ethercat => "ethercat",
        Command::Io => "io",
    }
}

// Wrapped examples target PowerShell on Windows and POSIX shells elsewhere.
const CONTINUATION: char = if cfg!(windows) { '`' } else { '\\' };

#[cfg(target_os = "linux")]
const RT_HELP: &str = catalog::RT_NOTES[0].1;
#[cfg(windows)]
const RT_HELP: &str = catalog::RT_NOTES[1].1;
#[cfg(target_os = "macos")]
const RT_HELP: &str = catalog::RT_NOTES[2].1;
#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
const RT_HELP: &str = "`--rt` is only supported on Linux, Windows, and macOS.";
/// Accepts a Linux-only RT option on Linux.
#[cfg(target_os = "linux")]
fn require_linux_rt_option(_option: &str) -> Result<(), String> {
    Ok(())
}

/// Rejects a Linux-only RT option on every other host.
#[cfg(not(target_os = "linux"))]
fn require_linux_rt_option(option: &str) -> Result<(), String> {
    Err(format!("`{option}` is only supported on Linux"))
}

mod catalog;
mod help;
#[cfg(test)]
mod help_tests;
pub(crate) use help::hint as usage_hint;

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_ok(args: &[&str]) -> Invocation {
        let args = args
            .iter()
            .map(|argument| (*argument).to_owned())
            .collect::<Vec<_>>();
        parse(&args)
            .unwrap_or_else(|error| panic!("parse failed for {args:?}: {error}"))
            .expect("not a help/version invocation")
    }

    fn parse_error(args: &[&str]) -> String {
        let args = args
            .iter()
            .map(|argument| (*argument).to_owned())
            .collect::<Vec<_>>();
        match parse(&args) {
            Ok(_) => panic!("expected {args:?} to fail"),
            Err(error) => error,
        }
    }

    #[test]
    fn command_and_option_combinations_are_validated() {
        let cases: &[(&[&str], &str)] = &[
            (&["bogus"], "unknown command"),
            (&["online"], "needs"),
            (&["online", "bogus"], "unknown online"),
            (&["check", "--ast"], "--ast"),
            (&["check", "--watch"], "--watch"),
            (&["run", "--watch-timeout", "1s"], "watch-timeout"),
            (&["run", "--watch", "--cold"], "cannot be combined"),
            (&["check", "--dry-run"], "dry-run"),
            (&["check", "--output", "x"], "--output"),
            (&["check", "--verify", "x"], "--verify"),
            (
                &["hir-dump", "--output", "x", "--verify", "y"],
                "mutually exclusive",
            ),
            (&["hir-dump", "--verify", "x", "a.st"], "does not accept"),
            (&["hir-dump"], "at least one input"),
            (&["online", "download", "--baseline", "x"], "baseline"),
            (&["online", "diff", "--out", "x"], "--out"),
            (&["online", "diff", "--binary", "x"], "--binary"),
            (&["check", "--host", "h"], "--host"),
            (&["check", "--nonce", "n"], "--nonce"),
            (&["check", "--cycles", "1"], "only valid with `stc run`"),
            (&["check", "--name", "x"], "build options are only valid"),
            (&["check", "--target", "x"], "build options are only valid"),
            (&["fmt", "--debug"], "--debug"),
            (&["fmt", "--release"], "--debug"),
            (&["test", "--name", "x"], "not valid"),
            (&["test", "--emit", "ir"], "not valid"),
            (&["test", "--got-manifest", "x"], "never uses a baseline"),
            (&["test", "--cold"], "never uses a baseline"),
            (&["test", "--rename", "a=b"], "never uses a baseline"),
            (
                &["test", "--allow-untracked-removal"],
                "never uses a baseline",
            ),
            (&["run", "--name", "x"], "--name"),
            (&["run", "--emit", "ir"], "--emit"),
            (&["debug", "--name", "x"], "--name"),
            (&["build", "--io", "file"], "--io"),
            (&["build", "--io-file", "f"], "--io"),
            (&["check", "--out-dir", "x"], "--out-dir"),
            (&["debug", "--message-format", "short"], "supports"),
            (&["debug", "--debug-server"], "only valid with `stc run`"),
            (
                &["debug", "--attach", "x", "--cycles", "1"],
                "cannot be combined",
            ),
            (
                &["run", "--debug-endpoint", "x"],
                "require `stc run --debug-server`",
            ),
            (
                &["run", "--allow-write"],
                "require `stc run --debug-server`",
            ),
            (
                &["run", "--session-timeout", "1s"],
                "require `stc run --debug-server`",
            ),
            (
                &["run", "--debug-protocol", "pipe"],
                "require `stc run --debug-server`",
            ),
            (
                &["check", "--break", "a.st:1"],
                "only valid with `stc debug`",
            ),
            (&["check", "--attach", "x"], "only valid with `stc debug`"),
            (
                &["check", "--debug-endpoint", "x"],
                "only valid with `stc run --debug-server`",
            ),
            (
                &["check", "--allow-force"],
                "only valid with `stc run --debug-server`",
            ),
            (&["check", "--batch", "x"], "only valid with `stc debug`"),
            (&["run", "--attach", "x"], "only valid with `stc debug`"),
            (&["run", "--break", "a.st:1"], "only valid with `stc debug`"),
            (
                &["check", "--remote", "r2k@ecat"],
                "only valid with `stc debug`",
            ),
            (
                &["debug", "--remote-dir", "~/stc-wl12"],
                "require `--remote",
            ),
            (
                &["debug", "--remote", "r2k@ecat", "--endpoint", "x"],
                "cannot be combined with a local",
            ),
            (
                &["debug", "--remote", "r2k@ecat", "--debug-protocol", "pipe"],
                "requires `--debug-protocol socket`",
            ),
            (
                &["parse", "--message-format", "bogus"],
                "unsupported message format",
            ),
            (&["build", "--emit", "bogus"], "unknown emit kind"),
            (&["build", "--emit", ""], "at least one artifact"),
            (&["run", "--cycles", "abc"], "cycle count"),
            (&["run", "--cycle-time", "1x"], "invalid cycle time"),
            (
                &["debug", "--session-timeout", "bad"],
                "invalid session timeout",
            ),
            (&["debug", "--session-timeout", "25h"], "at most 24"),
            (&["debug", "--break", "a.st"], "--break"),
            (&["debug", "--break", ":1"], "--break"),
        ];
        for (args, expected) in cases {
            let error = parse_error(args);
            assert!(
                error.contains(expected),
                "{args:?}: expected `{expected}` in `{error}`"
            );
        }
    }

    #[test]
    fn remote_debug_options_parse() {
        let invocation = parse_ok(&[
            "debug",
            "--remote",
            "r2k@ecat",
            "--remote-dir",
            "~/stc-wl12",
            "--remote-stc",
            "/home/r2k/stc-wl12/bin/stc",
            "--remote-deploy",
            "online",
            "--remote-session",
            "~/stc-wl12/stc-remote-session.json",
        ]);
        assert_eq!(invocation.debug.remote.as_deref(), Some("r2k@ecat"));
        assert_eq!(invocation.debug.remote_dir.as_deref(), Some("~/stc-wl12"));
        assert_eq!(
            invocation.debug.remote_stc.as_deref(),
            Some("/home/r2k/stc-wl12/bin/stc")
        );
        assert_eq!(invocation.debug.remote_deploy.as_deref(), Some("online"));
        assert_eq!(
            invocation.debug.remote_session.as_deref(),
            Some("~/stc-wl12/stc-remote-session.json")
        );
        let attach = parse_ok(&["debug", "--remote", "r2k@ecat", "--attach", "ep"]);
        assert_eq!(attach.debug.remote.as_deref(), Some("r2k@ecat"));
        let endpointless = parse_ok(&["debug", "--attach", "--remote", "r2k@ecat"]);
        assert_eq!(endpointless.debug.attach.as_deref(), Some(""));
    }

    #[test]
    fn remote_status_options_parse() {
        let invocation = parse_ok(&[
            "remote",
            "status",
            "--remote",
            "r2k@ecat",
            "--remote-dir",
            "~/stc-wl12",
            "--remote-stc",
            "/home/r2k/stc-wl12/bin/stc",
            "--remote-session",
            "~/stc-wl12/stc-remote-session.json",
            "--manifest-path",
            "stc.toml",
            "--message-format",
            "json",
        ]);
        assert_eq!(command_name(invocation.command), "remote");
        assert_eq!(invocation.remote.remote.as_deref(), Some("r2k@ecat"));
        assert_eq!(invocation.remote.remote_dir.as_deref(), Some("~/stc-wl12"));
        assert_eq!(
            invocation.remote.remote_session.as_deref(),
            Some("~/stc-wl12/stc-remote-session.json")
        );
        assert_eq!(invocation.manifest.as_deref(), Some("stc.toml"));
        assert_eq!(invocation.format, Format::Json);
        assert!(parse_error(&["remote", "status"]).contains("--remote"));
        assert!(
            parse_error(&["remote", "status", "--remote", "r2k@ecat", "--cycles", "1"])
                .contains("does not accept")
        );
    }

    #[test]
    fn every_command_parses_and_has_a_name() {
        let invocations = [
            parse_ok(&["parse", "a.st"]),
            parse_ok(&["check"]),
            parse_ok(&["build"]),
            parse_ok(&["new", "proj"]),
            parse_ok(&["run"]),
            parse_ok(&["debug"]),
            parse_ok(&["test"]),
            parse_ok(&["fmt"]),
            parse_ok(&["clean"]),
            parse_ok(&["metadata"]),
            parse_ok(&["compliance"]),
            parse_ok(&["rename", "old", "new"]),
            parse_ok(&["hir-dump", "a.st"]),
            parse_ok(&["online", "download"]),
            parse_ok(&["online", "diff", "candidate.json"]),
        ];
        for invocation in invocations {
            let name = command_name(invocation.command);
            assert!(!name.is_empty());
        }
    }

    #[test]
    fn break_specs_and_durations_are_parsed() {
        assert_eq!(
            parse_break_spec("src/main.st:12").expect("line only"),
            ("src/main.st".to_owned(), 12, 0)
        );
        assert_eq!(
            parse_break_spec("src/main.st:12:4").expect("line and column"),
            ("src/main.st".to_owned(), 12, 4)
        );
        assert!(parse_break_spec(":12").is_err());
        assert!(parse_break_spec("a.st:0x10").is_err());
        assert_eq!(
            parse_break_spec("a.st:1:2:3").expect("extra colon belongs to the file"),
            ("a.st:1".to_owned(), 2, 3)
        );
        assert_eq!(parse_debug_timeout("1s").expect("seconds"), 1_000_000_000);
        assert!(parse_debug_timeout("nope").is_err());
        assert_eq!(parse_debug_timeout("0s").expect("zero disables"), 0);
        assert!(parse_debug_timeout("24h").is_ok());
        assert!(parse_debug_timeout("25h").is_err());
    }

    fn invocation(args: &[&str]) -> Invocation {
        let args = args
            .iter()
            .map(|argument| (*argument).to_owned())
            .collect::<Vec<_>>();
        parse(&args)
            .unwrap_or_else(|error| panic!("parse failed: {error}"))
            .expect("not a help/version invocation")
    }

    #[test]
    fn online_commands_accept_both_build_modes() {
        assert_eq!(
            invocation(&["online", "download", "--release"])
                .build
                .mode_override,
            Some(BuildMode::Release)
        );
        assert_eq!(
            invocation(&["online", "diff", "candidate.json", "--debug"])
                .build
                .mode_override,
            Some(BuildMode::Debug)
        );
    }

    #[test]
    fn serve_parses_start_status_deploy_and_stop() {
        let start = invocation(&[
            "serve",
            "--work-dir",
            "/tmp/stc",
            "--manifest-path",
            "demo/stc.toml",
            "--cycles",
            "10",
            "--debug-endpoint",
            "debug.json",
            "--session",
            "session.json",
            "--control-endpoint",
            "control.sock",
            "--release",
        ]);
        assert_eq!(start.command, Command::Serve);
        assert_eq!(start.serve.action, ServeAction::Start);
        assert_eq!(start.debug.protocol, Some(DebugProtocol::Socket));
        assert_eq!(start.build.run.cycles, Some(10));
        assert_eq!(start.build.mode_override, Some(BuildMode::Release));
        assert_eq!(start.serve.work_dir.as_deref(), Some("/tmp/stc"));
        assert_eq!(start.serve.session.as_deref(), Some("session.json"));
        assert_eq!(
            start.serve.control_endpoint.as_deref(),
            Some("control.sock")
        );
        let explicit = invocation(&["serve", "start", "--manifest-path", "demo/stc.toml"]);
        assert_eq!(explicit.serve.action, ServeAction::Start);

        let status = invocation(&["serve", "status", "--work-dir", "/tmp/stc"]);
        assert_eq!(status.serve.action, ServeAction::Status);
        let deploy = invocation(&[
            "serve",
            "deploy",
            "--module",
            "demo.so",
            "--deploy-manifest",
            "demo.json",
        ]);
        assert_eq!(deploy.serve.action, ServeAction::Deploy);
        assert_eq!(deploy.serve.deploy_module.as_deref(), Some("demo.so"));
        assert_eq!(deploy.serve.deploy_manifest.as_deref(), Some("demo.json"));
        let stop = invocation(&["serve", "stop"]);
        assert_eq!(stop.serve.action, ServeAction::Stop);
        let release = invocation(&["serve", "release"]);
        assert_eq!(release.serve.action, ServeAction::Release);
        let paused = invocation(&["serve", "--start-paused"]);
        assert!(paused.serve.start_paused);

        assert!(parse_error(&["serve", "--debug-protocol", "pipe"]).contains("socket"));
        assert!(parse_error(&["serve", "status", "--cycles", "1"]).contains("does not accept"));
        assert!(parse_error(&["serve", "release", "--start-paused"]).contains("does not accept"));
        assert!(parse_error(&["serve", "deploy"]).contains("--module"));
        assert!(
            parse_error(&[
                "serve",
                "stop",
                "--module",
                "demo.so",
                "--deploy-manifest",
                "demo.json"
            ])
            .contains("only valid")
        );
    }

    #[test]
    fn session_timeout_accepts_zero_as_disabled() {
        assert_eq!(parse_debug_timeout("0ns").expect("zero"), 0);
        assert_eq!(
            parse_debug_timeout("5m").expect("five minutes"),
            300_000_000_000
        );
        assert!(parse_debug_timeout("25h").is_err());
    }

    #[test]
    fn lsp_accepts_only_a_manifest_path() {
        let parsed = invocation(&["lsp", "--manifest-path", "stc.toml"]);
        assert_eq!(parsed.command, Command::Lsp);
        assert_eq!(parsed.manifest.as_deref(), Some("stc.toml"));

        let parsed = invocation(&["lsp", "--manifest-path=project/stc.toml"]);
        assert_eq!(parsed.manifest.as_deref(), Some("project/stc.toml"));

        for args in [
            ["lsp", "--message-format", "json"].as_slice(),
            ["lsp", "file.st"].as_slice(),
            ["lsp", "--debug"].as_slice(),
        ] {
            let args = args
                .iter()
                .map(|argument| (*argument).to_owned())
                .collect::<Vec<_>>();
            let error = match parse(&args) {
                Ok(_) => panic!("`stc lsp` must reject the option"),
                Err(error) => error,
            };
            assert!(error.contains("only accepts `--manifest-path"), "{error}");
        }
    }

    #[test]
    fn dap_accepts_only_a_manifest_path() {
        let parsed = invocation(&["dap", "--manifest-path", "stc.toml"]);
        assert_eq!(parsed.command, Command::Dap);
        assert_eq!(parsed.manifest.as_deref(), Some("stc.toml"));

        let parsed = invocation(&["dap", "--manifest-path=project/stc.toml"]);
        assert_eq!(parsed.manifest.as_deref(), Some("project/stc.toml"));

        for args in [
            ["dap", "--message-format", "json"].as_slice(),
            ["dap", "file.st"].as_slice(),
            ["dap", "--debug"].as_slice(),
        ] {
            let args = args
                .iter()
                .map(|argument| (*argument).to_owned())
                .collect::<Vec<_>>();
            let error = match parse(&args) {
                Ok(_) => panic!("`stc dap` must reject the option"),
                Err(error) => error,
            };
            assert!(error.contains("only accepts `--manifest-path"), "{error}");
        }
    }

    #[test]
    fn rt_options_require_run_and_companion_flags() {
        let run = invocation(&["run", "--rt", "--cycle-time", "1ms"]);
        assert!(run.build.run.rt);
        assert_eq!(run.build.run.cycle_time_ns, Some(1_000_000));

        let metrics = invocation(&[
            "run",
            "--rt",
            "--cycle-time",
            "1ms",
            "--rt-metrics",
            "metrics.jsonl",
        ]);
        assert_eq!(
            metrics.build.run.rt_metrics.as_deref(),
            Some("metrics.jsonl")
        );

        #[cfg(target_os = "linux")]
        {
            let full = invocation(&[
                "run",
                "--rt",
                "--cycle-time",
                "1ms",
                "--rt-priority",
                "90",
                "--rt-cpu",
                "3",
                "--rt-metrics",
                "metrics.jsonl",
            ]);
            assert_eq!(full.build.run.rt_priority, Some(90));
            assert_eq!(full.build.run.rt_cpu, Some(3));
            assert_eq!(full.build.run.rt_metrics.as_deref(), Some("metrics.jsonl"));
        }
        #[cfg(not(target_os = "linux"))]
        for args in [
            ["run", "--rt", "--cycle-time", "1ms", "--rt-priority", "90"].as_slice(),
            ["run", "--rt", "--cycle-time", "1ms", "--rt-cpu", "3"].as_slice(),
        ] {
            let args = args
                .iter()
                .map(|argument| (*argument).to_owned())
                .collect::<Vec<_>>();
            let error = parse(&args).err().expect("the Linux-only option must fail");
            assert!(error.contains("only supported on Linux"), "{error}");
        }

        let parse_error = |args: &[&str]| {
            let args = args
                .iter()
                .map(|argument| (*argument).to_owned())
                .collect::<Vec<_>>();
            parse(&args).err().expect("the invocation must fail")
        };
        #[cfg(target_os = "linux")]
        assert!(
            parse_error(&["run", "--rt-priority", "90"]).contains("require `--rt`"),
            "companion options need --rt"
        );
        #[cfg(not(target_os = "linux"))]
        assert!(
            parse_error(&["run", "--rt-priority", "90"]).contains("only supported on Linux"),
            "the priority option is Linux-only"
        );
        assert!(
            parse_error(&["build", "--rt"]).contains("only valid with `stc run`"),
            "--rt is a run-only option"
        );
        assert!(
            parse_error(&["run", "--rt", "--cycle-time", "1ms", "--mock-clock", "0ns"])
                .contains("cannot be combined"),
            "--rt and the mock clock are mutually exclusive"
        );
        assert!(
            parse_error(&["run", "--rt", "--cycle-time", "0ns"]).contains("positive"),
            "--rt requires a positive cycle time"
        );
        #[cfg(target_os = "linux")]
        {
            assert!(
                parse_error(&["run", "--rt", "--cycle-time", "1ms", "--rt-priority", "0",])
                    .contains("between 1 and 99"),
                "priority zero is rejected"
            );
            assert!(
                parse_error(&["run", "--rt", "--cycle-time", "1ms", "--rt-cpu", "64",])
                    .contains("between 0 and 63"),
                "CPU 64 is rejected"
            );
        }
    }

    #[test]
    fn debug_and_release_flags_conflict() {
        let args = ["build", "--debug", "--release"]
            .iter()
            .map(|argument| (*argument).to_owned())
            .collect::<Vec<_>>();
        let error = match parse(&args) {
            Ok(_) => panic!("both modes must fail"),
            Err(error) => error,
        };
        assert!(error.starts_with("STC-E-PROJECT-010: "), "{error}");
    }

    #[test]
    fn clean_accepts_only_the_test_selector() {
        assert!(invocation(&["clean", "--test"]).clean_test);
        let args = ["build", "--test"]
            .iter()
            .map(|argument| (*argument).to_owned())
            .collect::<Vec<_>>();
        let error = match parse(&args) {
            Ok(_) => panic!("`--test` is only a clean selector"),
            Err(error) => error,
        };
        assert!(error.contains("only valid with `stc clean`"), "{error}");

        let args = ["clean", "--test", "--release"]
            .iter()
            .map(|argument| (*argument).to_owned())
            .collect::<Vec<_>>();
        let error = match parse(&args) {
            Ok(_) => panic!("`--test` conflicts with mode flags"),
            Err(error) => error,
        };
        assert!(error.starts_with("STC-E-PROJECT-010: "), "{error}");
    }

    #[test]
    fn coverage_flags_are_parsed_and_validated() {
        let default = invocation(&["test"]);
        assert_eq!(default.test.coverage, None);
        assert!(default.test.coverage_out.is_none());

        assert_eq!(
            invocation(&["test", "--coverage"]).test.coverage,
            Some(true)
        );
        assert_eq!(
            invocation(&["test", "--no-coverage"]).test.coverage,
            Some(false)
        );
        assert_eq!(
            invocation(&["test", "--coverage-out", "cov"])
                .test
                .coverage_out
                .as_deref(),
            Some("cov")
        );
        assert_eq!(
            invocation(&["test", "--coverage-out=out/cov"])
                .test
                .coverage_out
                .as_deref(),
            Some("out/cov")
        );

        let parse_error = |args: &[&str]| {
            let args = args
                .iter()
                .map(|argument| (*argument).to_owned())
                .collect::<Vec<_>>();
            parse(&args).err().expect("the invocation must fail")
        };
        assert!(
            parse_error(&["test", "--coverage", "--no-coverage"]).contains("mutually exclusive")
        );
        assert!(
            parse_error(&["test", "--no-coverage", "--coverage"]).contains("mutually exclusive")
        );
        assert!(parse_error(&["test", "--coverage", "--list"]).contains("--list"));
        assert!(parse_error(&["test", "--coverage-out", "cov", "--list"]).contains("--list"));
        assert!(
            parse_error(&["test", "--coverage-out", "cov", "--no-coverage"])
                .contains("requires coverage")
        );
        assert!(parse_error(&["build", "--coverage"]).contains("only valid with `stc test`"));
        assert!(
            parse_error(&["build", "--coverage-out", "cov"]).contains("only valid with `stc test`")
        );

        // `--list` ignores the manifest default, so no explicit flag is needed;
        // `--no-coverage` remains valid there.
        let listed = invocation(&["test", "--list"]);
        assert_eq!(listed.test.coverage, None);
        assert!(invocation(&["test", "--list", "--no-coverage"]).test.list);
    }

    #[test]
    fn exact_selection_is_a_test_only_flag() {
        let exact = invocation(&["test", "--exact", "AlphaWorks", "BetaWorks"]);
        assert!(exact.test.exact);
        assert_eq!(exact.paths, ["AlphaWorks", "BetaWorks"]);
        assert!(!invocation(&["test"]).test.exact);

        let args = ["check", "--exact"]
            .iter()
            .map(|argument| (*argument).to_owned())
            .collect::<Vec<_>>();
        let error = match parse(&args) {
            Ok(_) => panic!("`--exact` is not a build option"),
            Err(error) => error,
        };
        assert!(error.contains("only valid with `stc test`"), "{error}");
    }

    #[test]
    fn test_rejects_release_and_debug_session_flags() {
        for args in [
            ["test", "--release"].as_slice(),
            ["test", "--debug-server"].as_slice(),
            ["test", "--debug-protocol", "pipe"].as_slice(),
        ] {
            let args = args
                .iter()
                .map(|argument| (*argument).to_owned())
                .collect::<Vec<_>>();
            let error = match parse(&args) {
                Ok(_) => panic!("`stc test` must reject the flag"),
                Err(error) => error,
            };
            assert!(error.starts_with("STC-E-PROJECT-010: "), "{error}");
        }
    }

    #[test]
    fn ethercat_parses_esi_actions_and_identity_options() {
        let invocation = parse_ok(&["ethercat", "esi", "list", "--esi-dir", "esi"]);
        assert_eq!(invocation.command, Command::Ethercat);
        assert_eq!(invocation.ethercat.esi_dir.as_deref(), Some("esi"));
        assert_eq!(invocation.ethercat.action, Some(EthercatAction::List));

        let invocation = parse_ok(&["ethercat", "esi", "search", "diewu", "--esi-dir=esi"]);
        assert_eq!(
            invocation.ethercat.action,
            Some(EthercatAction::Search {
                query: "diewu".into()
            })
        );

        let invocation = parse_ok(&["ethercat", "esi", "inspect", "esi/device.xml"]);
        assert_eq!(
            invocation.ethercat.action,
            Some(EthercatAction::InspectSource {
                source: "esi/device.xml".into()
            })
        );

        let invocation = parse_ok(&[
            "ethercat",
            "esi",
            "inspect",
            "--vendor",
            "#x000007d8",
            "--product=3052",
            "--revision",
            "1",
            "--esi-dir",
            "esi",
            "--message-format",
            "json",
        ]);
        assert_eq!(invocation.ethercat.vendor, Some(0x0000_07d8));
        assert_eq!(invocation.ethercat.product, Some(3052));
        assert_eq!(invocation.ethercat.revision, Some(1));
        assert_eq!(
            invocation.ethercat.action,
            Some(EthercatAction::InspectIdentity)
        );
        assert_eq!(invocation.format, Format::Json);
    }

    #[test]
    fn ethercat_parses_topology_slave_and_setup_actions() {
        let invocation = parse_ok(&["ethercat", "topology", "show", "--topology", "t.json"]);
        assert_eq!(invocation.ethercat.topology.as_deref(), Some("t.json"));
        assert_eq!(
            invocation.ethercat.action,
            Some(EthercatAction::TopologyShow)
        );

        assert_eq!(
            parse_ok(&["ethercat", "topology", "scan"]).ethercat.action,
            Some(EthercatAction::TopologyScan)
        );

        let invocation = parse_ok(&[
            "ethercat",
            "topology",
            "diff",
            "--topology",
            "t.json",
            "--observed",
            "scan.json",
            "--session",
            ".stc/ethercat-setup.json",
        ]);
        assert_eq!(
            invocation.ethercat.action,
            Some(EthercatAction::TopologyDiff)
        );
        assert_eq!(invocation.ethercat.observed.as_deref(), Some("scan.json"));
        assert_eq!(
            invocation.ethercat.session.as_deref(),
            Some(".stc/ethercat-setup.json")
        );

        let invocation = parse_ok(&[
            "ethercat",
            "topology",
            "capture",
            "draft.json",
            "--pin-serial",
            "--pin-alias",
        ]);
        assert_eq!(
            invocation.ethercat.action,
            Some(EthercatAction::TopologyCapture {
                output: "draft.json".into()
            })
        );
        assert!(invocation.ethercat.pin_serial);
        assert!(invocation.ethercat.pin_alias);

        let invocation = parse_ok(&["ethercat", "slave", "inspect", "3", "--topology=t.json"]);
        assert_eq!(
            invocation.ethercat.action,
            Some(EthercatAction::SlaveInspect { position: 3 })
        );

        let invocation = parse_ok(&[
            "ethercat",
            "setup",
            "enter",
            "--master",
            "#x1",
            "--session",
            "s.json",
        ]);
        assert_eq!(invocation.ethercat.action, Some(EthercatAction::SetupEnter));
        assert_eq!(invocation.ethercat.master, Some(1));
        assert_eq!(
            parse_ok(&["ethercat", "setup", "leave"]).ethercat.action,
            Some(EthercatAction::SetupLeave)
        );
        assert_eq!(
            parse_ok(&["ethercat", "setup", "status"]).ethercat.action,
            Some(EthercatAction::SetupStatus)
        );

        for (args, needle) in [
            (
                vec!["ethercat", "topology", "scan", "--topology", "t.json"],
                "--topology",
            ),
            (
                vec![
                    "ethercat",
                    "topology",
                    "show",
                    "--topology",
                    "t.json",
                    "--pin-serial",
                ],
                "--pin-serial",
            ),
            (
                vec!["ethercat", "setup", "status", "--master", "0"],
                "--master",
            ),
            (vec!["ethercat", "slave", "inspect", "70000"], "position"),
            (
                vec![
                    "ethercat",
                    "esi",
                    "list",
                    "--esi-dir",
                    "esi",
                    "--session",
                    "s",
                ],
                "--session",
            ),
            (
                vec![
                    "ethercat",
                    "topology",
                    "show",
                    "--topology",
                    "t.json",
                    "--observed",
                    "o.json",
                ],
                "--observed",
            ),
            (vec!["ethercat", "topology", "capture"], ""),
            (vec!["ethercat", "slave", "inspect"], ""),
        ] {
            let error = parse_error(&args);
            assert!(!error.is_empty(), "{args:?}");
            assert!(error.contains(needle), "{args:?}: {error}");
        }
    }

    #[test]
    fn ethercat_parses_pdo_inspection_and_config_validation() {
        let invocation = parse_ok(&["ethercat", "slave", "pdos", "2"]);
        assert_eq!(
            invocation.ethercat.action,
            Some(EthercatAction::SlavePdos { position: 2 })
        );

        let invocation = parse_ok(&["ethercat", "config", "show", "--config", "c.json"]);
        assert_eq!(invocation.ethercat.action, Some(EthercatAction::ConfigShow));
        assert_eq!(invocation.ethercat.config.as_deref(), Some("c.json"));

        let invocation = parse_ok(&[
            "ethercat",
            "config",
            "validate",
            "--config=c.json",
            "--bound-channel",
            "io:outputs",
            "--bound-channel=io:inputs",
            "--cycle-ns",
            "1000000",
        ]);
        assert_eq!(
            invocation.ethercat.action,
            Some(EthercatAction::ConfigValidate)
        );
        assert_eq!(
            invocation.ethercat.bound_channels,
            ["io:outputs", "io:inputs"]
        );
        assert_eq!(invocation.ethercat.cycle_ns, Some(1_000_000));

        let invocation = parse_ok(&[
            "ethercat", "sdo", "inspect", "0", "0x1018", "1", "--config", "c.json",
        ]);
        assert_eq!(
            invocation.ethercat.action,
            Some(EthercatAction::SdoInspect {
                position: 0,
                index: 0x1018,
                subindex: 1,
            })
        );
        let invocation = parse_ok(&[
            "ethercat",
            "sdo",
            "write",
            "0",
            "0x6061",
            "2",
            "3",
            "--config=c.json",
        ]);
        assert_eq!(
            invocation.ethercat.action,
            Some(EthercatAction::SdoWrite {
                position: 0,
                index: 0x6061,
                subindex: 2,
                value: "3".into(),
            })
        );
        assert_eq!(
            parse_ok(&[
                "ethercat", "sdo", "read", "0", "0x1018", "--config", "c.json",
            ])
            .ethercat
            .action,
            Some(EthercatAction::SdoRead {
                position: 0,
                index: 0x1018,
                subindex: 0,
            })
        );

        for (args, needle) in [
            (vec!["ethercat", "config", "show"], "--config"),
            (vec!["ethercat", "sdo", "list", "0"], "--config"),
            (
                vec![
                    "ethercat", "sdo", "inspect", "0", "99999", "--config", "c.json",
                ],
                "object index",
            ),
            (
                vec!["ethercat", "topology", "scan", "--config", "c.json"],
                "--config",
            ),
            (
                vec![
                    "ethercat",
                    "config",
                    "show",
                    "--config",
                    "c.json",
                    "--bound-channel",
                    "io:out",
                ],
                "--bound-channel",
            ),
            (
                vec![
                    "ethercat",
                    "config",
                    "validate",
                    "--config",
                    "c.json",
                    "--cycle-ns",
                    "0",
                ],
                "cycle",
            ),
            (
                vec![
                    "ethercat",
                    "config",
                    "validate",
                    "--config",
                    "c.json",
                    "--bound-channel",
                    "io",
                ],
                "<device>:<channel>",
            ),
            (vec!["ethercat", "slave", "pdos", "70000"], "position"),
        ] {
            let error = parse_error(&args);
            assert!(error.contains(needle), "{args:?}: {error}");
        }
    }

    #[test]
    fn ethercat_parses_project_persistence_and_startup_saving() {
        let invocation = parse_ok(&[
            "ethercat",
            "config",
            "diff",
            "--config",
            "c.json",
            "--observed-config=o.json",
        ]);
        assert_eq!(invocation.ethercat.action, Some(EthercatAction::ConfigDiff));
        assert_eq!(
            invocation.ethercat.observed_config.as_deref(),
            Some("o.json")
        );

        let invocation = parse_ok(&[
            "ethercat",
            "config",
            "capture",
            "saved.json",
            "--config",
            "c.json",
            "--observed-config",
            "o.json",
            "--object",
            "0:0x6060:1",
            "--object=1:0x6061:0",
        ]);
        assert_eq!(
            invocation.ethercat.action,
            Some(EthercatAction::ConfigCapture {
                output: "saved.json".into(),
            })
        );
        assert_eq!(
            invocation.ethercat.targets,
            [(0, 0x6060, 1), (1, 0x6061, 0)]
        );

        assert_eq!(
            parse_ok(&["ethercat", "config", "save", "--config", "c.json"])
                .ethercat
                .action,
            Some(EthercatAction::ConfigSave)
        );
        let invocation = parse_ok(&[
            "ethercat",
            "config",
            "project",
            "--config",
            "c.json",
            "--out",
            "io/bench.toml",
        ]);
        assert_eq!(
            invocation.ethercat.action,
            Some(EthercatAction::ConfigProject)
        );
        assert_eq!(invocation.ethercat.out.as_deref(), Some("io/bench.toml"));

        let invocation = parse_ok(&[
            "ethercat",
            "sdo",
            "save-startup",
            "0",
            "0x6060",
            "1",
            "8",
            "--config",
            "c.json",
            "--type",
            "unsigned",
            "--state=safeop",
            "--verify",
            "required",
            "--timeout-ms",
            "2500",
            "--width",
            "32",
        ]);
        assert_eq!(
            invocation.ethercat.action,
            Some(EthercatAction::SdoSaveStartup {
                position: 0,
                index: 0x6060,
                subindex: 1,
                value: "8".into(),
            })
        );
        assert_eq!(invocation.ethercat.value_type.as_deref(), Some("unsigned"));
        assert_eq!(invocation.ethercat.state.as_deref(), Some("safeop"));
        assert_eq!(invocation.ethercat.verify.as_deref(), Some("required"));
        assert_eq!(invocation.ethercat.timeout_ms, Some(2500));
        assert_eq!(invocation.ethercat.width, Some(32));

        for (args, needle) in [
            (
                vec![
                    "ethercat",
                    "config",
                    "diff",
                    "--config",
                    "c.json",
                    "--observed-config",
                    "o.json",
                    "--object",
                    "0:0x6060:0",
                ],
                "--object",
            ),
            (
                vec![
                    "ethercat",
                    "config",
                    "show",
                    "--config",
                    "c.json",
                    "--observed-config",
                    "o.json",
                ],
                "--observed-config",
            ),
            (
                vec![
                    "ethercat", "config", "validate", "--config", "c.json", "--out", "p.toml",
                ],
                "--out",
            ),
            (
                vec![
                    "ethercat", "sdo", "write", "0", "0x6060", "8", "--config", "c.json", "--type",
                    "unsigned",
                ],
                "--type",
            ),
            (
                vec![
                    "ethercat",
                    "sdo",
                    "save-startup",
                    "0",
                    "0x6060",
                    "8",
                    "--config",
                    "c.json",
                    "--type",
                    "float",
                ],
                "startup value type",
            ),
            (
                vec![
                    "ethercat",
                    "sdo",
                    "save-startup",
                    "0",
                    "0x6060",
                    "8",
                    "--config",
                    "c.json",
                    "--timeout-ms",
                    "0",
                ],
                "timeout",
            ),
            (
                vec![
                    "ethercat",
                    "config",
                    "capture",
                    "saved.json",
                    "--config",
                    "c.json",
                    "--observed-config",
                    "o.json",
                ],
                "--object",
            ),
            (
                vec![
                    "ethercat",
                    "config",
                    "capture",
                    "saved.json",
                    "--config",
                    "c.json",
                    "--observed-config",
                    "o.json",
                    "--object",
                    "0:70000:0",
                ],
                "object index",
            ),
        ] {
            let error = parse_error(&args);
            assert!(error.contains(needle), "{args:?}: {error}");
        }
    }

    #[test]
    fn ethercat_rejects_incomplete_or_ambiguous_actions() {
        for args in [
            vec!["ethercat"],
            vec!["ethercat", "esi"],
            vec!["ethercat", "topology", "show"],
            vec!["ethercat", "esi", "list"],
            vec!["ethercat", "esi", "search"],
            vec!["ethercat", "esi", "inspect"],
            vec!["ethercat", "esi", "inspect", "--vendor", "2"],
            vec![
                "ethercat",
                "esi",
                "inspect",
                "a.xml",
                "--vendor",
                "2",
                "--product",
                "2",
            ],
            vec![
                "ethercat",
                "esi",
                "list",
                "--esi-dir",
                "esi",
                "--vendor",
                "nope",
            ],
            vec!["ethercat", "esi", "list", "--esi-dir", "esi", "extra"],
        ] {
            let error = parse_error(&args);
            assert!(!error.is_empty(), "{args:?}");
        }
    }
}
