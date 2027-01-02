//! The `stc build` bridge: module, manifest, launcher, and host artifacts.
//!
//! The compiler emits one loadable ABI 2 module. `exe` is a thin launcher that
//! loads the adjacent module pair; `lib` is the embedding host library (static
//! archive or shared host library) with the generated module kept separate.
//! Both may be emitted together (D-109–D-112, M4.5 §6.3).
//!
//! Project builds resolve defaults from `stc.toml`; the manifest-free
//! `<file>...` bridge keeps the M4.5 defaults. Toolchain discovery follows
//! CLI > `STC_*` environment > manifest > built-in default
//! (CLI-and-Manifest §1.2).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use stc_codegen::Json;
use stc_diag::{DiagnosticSink, Severity};
use stc_driver::toolchain::system_link_args;
use stc_got::{Digest32, Manifest, Rename};
use stc_hir::HirCrate;
use stc_manifest::{ChannelRef, ConfigValue, EmitKind, LibType, OptLevel};
use stc_runtime::ethercat::config::EngineeringConfiguration;
use stc_span::{SourceMap, Span};

use crate::compat::CompatibilityReport;
use crate::report::{Log, Reporter, display_path, elapsed};

/// One requested artifact kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Emit {
    /// Textual LLVM IR.
    Ir,
    /// Object file.
    Obj,
    /// Loadable module and its manifest pair.
    Module,
    /// Thin host launcher.
    Exe,
    /// Embedding host library (runtime archive or shared library).
    Lib,
    /// Build metadata JSON.
    Metadata,
}

impl From<EmitKind> for Emit {
    fn from(kind: EmitKind) -> Self {
        match kind {
            EmitKind::Ir => Self::Ir,
            EmitKind::Obj => Self::Obj,
            EmitKind::Module => Self::Module,
            EmitKind::Exe => Self::Exe,
            EmitKind::Lib => Self::Lib,
            EmitKind::Metadata => Self::Metadata,
        }
    }
}

/// Parsed `stc run` options and overrides.
#[derive(Clone, Debug, Default)]
pub(crate) struct RunRequest {
    /// `--cycles`; `None` uses `[run].cycles`.
    pub cycles: Option<u64>,
    /// `--cycle-time`; `None` uses `[run].cycle-time`.
    pub cycle_time_ns: Option<u64>,
    /// `--io`.
    pub io: Option<String>,
    /// `--io-file`.
    pub io_file: Option<String>,
    /// `--state-file`.
    pub state_file: Option<String>,
    /// `--reset-retain`.
    pub reset_retain: bool,
    /// `--no-retain`.
    pub no_retain: bool,
    /// `--mock-clock`; advances without sleeping when present.
    pub mock_clock_ns: Option<u64>,
    /// `--rt`: opt-in real-time measurement mode (Linux, Windows, macOS).
    pub rt: bool,
    /// `--rt-priority`: Linux only.
    pub rt_priority: Option<u8>,
    /// `--rt-cpu`: Linux only.
    pub rt_cpu: Option<u32>,
    /// `--rt-metrics`.
    pub rt_metrics: Option<String>,
}

/// Project metadata settings copied from `stc.toml` into module metadata.
#[derive(Clone, Debug)]
pub(crate) struct ProjectSettings {
    /// `[retain].enabled`.
    pub retain_enabled: bool,
    /// `[retain].file`.
    pub retain_file: Option<String>,
    /// `[retain].on-mismatch`.
    pub retain_on_mismatch: &'static str,
    /// `[io].backend`.
    pub io_backend: String,
    /// `[io].file`.
    pub io_file: Option<String>,
    /// Declared devices.
    pub devices: Vec<stc_codegen::DeviceMetadata>,
    /// Project bindings.
    pub bindings: Vec<stc_codegen::ProjectBinding>,
    /// Embedded machine profile selected by `[io].config`.
    pub profile: Option<stc_codegen::IoProfileMetadata>,
    /// Embedded engineering configuration selected by `[io].engineering`.
    pub engineering: Option<stc_codegen::IoEngineeringMetadata>,
    /// Effective routes from the embedded profile.
    pub routes: Vec<stc_codegen::IoRoute>,
}

impl Default for ProjectSettings {
    fn default() -> Self {
        Self {
            retain_enabled: true,
            retain_file: None,
            retain_on_mismatch: "error",
            io_backend: "null".into(),
            io_file: None,
            devices: Vec::new(),
            bindings: Vec::new(),
            profile: None,
            engineering: None,
            routes: Vec::new(),
        }
    }
}

impl ProjectSettings {
    /// Builds the metadata settings from a parsed manifest.
    pub(crate) fn from_manifest(manifest: &stc_manifest::Manifest) -> Self {
        Self {
            retain_enabled: manifest.retain.enabled,
            retain_file: manifest.retain.file.clone(),
            retain_on_mismatch: manifest.retain.on_mismatch.as_str(),
            io_backend: manifest.io.backend.as_str().into(),
            io_file: manifest.io.file.clone(),
            devices: manifest
                .io
                .devices
                .iter()
                .map(|device| stc_codegen::DeviceMetadata {
                    name: device.name.clone(),
                    kind: device.kind.clone(),
                    config: device.config.as_ref().map(config_json),
                    channels: device
                        .channels
                        .iter()
                        .map(|channel| stc_codegen::ChannelMetadata {
                            name: channel.name.clone(),
                            direction: channel.direction.as_str().into(),
                            width: channel.width,
                        })
                        .collect(),
                })
                .collect(),
            bindings: manifest
                .io
                .bindings
                .iter()
                .map(|binding| stc_codegen::ProjectBinding {
                    variable: binding.variable.clone(),
                    device: binding.device.clone(),
                    channel: binding.channel.as_ref().map(|channel| match channel {
                        ChannelRef::Index(index) => stc_codegen::ProjectChannel::Index(*index),
                        ChannelRef::Name(name) => stc_codegen::ProjectChannel::Name(name.clone()),
                    }),
                    direction: binding.direction.map(|direction| direction.as_str().into()),
                })
                .collect(),
            profile: None,
            engineering: None,
            routes: Vec::new(),
        }
    }

    /// Loads `[io].config` and embeds the selected machine profile
    /// (IO-Routing-and-Backends §2.1–§2.3).
    ///
    /// The profile is read from the project root, parsed, and embedded with
    /// its effective routes. Profile device configuration is merged field by
    /// field over inline `[io.devices].config`; profile fields win.
    ///
    /// Returns the parsed profile, or an error after reporting diagnostics
    /// when the profile is missing, escapes the project root, cannot be read,
    /// or is invalid.
    pub(crate) fn embed_profile(
        &mut self,
        root_dir: &Path,
        manifest: &stc_manifest::Manifest,
        sources: &mut SourceMap,
        diagnostics: &mut DiagnosticSink,
    ) -> Result<Option<stc_manifest::Profile>, ()> {
        let loaded = match stc_manifest::load_project_profile(root_dir, manifest) {
            Ok(Some(loaded)) => loaded,
            Ok(None) => return Ok(None),
            Err(error) => {
                let file = sources.add_file(error.selected.clone(), String::new());
                diagnostics.error(error.code, error.message, Span::new(file, 0, 0));
                return Err(());
            }
        };
        let selected = loaded.selected;
        let text = loaded.text;
        let file = sources.add_file(selected.clone(), text.clone());
        let profile = match stc_manifest::parse_profile(&text, file) {
            Ok(profile) => profile,
            Err(errors) => {
                for diagnostic in errors {
                    diagnostics.push(diagnostic);
                }
                return Err(());
            }
        };
        if !validate_pdo_exposure(&profile, manifest, diagnostics) {
            return Err(());
        }

        let digest =
            stc_got::Digest32::from_bytes(stc_got::sha256::sha256(text.as_bytes())).to_hex();
        self.routes = profile
            .routes
            .iter()
            .map(|route| stc_codegen::IoRoute {
                source: io_route_endpoint(&route.source),
                sinks: route.sinks.iter().map(io_route_endpoint).collect(),
            })
            .collect();
        for device in &profile.devices {
            if let Some(declared) = self
                .devices
                .iter_mut()
                .find(|declared| declared.name == device.name)
            {
                declared.config = Some(merge_device_config(
                    declared.config.as_ref(),
                    &device.config,
                ));
            }
        }
        self.profile = Some(stc_codegen::IoProfileMetadata {
            path: selected,
            text,
            digest,
            devices: profile
                .devices
                .iter()
                .map(|device| device.name.clone())
                .collect(),
        });
        Ok(Some(profile))
    }

    /// Loads `[io].engineering` and embeds the durable EtherCAT engineering
    /// configuration (IO-Routing-and-Backends §2.2–§2.3, D-263, D-267).
    ///
    /// The engineering file is the authoring source; the selected machine
    /// profile is its projection. The build parses the document, validates it
    /// offline against the declared devices and their bound channels,
    /// cross-checks the selected-mode projection against the profile, and
    /// embeds the device identity, provenance and canonical digest the runtime
    /// compares to decide a cold download.
    ///
    /// Returns `false` after reporting diagnostics when the document is
    /// missing, escapes the project root, cannot be parsed, disagrees with the
    /// manifest, or fails validation.
    pub(crate) fn embed_engineering(
        &mut self,
        root_dir: &Path,
        manifest: &stc_manifest::Manifest,
        profile: Option<&stc_manifest::Profile>,
        sources: &mut SourceMap,
        diagnostics: &mut DiagnosticSink,
    ) -> bool {
        // A raw table alone cannot establish the object's access or type.
        let startup_devices: Vec<_> = self.devices.iter().filter(|device| {
            device.kind == "ethercat" && matches!(&device.config, Some(Json::Object(table))
                if table.get("startup").is_some_and(|value| !matches!(value, Json::Array(items) if items.is_empty())))
        }).collect();
        let loaded = match stc_manifest::load_project_engineering(root_dir, manifest) {
            Ok(Some(loaded)) => loaded,
            Ok(None) if startup_devices.is_empty() => return true,
            Ok(None) => {
                let file = sources.add_file("stc.toml", String::new());
                diagnostics.error("STC-E-PROJECT-009","EtherCAT startup operations require [io].engineering with accepted object metadata".to_owned(),Span::new(file,0,0));
                return false;
            }
            Err(error) => {
                let file = sources.add_file(error.selected.clone(), String::new());
                diagnostics.error(error.code, error.message, Span::new(file, 0, 0));
                return false;
            }
        };
        let selected = loaded.selected;
        let text = loaded.text;
        let file = sources.add_file(selected.clone(), text.clone());
        let origin = Span::new(file, 0, 0);
        let Some(profile) = profile else {
            diagnostics.error(
                "STC-E-PROJECT-009",
                "`[io].engineering` requires `[io].config`: the selected-mode projection \
                 carries the compiler-facing device tables"
                    .to_owned(),
                origin,
            );
            return false;
        };
        let configuration = match EngineeringConfiguration::parse(&text) {
            Ok(configuration) => configuration,
            Err(diagnostic) => {
                diagnostics.error(diagnostic.code, diagnostic.message(), origin);
                return false;
            }
        };
        for device in &configuration.devices {
            match manifest
                .io
                .devices
                .iter()
                .find(|declared| declared.name == device.name)
            {
                Some(declared) if declared.kind == "ethercat" => {}
                Some(declared) => {
                    diagnostics.error(
                        "STC-E-PROJECT-009",
                        format!(
                            "engineering device `{}` is declared in `stc.toml` with kind `{}`; \
                             expected `ethercat`",
                            device.name, declared.kind
                        ),
                        origin,
                    );
                    return false;
                }
                None => {
                    diagnostics.error(
                        "STC-E-PROJECT-009",
                        format!(
                            "engineering device `{}` is not declared in `[[io.devices]]`",
                            device.name
                        ),
                        origin,
                    );
                    return false;
                }
            }
        }
        let bound: BTreeMap<String, Vec<String>> = manifest
            .io
            .devices
            .iter()
            .map(|device| {
                (
                    device.name.clone(),
                    device
                        .channels
                        .iter()
                        .map(|channel| channel.name.clone())
                        .collect(),
                )
            })
            .collect();
        let cycle_ns = manifest
            .run
            .cycle_time
            .map_or(1_000_000, stc_manifest::DurationNs::as_nanos);
        let report = configuration.validate(|_| None, &bound, cycle_ns);
        if !report.is_valid() {
            for diagnostic in &report.diagnostics {
                diagnostics.error(diagnostic.code, diagnostic.message(), origin);
            }
            return false;
        }
        for device in startup_devices {
            let Some(configured) = configuration.devices.iter().find(|d| d.name == device.name)
            else {
                diagnostics.error(
                    "STC-E-PROJECT-009",
                    format!("device `{}` has no engineering startup plan", device.name),
                    origin,
                );
                return false;
            };
            let mode = configured.selected_mode().expect("validated selected mode");
            if mode.startup.is_empty()
                || configured
                    .esi
                    .as_ref()
                    .and_then(|esi| esi.objects.as_ref())
                    .is_none()
            {
                diagnostics.error("STC-E-PROJECT-009",format!("device `{}` requires a startup plan with checked object metadata. Run stc ethercat config save --config {selected} --esi-dir <library> and re-project",device.name),origin);
                return false;
            }
            for op in &mode.startup {
                if let Err(reason) = op.check_igh() {
                    diagnostics.error(
                        "STC-E-PROJECT-009",
                        format!(
                            "device `{}` startup `{}` at 0x{:04x}:{} cannot run. {reason}",
                            device.name, op.id, op.index, op.subindex
                        ),
                        origin,
                    );
                    return false;
                }
            }
        }
        match crate::ethercat::projection_differences(&configuration, profile) {
            Ok(differences) if differences.is_empty() => {}
            Ok(differences) => {
                for difference in differences {
                    diagnostics.error(
                        "STC-E-PROJECT-009",
                        format!(
                            "profile device `{}` `{}` is `{}` but the engineering projection is \
                             `{}`; re-project the profile from `{selected}`",
                            difference.device,
                            difference.field,
                            difference.observed,
                            difference.expected
                        ),
                        origin,
                    );
                }
                return false;
            }
            Err(diagnostic) => {
                diagnostics.error(diagnostic.code, diagnostic.message(), origin);
                return false;
            }
        }
        let digest = stc_got::Digest32::from_bytes(stc_got::sha256::sha256(
            configuration.to_text().as_bytes(),
        ))
        .to_hex();
        self.engineering = Some(stc_codegen::IoEngineeringMetadata {
            path: selected,
            protocol: stc_runtime::ethercat::config::CONFIG_PROTOCOL.to_owned(),
            digest,
            devices: configuration
                .devices
                .iter()
                .map(|device| stc_codegen::EngineeringDeviceMetadata {
                    name: device.name.clone(),
                    position: device.position,
                    vendor: device.identity.vendor_id,
                    product: device.identity.product_code,
                    revision: device.identity.revision,
                    serial: device.serial,
                    alias: device.alias,
                    esi_source: device.esi.as_ref().map(|esi| esi.source.clone()),
                    esi_digest: device.esi.as_ref().map(|esi| esi.digest.clone()),
                    selected: device.selected.clone(),
                })
                .collect(),
        });
        true
    }
}

/// A channel slice occupied inside one PDO entry: `(bit, end, channel)`.
type EntrySpans<'a> = BTreeMap<(u32, u8), Vec<(u32, u32, &'a str)>>;

/// Validates declared device channels against the profile's PDO exposure
/// (IO-Routing-and-Backends §2.2, D-273).
///
/// The profile is the compiler-facing projection of the selected mode, so its
/// `pdo-channels` are the post-remap process image. Every declared channel
/// must map to exactly one exposure with the same direction and slice width,
/// and the slice must be byte-aligned, inside its entry and non-overlapping.
/// These are the rules the runtime applies at cold start
/// (`STC-E-IO-ETH-007`); catching them at build time is
/// `STC-E-PROJECT-014`.
fn validate_pdo_exposure(
    profile: &stc_manifest::Profile,
    manifest: &stc_manifest::Manifest,
    diagnostics: &mut DiagnosticSink,
) -> bool {
    let mut valid = true;
    for device in &profile.devices {
        let Some(declared) = manifest
            .io
            .devices
            .iter()
            .find(|declared| declared.name == device.name)
        else {
            continue;
        };
        if declared.kind == "ethercat" {
            for (index, subindex, bits) in stc_manifest::pdo_entry_widths(&device.config) {
                let reason = if bits > u32::from(u8::MAX) {
                    "IgH uses an 8-bit PDO entry length and cannot represent more than 255 bits"
                } else {
                    continue;
                };
                valid = false;
                diagnostics.error(
                    "STC-E-PROJECT-014",
                    format!("device `{}` PDO entry 0x{index:04x}:{subindex} is {bits} bits. {reason}. Select a compatible mapping before building", device.name),
                    device.span,
                );
            }
        }
        let exposures = stc_manifest::pdo_channel_exposures(&device.config);
        if exposures.is_empty() {
            continue;
        }
        let mut spans: EntrySpans<'_> = BTreeMap::new();
        for exposure in &exposures {
            let Some(channel) = declared
                .channels
                .iter()
                .find(|channel| channel.name == exposure.name)
            else {
                valid = false;
                diagnostics.error(
                    "STC-E-PROJECT-014",
                    format!(
                        "profile device `{}` maps channel `{}`, which is not declared in \
                         `[[io.devices.channels]]`",
                        device.name, exposure.name
                    ),
                    device.span,
                );
                continue;
            };
            if exposure
                .direction
                .is_some_and(|direction| direction != channel.direction.as_str())
            {
                valid = false;
                diagnostics.error(
                    "STC-E-PROJECT-014",
                    format!(
                        "profile device `{}` channel `{}` is exposed as {} but declared as {}",
                        device.name,
                        channel.name,
                        exposure.direction.unwrap_or("unknown"),
                        channel.direction.as_str()
                    ),
                    device.span,
                );
            }
            let width = exposure.width.unwrap_or(channel.width);
            if exposure.width.is_some_and(|width| width != channel.width) {
                valid = false;
                diagnostics.error(
                    "STC-E-PROJECT-014",
                    format!(
                        "profile device `{}` channel `{}` is a {width}-bit PDO slice but \
                         `stc.toml` declares {} bits",
                        device.name, channel.name, channel.width
                    ),
                    device.span,
                );
            }
            if !matches!(width, 1 | 8 | 16 | 32 | 64) {
                valid = false;
                diagnostics.error(
                    "STC-E-PROJECT-014",
                    format!(
                        "profile device `{}` channel `{}` is {width} bits wide; expected 1, 8, \
                         16, 32, or 64",
                        device.name, channel.name
                    ),
                    device.span,
                );
                continue;
            }
            let Some(end) = exposure.bit.checked_add(width) else {
                valid = false;
                diagnostics.error(
                    "STC-E-PROJECT-014",
                    format!(
                        "profile device `{}` channel `{}` bit range overflows",
                        device.name, channel.name
                    ),
                    device.span,
                );
                continue;
            };
            if end > exposure.entry_bits {
                valid = false;
                diagnostics.error(
                    "STC-E-PROJECT-014",
                    format!(
                        "profile device `{}` channel `{}` does not fit inside PDO entry \
                         `0x{:04x}:{}`",
                        device.name, channel.name, exposure.entry_index, exposure.entry_subindex
                    ),
                    device.span,
                );
                continue;
            }
            if width > 1 && exposure.bit % 8 != 0 {
                valid = false;
                diagnostics.error(
                    "STC-E-PROJECT-014",
                    format!(
                        "profile device `{}` channel `{}` with width {width} is not byte-aligned \
                         in its PDO entry",
                        device.name, channel.name
                    ),
                    device.span,
                );
            }
            let occupied = spans
                .entry((exposure.entry_index, exposure.entry_subindex))
                .or_default();
            if let Some((_, _, other)) = occupied
                .iter()
                .find(|(start, other_end, _)| exposure.bit < *other_end && *start < end)
            {
                valid = false;
                diagnostics.error(
                    "STC-E-PROJECT-014",
                    format!(
                        "profile device `{}` channels `{}` and `{other}` overlap inside PDO entry \
                         `0x{:04x}:{}`",
                        device.name, channel.name, exposure.entry_index, exposure.entry_subindex
                    ),
                    device.span,
                );
            }
            occupied.push((exposure.bit, end, exposure.name.as_str()));
        }
        let mut mapped = BTreeSet::new();
        for exposure in &exposures {
            mapped.insert(exposure.name.as_str());
        }
        for channel in &declared.channels {
            if !mapped.contains(channel.name.as_str()) {
                valid = false;
                diagnostics.error(
                    "STC-E-PROJECT-014",
                    format!(
                        "profile device `{}` declares channel `{}` with no `pdo-channels` \
                         mapping in the selected mode",
                        device.name, channel.name
                    ),
                    device.span,
                );
            }
        }
    }
    valid
}

/// Converts a parsed profile endpoint into the codegen route endpoint.
fn io_route_endpoint(endpoint: &stc_manifest::ProfileEndpoint) -> stc_codegen::IoRouteEndpoint {
    use stc_manifest::ProfileEndpoint;
    match endpoint {
        ProfileEndpoint::PhysicalInput {
            device,
            channel,
            span,
        } => stc_codegen::IoRouteEndpoint::PhysicalInput {
            device: device.clone(),
            channel: channel.clone(),
            span: *span,
        },
        ProfileEndpoint::PhysicalOutput {
            device,
            channel,
            span,
        } => stc_codegen::IoRouteEndpoint::PhysicalOutput {
            device: device.clone(),
            channel: channel.clone(),
            span: *span,
        },
        ProfileEndpoint::PlcInput { variable, span, .. } => {
            stc_codegen::IoRouteEndpoint::PlcInput {
                variable: variable.clone(),
                span: *span,
            }
        }
        ProfileEndpoint::PlcOutput { variable, span, .. } => {
            stc_codegen::IoRouteEndpoint::PlcOutput {
                variable: variable.clone(),
                span: *span,
            }
        }
    }
}

/// Merges profile device configuration over inline configuration, field by
/// field at the top level (IO-Routing-and-Backends §2.3).
fn merge_device_config(inline: Option<&Json>, profile: &ConfigValue) -> Json {
    let overlay = config_json(profile);
    match (inline, overlay) {
        (Some(Json::Object(base)), Json::Object(overlay)) if !overlay.is_empty() => {
            let mut merged = base.clone();
            for (key, value) in overlay {
                merged.insert(key, value);
            }
            Json::Object(merged)
        }
        (Some(base), Json::Object(overlay)) if overlay.is_empty() => base.clone(),
        (_, overlay) => overlay,
    }
}

/// Converts an opaque manifest TOML value into canonical metadata JSON.
fn config_json(value: &ConfigValue) -> Json {
    match value {
        ConfigValue::String(value) => Json::String(value.clone()),
        ConfigValue::Integer(value) => Json::Number(i128::from(*value)),
        ConfigValue::Float(value) if value.is_finite() => Json::Float(*value),
        // JSON has no NaN/infinity; keep the TOML spelling as a string so the
        // opaque device configuration stays valid JSON.
        ConfigValue::Float(value) => Json::String(if value.is_nan() {
            "nan".into()
        } else if value.is_sign_positive() {
            "inf".into()
        } else {
            "-inf".into()
        }),
        ConfigValue::Boolean(value) => Json::Bool(*value),
        ConfigValue::Datetime(value) => Json::String(value.clone()),
        ConfigValue::Array(values) => Json::Array(values.iter().map(config_json).collect()),
        ConfigValue::Table(values) => Json::Object(
            values
                .iter()
                .map(|(key, value)| (key.clone(), config_json(value)))
                .collect(),
        ),
    }
}

/// The selected debug/release build form (Debug and Monitoring §17).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BuildMode {
    /// Debug form: debug information and checkpoint hooks.
    Debug,
    /// Optimised, stripped, hook-free form.
    Release,
}

impl BuildMode {
    /// Returns the mode spelling used by diagnostics and metadata summaries.
    #[must_use]
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Debug => "debug",
            Self::Release => "release",
        }
    }

    /// Returns whether this is the release form.
    #[must_use]
    pub(crate) const fn is_release(self) -> bool {
        matches!(self, Self::Release)
    }
}

/// Returns the default out-dir for a build mode, relative to the project root.
#[must_use]
pub(crate) const fn default_out_dir(mode: BuildMode) -> &'static str {
    match mode {
        BuildMode::Debug => "target/stc/debug",
        BuildMode::Release => "target/stc/release",
    }
}

/// Parsed project build settings and CLI overrides.
#[derive(Clone, Debug)]
pub(crate) struct Request {
    /// `--name` or the default from the first input or `[package].name`.
    pub name: Option<String>,
    /// Requested artifacts; empty selects the manifest/default.
    pub emit: BTreeSet<Emit>,
    /// `--out-dir`.
    pub out_dir: Option<String>,
    /// Whether the out-dir came from `--out-dir` or `[build].out-dir`, as
    /// opposed to the mode default. Explicit directories are used verbatim
    /// and may not mix debug and release artifacts.
    pub out_dir_explicit: bool,
    /// `--target`.
    pub target: Option<String>,
    /// `--clang`.
    pub clang: Option<String>,
    /// `--runtime`.
    pub runtime: Option<String>,
    /// `--got-manifest`.
    pub got_manifest: Option<String>,
    /// `--cold`.
    pub cold: bool,
    /// `--rename old=new`.
    pub renames: Vec<(String, String)>,
    /// `--allow-untracked-removal`.
    pub allow_untracked_removal: bool,
    /// `--relaxed` or `[build].syntax = "relaxed"`.
    pub relaxed: bool,
    /// An explicit CLI mode (`--debug`/`--release`), before manifest
    /// precedence is applied.
    pub mode_override: Option<BuildMode>,
    /// Resolved debug form: debug information and checkpoint hooks.
    pub debug: bool,
    /// Resolved release form: optimised, stripped, and hook-free.
    pub release: bool,
    /// Whether this is a test build (`stc test`): emit the test-host launcher
    /// and the host ABI 2.2 test-clock import.
    pub test_build: bool,
    /// Whether this test build keeps debug hooks, debug information, and the
    /// frame sidecar for a per-test debug session. Ordinary `stc test`
    /// artifacts leave this unset and stay hook-free.
    pub test_debug: bool,
    /// Statement coverage instrumentation for this test build (WL-10).
    pub coverage: Option<stc_codegen::CoverageOptions>,
    /// Effective `[build].opt-level`.
    pub opt_level: OptLevel,
    /// Whether `[build].opt-level` was explicitly present; absent levels use
    /// the mode default (0 for debug, 2 for release).
    pub opt_level_explicit: bool,
    /// `[build].lib-type`.
    pub lib_type: LibType,
    /// `[build].target`.
    pub manifest_target: Option<String>,
    /// `[build].clang`.
    pub manifest_clang: Option<String>,
    /// `[build].runtime`.
    pub manifest_runtime: Option<String>,
    /// Project metadata settings.
    pub project: ProjectSettings,
    /// `stc run` options.
    pub run: RunRequest,
}

impl Request {
    /// Records the selected mode as the resolved debug/release flags.
    pub(crate) fn apply_mode(&mut self, mode: BuildMode) {
        self.mode_override = Some(mode);
        self.debug = !mode.is_release();
        self.release = mode.is_release();
    }
}

impl Default for Request {
    fn default() -> Self {
        Self {
            name: None,
            emit: BTreeSet::new(),
            out_dir: None,
            out_dir_explicit: false,
            target: None,
            clang: None,
            runtime: None,
            got_manifest: None,
            cold: false,
            renames: Vec::new(),
            allow_untracked_removal: false,
            relaxed: false,
            mode_override: None,
            debug: false,
            release: false,
            test_build: false,
            test_debug: false,
            coverage: None,
            opt_level: OptLevel::O0,
            opt_level_explicit: false,
            lib_type: LibType::Static,
            manifest_target: None,
            manifest_clang: None,
            manifest_runtime: None,
            project: ProjectSettings::default(),
            run: RunRequest::default(),
        }
    }
}

/// A generated module projection ready for artifact emission.
pub(crate) struct Generated {
    /// Resolved output directory.
    pub out_dir: PathBuf,
    /// Resolved target triple.
    pub target_triple: String,
    /// Loadable module file name.
    pub module_file: String,
    /// Code generation output.
    pub output: stc_codegen::Output,
}

/// Runs code generation and artifact emission for the manifest-free bridge.
pub(crate) fn run(
    request: &Request,
    hir: &HirCrate,
    paths: &[String],
    source_map: &SourceMap,
    diagnostics: &mut DiagnosticSink,
    reporter: &mut Reporter,
    log: Log,
) -> u8 {
    let name = match request.name.clone() {
        Some(name) => name,
        None => default_name(paths),
    };
    if name.is_empty() || name.contains(['/', '\\']) {
        return usage_error(reporter, "artifact name must be a non-empty file name");
    }
    let sources = paths.to_vec();
    let mut source_bytes = Vec::new();
    for path in paths {
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) => {
                return artifact_error(reporter, &format!("cannot read `{path}`: {error}"));
            }
        };
        source_bytes.push((path.clone(), bytes));
    }
    let fingerprint = match stc_codegen::module::source_fingerprint(&source_bytes) {
        Ok(fingerprint) => fingerprint,
        Err(error) => {
            return artifact_error(
                reporter,
                &format!("cannot fingerprint sources: {}", error.message),
            );
        }
    };
    finish(
        request,
        hir,
        name,
        &sources,
        None,
        source_map,
        fingerprint,
        diagnostics,
        reporter,
        log,
    )
}

/// Runs code generation and artifact emission for a project build.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_project(
    request: &Request,
    hir: &HirCrate,
    name: &str,
    sources: &[String],
    source_paths: &[String],
    source_map: &SourceMap,
    fingerprint: Digest32,
    diagnostics: &mut DiagnosticSink,
    reporter: &mut Reporter,
    log: Log,
) -> u8 {
    if name.is_empty() || name.contains(['/', '\\']) {
        return usage_error(reporter, "artifact name must be a non-empty file name");
    }
    finish(
        request,
        hir,
        name.to_owned(),
        sources,
        Some(source_paths),
        source_map,
        fingerprint,
        diagnostics,
        reporter,
        log,
    )
}

/// Generates the module projection for `metadata` without writing artifacts.
#[allow(clippy::too_many_arguments)]
pub(crate) fn generate_project(
    request: &Request,
    hir: &HirCrate,
    name: &str,
    sources: &[String],
    source_paths: &[String],
    source_map: &SourceMap,
    fingerprint: Digest32,
    diagnostics: &mut DiagnosticSink,
    reporter: &mut Reporter,
    log: Log,
) -> Result<Generated, u8> {
    if name.is_empty() || name.contains(['/', '\\']) {
        return Err(usage_error(
            reporter,
            "artifact name must be a non-empty file name",
        ));
    }
    generate(
        request,
        hir,
        name,
        sources,
        Some(source_paths),
        source_map,
        fingerprint,
        diagnostics,
        reporter,
        log,
    )
}

#[allow(clippy::too_many_arguments)]
fn finish(
    request: &Request,
    hir: &HirCrate,
    name: String,
    sources: &[String],
    source_paths: Option<&[String]>,
    source_map: &SourceMap,
    fingerprint: Digest32,
    diagnostics: &mut DiagnosticSink,
    reporter: &mut Reporter,
    log: Log,
) -> u8 {
    let generated = match generate(
        request,
        hir,
        &name,
        sources,
        source_paths,
        source_map,
        fingerprint,
        diagnostics,
        reporter,
        log,
    ) {
        Ok(generated) => generated,
        Err(code) => return code,
    };
    emit(request, &name, &generated, reporter, log)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn generate(
    request: &Request,
    hir: &HirCrate,
    name: &str,
    sources: &[String],
    source_paths: Option<&[String]>,
    source_map: &SourceMap,
    fingerprint: Digest32,
    diagnostics: &mut DiagnosticSink,
    reporter: &mut Reporter,
    log: Log,
) -> Result<Generated, u8> {
    let out_dir = PathBuf::from(request.out_dir.clone().unwrap_or_else(|| {
        default_out_dir(if request.release {
            BuildMode::Release
        } else {
            BuildMode::Debug
        })
        .into()
    }));
    let target = effective_target(request);
    let target_triple = target.clone().unwrap_or_else(stc_codegen::host_triple);
    let baseline = match &request.got_manifest {
        Some(path) => match read_baseline(Path::new(path)) {
            Ok(manifest) => Some(manifest),
            Err(message) => return Err(artifact_error(reporter, &message)),
        },
        None => None,
    };
    // GOT keys and field paths are normalized to ASCII uppercase, so a
    // source-level history entry such as `Main.Speed` matches the engine's
    // `APP::MAIN.RATE#...` keys.
    let renames: Vec<Rename> = request
        .renames
        .iter()
        .map(|(old, new)| {
            Rename::new(
                old.to_ascii_uppercase().as_str(),
                new.to_ascii_uppercase().as_str(),
            )
        })
        .collect();
    if !renames.is_empty() && (baseline.is_none() || request.cold) {
        reporter.plain(
            "STC-W-PROJECT-002",
            Severity::Warning,
            "the rename history has no active baseline; renamed keys receive fresh GotIds",
        );
    }

    let mode = if request.emit.contains(&Emit::Lib) && !request.emit.contains(&Emit::Exe) {
        stc_codegen::Mode::Library
    } else {
        stc_codegen::Mode::Executable
    };
    let options = stc_codegen::Options {
        artifact_name: name,
        // Only an explicitly configured target emits a `target triple` line;
        // the resolved host triple still drives layouts and file names.
        target: target.as_deref(),
        debug: request.debug,
        emit_metadata: request.emit.contains(&Emit::Metadata),
        mode,
        relaxed: request.relaxed,
        release: request.release,
        sources,
        source_paths,
        source_map: Some(source_map),
        module: stc_codegen::ModuleBuildOptions {
            compiler_version: format!("stc {}", env!("CARGO_PKG_VERSION")),
            source_fingerprint: fingerprint,
            baseline: baseline.as_ref(),
            cold: request.cold,
            allow_untracked_removal: request.allow_untracked_removal,
            renames,
        },
        project: stc_codegen::ProjectOptions {
            retain: stc_codegen::RetainMetadataOptions {
                enabled: request.project.retain_enabled,
                file: request.project.retain_file.clone(),
                on_mismatch: request.project.retain_on_mismatch,
            },
            io: stc_codegen::IoMetadataOptions {
                backend: request.project.io_backend.clone(),
                file: request.project.io_file.clone(),
                devices: request.project.devices.clone(),
                bindings: request.project.bindings.clone(),
                profile: request.project.profile.clone(),
                engineering: request.project.engineering.clone(),
                routes: request.project.routes.clone(),
            },
        },
        test_build: request.test_build,
        test_debug: request.test_debug,
        coverage: request.coverage.clone(),
    };
    let codegen_start = Instant::now();
    let output = match stc_codegen::generate(hir, &options) {
        Ok(output) => output,
        Err(errors) => {
            let mut internal = false;
            let mut project = false;
            for error in errors {
                match error {
                    stc_codegen::CodegenError::Unsupported {
                        code,
                        message,
                        span,
                    } if span.start == 0 && span.end == 0 => {
                        project |= code.starts_with("STC-E-PROJECT-");
                        reporter.plain(code, Severity::Error, &message);
                    }
                    stc_codegen::CodegenError::Unsupported {
                        code,
                        message,
                        span,
                    } => {
                        project |= code.starts_with("STC-E-PROJECT-");
                        diagnostics.error(code, message, span);
                    }
                    stc_codegen::CodegenError::Internal { message } => {
                        reporter.plain(
                            stc_codegen::codes::CODEGEN_INTERNAL,
                            Severity::Error,
                            &message,
                        );
                        internal = true;
                    }
                }
            }
            return Err(if internal {
                3
            } else if project {
                2
            } else {
                1
            });
        }
    };
    log.info(format!("codegen {}", elapsed(codegen_start)));

    let mut plan_error = false;
    for diagnostic in &output.got.diagnostics {
        // Test artifacts are deliberately cold-layout and never deployed; the
        // missing-baseline warning is expected noise for `stc test`.
        if request.test_build && !diagnostic.is_error() && diagnostic.code == "STC-W-MANIFEST-001" {
            continue;
        }
        let severity = if diagnostic.is_error() {
            plan_error = true;
            Severity::Error
        } else {
            Severity::Warning
        };
        reporter.plain(diagnostic.code, severity, &diagnostic.message);
    }
    if plan_error {
        return Err(1);
    }
    if !output.got.is_deployable() {
        reporter.plain(
            "STC-E-MANIFEST-004",
            Severity::Error,
            "the module artifacts are not deployable",
        );
        return Err(1);
    }
    if let Some(baseline) = &baseline
        && !request.cold
    {
        let report = CompatibilityReport::new(&output.got.manifest, Some(baseline));
        report.print(reporter, log);
    }
    let module_file = module_file_name(name, &target_triple, output.got.manifest.header.build_id);
    Ok(Generated {
        out_dir,
        target_triple,
        module_file,
        output,
    })
}

pub(crate) fn emit(
    request: &Request,
    name: &str,
    generated: &Generated,
    reporter: &mut Reporter,
    log: Log,
) -> u8 {
    let emit = &request.emit;
    let out_dir = &generated.out_dir;
    if let Err(error) = std::fs::create_dir_all(out_dir) {
        return artifact_error(
            reporter,
            &format!(
                "cannot create output directory `{}`: {error}",
                out_dir.display()
            ),
        );
    }
    if request.out_dir_explicit
        && let Some(existing) = existing_build_modes(out_dir)
            .into_iter()
            .find(|release| *release != request.release)
    {
        let existing = if existing { "release" } else { "debug" };
        reporter.plain(
            "STC-E-PROJECT-010",
            Severity::Error,
            &format!(
                "out-dir `{}` contains {existing} artifacts; debug and release builds must use \
                 distinct output directories",
                out_dir.display()
            ),
        );
        return 2;
    }
    let target_triple = &generated.target_triple;
    let output = &generated.output;
    let opt_level = effective_opt_level(request);

    let needs_ir = emit.iter().any(|kind| {
        matches!(
            kind,
            Emit::Ir | Emit::Obj | Emit::Module | Emit::Exe | Emit::Lib
        )
    });
    let ir_path = out_dir.join(format!("{name}.ll"));
    if needs_ir && let Err(error) = std::fs::write(&ir_path, &output.module) {
        return artifact_error(
            reporter,
            &format!("cannot write `{}`: {error}", ir_path.display()),
        );
    }
    if needs_ir {
        log.detail(format!("ir {}", display_path(&ir_path)));
    }

    let needs_metadata = emit
        .iter()
        .any(|kind| matches!(kind, Emit::Metadata | Emit::Module | Emit::Exe | Emit::Lib));
    if needs_metadata {
        let mut metadata = output.metadata.clone();
        metadata.module_file = generated.module_file.clone();
        let metadata_path = out_dir.join(format!("{name}.stc-meta.json"));
        if let Err(error) = std::fs::write(&metadata_path, metadata.to_json().render_pretty()) {
            return artifact_error(
                reporter,
                &format!("cannot write `{}`: {error}", metadata_path.display()),
            );
        }
    }

    let needs_pair = emit
        .iter()
        .any(|kind| matches!(kind, Emit::Module | Emit::Exe | Emit::Lib));
    if needs_pair {
        let json_path = out_dir.join(format!("{name}.stc-got.json"));
        if let Err(error) = std::fs::write(&json_path, &output.got.manifest_json) {
            return artifact_error(
                reporter,
                &format!("cannot write `{}`: {error}", json_path.display()),
            );
        }
        let binary_path = out_dir.join(format!("{name}.stc-got.bin"));
        if let Err(error) = std::fs::write(&binary_path, &output.got.manifest_binary) {
            return artifact_error(
                reporter,
                &format!("cannot write `{}`: {error}", binary_path.display()),
            );
        }
    }

    let needs_clang = emit
        .iter()
        .any(|kind| matches!(kind, Emit::Obj | Emit::Module | Emit::Exe | Emit::Lib));
    if !needs_clang {
        log.info(format!("artifacts {}", display_path(out_dir)));
        return 0;
    }
    if emit.contains(&Emit::Exe)
        && let Some(target) = effective_target(request)
        && !is_host_triple(&target)
    {
        return usage_error(
            reporter,
            &format!("cross-target executables are not supported (`{target}`)"),
        );
    }
    if emit.contains(&Emit::Lib)
        && let Some(target) = effective_target(request)
        && !is_host_triple(&target)
    {
        return usage_error(
            reporter,
            &format!("cross-target embedding libraries are not supported (`{target}`)"),
        );
    }
    let clang = match find_clang(request) {
        Ok(clang) => clang,
        Err(message) => return toolchain_error(reporter, "STC-E-BUILD-001", &message),
    };
    let mut clang_time = Duration::ZERO;
    let object_path = out_dir.join(format!("{name}.o"));
    let pic = !target_triple.contains("windows");
    let start = Instant::now();
    if let Err(message) = compile_ir(
        &clang,
        &ir_path,
        &object_path,
        effective_target(request).as_deref(),
        &generated.target_triple,
        pic,
        request.debug,
        opt_level,
        log,
    ) {
        return build_failure(reporter, &message, &ir_path);
    }
    clang_time += start.elapsed();
    if needs_pair
        && request.debug
        && !request.release
        && (!request.test_build || request.test_debug)
        && !output.frames.is_empty()
        && let Some(debug) = &output.metadata.debug
    {
        let target = stc_codegen::resolve_target(Some(target_triple));
        let extract = crate::frames::ExtractRequest {
            object: &object_path,
            clang: &clang,
            target_triple,
            build_id: &debug.build_id,
            pointer_width: target.pointer_width,
            hints: &output.frames,
        };
        if let Some(table) = crate::frames::extract(&extract) {
            let frames_path = out_dir.join(format!("{name}.stc-frames.json"));
            if let Err(error) = std::fs::write(&frames_path, table) {
                return artifact_error(
                    reporter,
                    &format!("cannot write `{}`: {error}", frames_path.display()),
                );
            }
            log.detail(format!("frames {}", display_path(&frames_path)));
        }
    }
    if emit.contains(&Emit::Obj)
        && !needs_pair
        && !emit.contains(&Emit::Exe)
        && !emit.contains(&Emit::Lib)
    {
        log.info(format!("clang {}", duration(clang_time)));
        log.info(format!("artifacts {}", display_path(out_dir)));
        return 0;
    }

    if needs_pair {
        let module_path = out_dir.join(&generated.module_file);
        let start = Instant::now();
        if let Err(message) = link_module(
            &clang,
            &object_path,
            &module_path,
            effective_target(request).as_deref(),
            log,
        ) {
            return build_failure(reporter, &message, &ir_path);
        }
        if target_triple.contains("apple-darwin")
            && let Err(message) = normalize_macho_uuid(&module_path)
        {
            return artifact_error(reporter, &message);
        }
        if request.release
            && let Err(message) = strip_release_artifact(&clang, &module_path, log)
        {
            return toolchain_error(reporter, "STC-E-BUILD-001", &message);
        }
        clang_time += start.elapsed();
    }
    if emit.contains(&Emit::Lib) {
        let kind = RuntimeKind::from(request.lib_type);
        let runtime = match find_runtime(request, kind, request.release) {
            Ok(runtime) => runtime,
            Err(message) => return toolchain_error(reporter, "STC-E-BUILD-003", &message),
        };
        let library_path = out_dir.join(lib_name(name, request.lib_type));
        if let Err(error) = std::fs::copy(&runtime, &library_path) {
            return artifact_error(
                reporter,
                &format!(
                    "cannot write embedding host library `{}`: {error}",
                    library_path.display()
                ),
            );
        }
        if request.release
            && let Err(message) = strip_release_artifact(&clang, &library_path, log)
        {
            return toolchain_error(reporter, "STC-E-BUILD-001", &message);
        }
    }
    if emit.contains(&Emit::Exe) {
        let runtime = match find_runtime(request, RuntimeKind::Static, request.release) {
            Ok(runtime) => runtime,
            Err(message) => return toolchain_error(reporter, "STC-E-BUILD-003", &message),
        };
        let launcher_ir = if request.test_build {
            stc_codegen::generate_test_launcher(
                name,
                &generated.module_file,
                effective_target(request).as_deref(),
            )
        } else {
            stc_codegen::generate_launcher(
                name,
                &generated.module_file,
                effective_target(request).as_deref(),
            )
        };
        let launcher_ir_path = out_dir.join(format!("{name}-launcher.ll"));
        if let Err(error) = std::fs::write(&launcher_ir_path, &launcher_ir) {
            return artifact_error(
                reporter,
                &format!("cannot write `{}`: {error}", launcher_ir_path.display()),
            );
        }
        log.detail(format!("ir {}", display_path(&launcher_ir_path)));
        let launcher_object = out_dir.join(format!("{name}-launcher.o"));
        let start = Instant::now();
        if let Err(message) = compile_ir(
            &clang,
            &launcher_ir_path,
            &launcher_object,
            effective_target(request).as_deref(),
            &generated.target_triple,
            false,
            false,
            opt_level,
            log,
        ) {
            return build_failure(reporter, &message, &launcher_ir_path);
        }
        let exe_path = out_dir.join(exe_name(name));
        if let Err(message) = link_exe(
            &clang,
            &launcher_object,
            &runtime,
            &exe_path,
            effective_target(request).as_deref(),
            log,
        ) {
            return build_failure(reporter, &message, &launcher_ir_path);
        }
        if target_triple.contains("apple-darwin")
            && let Err(message) = normalize_macho_uuid(&exe_path)
        {
            return artifact_error(reporter, &message);
        }
        if request.release
            && let Err(message) = strip_release_artifact(&clang, &exe_path, log)
        {
            return toolchain_error(reporter, "STC-E-BUILD-001", &message);
        }
        clang_time += start.elapsed();
    }
    log.info(format!("clang {}", duration(clang_time)));
    log.info(format!("artifacts {}", display_path(out_dir)));
    0
}

/// Builds the stable artifact file name for one emit kind.
#[must_use]
pub(crate) fn artifact_file(
    kind: Emit,
    name: &str,
    module_file: &str,
    lib_type: LibType,
) -> String {
    match kind {
        Emit::Ir => format!("{name}.ll"),
        Emit::Obj => format!("{name}.o"),
        Emit::Module => module_file.to_owned(),
        Emit::Exe => exe_name(name),
        Emit::Lib => lib_name(name, lib_type),
        Emit::Metadata => format!("{name}.stc-meta.json"),
    }
}

/// Returns the `stc metadata` emit-kind spelling.
#[must_use]
pub(crate) const fn emit_kind(kind: Emit) -> &'static str {
    match kind {
        Emit::Ir => "ir",
        Emit::Obj => "obj",
        Emit::Module => "module",
        Emit::Exe => "exe",
        Emit::Lib => "lib",
        Emit::Metadata => "metadata",
    }
}

fn effective_opt_level(request: &Request) -> OptLevel {
    if request.opt_level_explicit {
        request.opt_level
    } else if request.release {
        OptLevel::O2
    } else {
        OptLevel::O0
    }
}

/// Finds every paired manifest in an explicit out-dir and returns the build
/// form each records (`true` for release). Malformed or unrelated JSON is
/// ignored; this check only guards against a supported debug set being
/// overwritten by a release set, or the reverse.
fn existing_build_modes(out_dir: &Path) -> Vec<bool> {
    let Ok(entries) = std::fs::read_dir(out_dir) else {
        return Vec::new();
    };
    let mut modes = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if !path.is_file() {
            continue;
        }
        if name.ends_with(".stc-got.json") {
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let Ok(manifest) = Manifest::decode_json(&text) else {
                continue;
            };
            modes.push(manifest.header.generator_flags & (1 << 1) != 0);
        } else if name.ends_with(".stc-meta.json") {
            // Emit sets that contain metadata but no paired manifest still
            // identify their mode: every debug-form sidecar carries the
            // additive debug object, and release sidecars never do.
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let Ok(root) = stc_got::json::parse(&text) else {
                continue;
            };
            let Some(object) = root.as_object() else {
                continue;
            };
            modes.push(!object.contains_key("debug"));
        }
    }
    modes
}

/// Removes DWARF/CodeView debug sections from a release artifact.
///
/// The compiler already emits release objects without `-g`; stripping also
/// removes debug information contributed by the runtime host archive and any
/// corresponding CodeView records. Debug-sidecars are not produced for
/// release, and `--strip-debug` preserves the build-ID note, descriptor,
/// manifest metadata, and symbols.
///
/// The static host archive contains precompiled Rust standard-library objects
/// that carry CodeView/DWARF regardless of the crate's own strip setting.
/// Archives are therefore unpacked, each object member is stripped, and the
/// stripped objects replace the originals in place (D-191).
fn strip_release_artifact(clang: &str, artifact: &Path, log: Log) -> Result<(), String> {
    if is_archive(artifact) {
        return strip_archive(clang, artifact, log);
    }
    let tool = find_objcopy(clang)?;
    let mut command = Command::new(&tool);
    command.arg("--strip-debug").arg(artifact);
    run_tool(&mut command, log).map_err(|error| {
        format!(
            "cannot strip debug information from `{}`: {error}",
            artifact.display()
        )
    })
}

/// Strips object members of a static archive and replaces them in place.
///
/// The archive is not repacked from scratch: Rust staticlibs contain repeated
/// import-library members (for example several copies of the same Windows
/// API-set DLL), and a fresh `ar rcs` would collapse duplicate names and drop
/// their symbol-table entries. Extracting, stripping, and updating each object
/// member with `llvm-ar rD` keeps every original member and symbol.
fn strip_archive(clang: &str, archive: &Path, log: Log) -> Result<(), String> {
    // Extraction runs with the archive's temporary directory as its working
    // directory, so resolve the archive path first.
    let archive = std::fs::canonicalize(archive)
        .map_err(|error| format!("cannot resolve archive `{}`: {error}", archive.display()))?;
    let archive = archive.as_path();
    let archive_tool = find_beside_clang(
        clang,
        &["llvm-ar.exe", "llvm-ar", "ar.exe", "ar"],
        "`llvm-ar` or `ar`",
    )?;
    let objcopy = find_objcopy(clang)?;
    let directory = archive.with_extension(format!("strip-{}", std::process::id()));
    if directory.exists() {
        std::fs::remove_dir_all(&directory).map_err(|error| {
            format!(
                "cannot clear strip directory `{}`: {error}",
                directory.display()
            )
        })?;
    }
    std::fs::create_dir_all(&directory).map_err(|error| {
        format!(
            "cannot create strip directory `{}`: {error}",
            directory.display()
        )
    })?;
    let result = (|| -> Result<(), String> {
        let mut extract = Command::new(&archive_tool);
        extract.arg("x").arg(archive).current_dir(&directory);
        run_tool(&mut extract, log)
            .map_err(|error| format!("cannot extract `{}`: {error}", archive.display()))?;
        let mut candidates: Vec<PathBuf> = std::fs::read_dir(&directory)
            .map_err(|error| format!("cannot read `{}`: {error}", directory.display()))?
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<Result<_, _>>()
            .map_err(|error| error.to_string())?;
        candidates.retain(|member| {
            member.is_file()
                && member
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| {
                        extension.eq_ignore_ascii_case("o") || extension.eq_ignore_ascii_case("obj")
                    })
                // Strip only members we can positively identify as native
                // objects. Rust staticlibs also carry LLVM bitcode, import
                // libraries, and other members that some `ar` cannot rewrite.
                && is_native_object(member)
        });
        candidates.sort();
        if candidates.is_empty() {
            return Err(format!(
                "archive `{}` contains no native object members",
                archive.display()
            ));
        }
        for member in &candidates {
            let mut command = Command::new(&objcopy);
            command.arg("--strip-debug").arg(member);
            run_tool(&mut command, log).map_err(|error| {
                format!(
                    "cannot strip archive member `{}`: {error}",
                    member.display()
                )
            })?;
        }
        // A member whose format did not survive stripping is left in the
        // original archive untouched rather than handed to `ar`.
        let objects: Vec<PathBuf> = candidates
            .into_iter()
            .filter(|member| is_native_object(member))
            .collect();
        if objects.is_empty() {
            return Err(format!(
                "archive `{}` lost every native object member during stripping",
                archive.display()
            ));
        }
        // A Rust staticlib has hundreds of members; on Windows pass them
        // through a response file so the command line stays below the limit.
        // Unix command lines are long enough for direct arguments and avoid
        // relying on an `ar @file` extension.
        let mut replace = Command::new(&archive_tool);
        replace.arg("rD");
        if cfg!(windows) {
            let mut response = String::new();
            response.push_str(&archive.to_string_lossy());
            response.push('\n');
            for member in &objects {
                let name = member.file_name().ok_or_else(|| {
                    format!("archive member `{}` has no file name", member.display())
                })?;
                response.push_str(&name.to_string_lossy());
                response.push('\n');
            }
            std::fs::write(directory.join("objects.txt"), response).map_err(|error| {
                format!(
                    "cannot write archive member list in `{}`: {error}",
                    directory.display()
                )
            })?;
            replace.arg("@objects.txt");
        } else {
            replace.arg(archive);
            for member in &objects {
                let name = member.file_name().ok_or_else(|| {
                    format!("archive member `{}` has no file name", member.display())
                })?;
                replace.arg(name);
            }
        }
        // `r` replaces the named object members in place, preserving every
        // other member and its index; `D` zeroes the new members' timestamps.
        replace.current_dir(&directory);
        if let Err(error) = run_tool(&mut replace, log) {
            // Include the format of any member named in the tool error so a
            // platform-specific archive failure is diagnosable from the log.
            let mut message = format!("cannot update `{}`: {error}", archive.display());
            for member in &objects {
                let Some(name) = member.file_name().and_then(|name| name.to_str()) else {
                    continue;
                };
                if !error.contains(name) {
                    continue;
                }
                match std::fs::read(member) {
                    Ok(bytes) => {
                        let magic = bytes
                            .get(..8)
                            .map(|magic| {
                                magic
                                    .iter()
                                    .map(|byte| format!("{byte:02x}"))
                                    .collect::<String>()
                            })
                            .unwrap_or_default();
                        message.push_str(&format!(
                            "\n  member `{name}`: {} bytes, magic {magic}",
                            bytes.len()
                        ));
                    }
                    Err(read) => {
                        message.push_str(&format!("\n  member `{name}`: {read}"));
                    }
                }
            }
            return Err(message);
        }
        log.detail(format!("stripped archive {}", archive.display()));
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&directory);
    result
}

/// Finds a tool beside clang or on `PATH`.
fn find_beside_clang(clang: &str, names: &[&str], description: &str) -> Result<String, String> {
    for directory in clang_directories(clang) {
        for name in names {
            let candidate = directory.join(name);
            if candidate.is_file() {
                return Ok(candidate.to_string_lossy().into_owned());
            }
        }
    }
    for name in names {
        if Command::new(name)
            .arg("--version")
            .output()
            .is_ok_and(|output| output.status.success())
        {
            return Ok((*name).to_owned());
        }
    }
    Err(format!(
        "release builds require {description} beside clang or on PATH"
    ))
}

fn is_archive(path: &Path) -> bool {
    use std::io::Read;

    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut magic = [0_u8; 8];
    file.read_exact(&mut magic).is_ok() && &magic == b"!<arch>\n"
}

/// Returns whether a file starts with a native object format header
/// (ELF, COFF, or Mach-O). LLVM bitcode, import libraries, and other archive
/// members are not rewritten.
fn is_native_object(path: &Path) -> bool {
    use std::io::Read;

    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut magic = [0_u8; 4];
    if file.read_exact(&mut magic).is_err() {
        return false;
    }
    if magic == *b"\x7fELF" {
        return true;
    }
    if matches!(
        magic,
        [0xcf, 0xfa, 0xed, 0xfe]
            | [0xfe, 0xed, 0xfa, 0xcf]
            | [0xce, 0xfa, 0xed, 0xfe]
            | [0xca, 0xfe, 0xba, 0xbe]
            | [0xbe, 0xba, 0xfe, 0xca]
    ) {
        return true;
    }
    let machine = u16::from_le_bytes([magic[0], magic[1]]);
    matches!(
        machine,
        0x014c
            | 0x0162
            | 0x0166
            | 0x0168
            | 0x01c0
            | 0x01c2
            | 0x01c4
            | 0x01f0
            | 0x01f1
            | 0x0200
            | 0x8664
            | 0xaa64
            | 0xa641
    )
}

fn find_objcopy(clang: &str) -> Result<String, String> {
    for directory in clang_directories(clang) {
        for name in ["llvm-objcopy.exe", "llvm-objcopy", "objcopy.exe", "objcopy"] {
            let candidate = directory.join(name);
            if candidate.is_file() {
                return Ok(candidate.to_string_lossy().into_owned());
            }
        }
    }
    for name in ["llvm-objcopy", "objcopy"] {
        if Command::new(name)
            .arg("--version")
            .output()
            .is_ok_and(|output| output.status.success())
        {
            return Ok(name.into());
        }
    }
    Err("release builds require `llvm-objcopy` or `objcopy` beside clang or on PATH".into())
}

/// Returns the directories that may contain the clang toolchain's binary
/// utilities. A bare `clang` is resolved through `PATH`; the canonical path is
/// also considered so a `/usr/bin/clang` symlink finds its sibling
/// `llvm-objcopy`.
fn clang_directories(clang: &str) -> Vec<PathBuf> {
    let configured = Path::new(clang);
    let resolved = if configured
        .parent()
        .is_some_and(|parent| !parent.as_os_str().is_empty())
    {
        Some(configured.to_path_buf())
    } else {
        let name = configured
            .file_stem()
            .and_then(|name| name.to_str())
            .unwrap_or(clang);
        executable_on_path(name)
    };
    let mut directories = Vec::new();
    if let Some(path) = resolved {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            directories.push(parent.to_path_buf());
        }
        if let Ok(canonical) = path.canonicalize()
            && let Some(parent) = canonical.parent()
            && !directories.iter().any(|directory| directory == parent)
        {
            directories.push(parent.to_path_buf());
        }
    }
    directories
}

fn executable_on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let extensions: &[&str] = if cfg!(windows) {
        &[".exe", ".cmd", ".bat", ".com", ""]
    } else {
        &[""]
    };
    for directory in std::env::split_paths(&path) {
        for extension in extensions {
            let candidate = directory.join(format!("{name}{extension}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn read_baseline(path: &Path) -> Result<Manifest, String> {
    let bytes = std::fs::read(path)
        .map_err(|error| format!("cannot read baseline `{}`: {error}", path.display()))?;
    let manifest = if path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
    {
        let text = String::from_utf8(bytes)
            .map_err(|_| format!("baseline `{}` is not UTF-8", path.display()))?;
        Manifest::decode_json(&text)
    } else {
        Manifest::decode_binary(&bytes)
    }
    .map_err(|error| {
        format!(
            "baseline `{}` is not a valid GOT manifest: {}",
            path.display(),
            error.message
        )
    })?;
    manifest.validate().map_err(|error| {
        format!(
            "baseline `{}` is not a valid GOT manifest: {}",
            path.display(),
            error.message
        )
    })?;
    Ok(manifest)
}

fn default_name(paths: &[String]) -> String {
    let stem = paths
        .first()
        .and_then(|path| Path::new(path).file_stem())
        .map_or_else(
            || "stc_out".to_string(),
            |stem| stem.to_string_lossy().into_owned(),
        );
    let mut sanitized = String::new();
    for character in stem.chars() {
        if character.is_ascii_alphanumeric() || character == '_' || character == '-' {
            sanitized.push(character);
        } else {
            sanitized.push('_');
        }
    }
    if sanitized.is_empty() {
        "stc_out".into()
    } else {
        sanitized
    }
}

fn exe_name(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.into()
    }
}

/// Returns the launcher path for a project artifact name and output directory.
#[must_use]
pub(crate) fn launcher_path(out_dir: &Path, name: &str) -> PathBuf {
    out_dir.join(exe_name(name))
}

fn lib_name(name: &str, lib_type: LibType) -> String {
    match lib_type {
        LibType::Static => {
            if cfg!(windows) {
                format!("{name}.lib")
            } else {
                format!("{name}.a")
            }
        }
        LibType::Shared => {
            if cfg!(windows) {
                format!("{name}.dll")
            } else if cfg!(target_os = "macos") {
                format!("lib{name}.dylib")
            } else {
                format!("lib{name}.so")
            }
        }
    }
}

fn module_file_name(name: &str, target: &str, build_id: stc_got::GotId) -> String {
    let extension = if target.contains("windows") {
        "dll"
    } else {
        "so"
    };
    format!("{name}-{}.{extension}", build_id.to_hex_plain())
}

fn is_host_triple(target: &str) -> bool {
    target == stc_codegen::host_triple()
}

fn effective_target(request: &Request) -> Option<String> {
    request
        .target
        .clone()
        .or_else(|| environment("STC_TARGET"))
        .or_else(|| request.manifest_target.clone())
}

fn find_clang(request: &Request) -> Result<String, String> {
    let candidate = request
        .clang
        .clone()
        .or_else(|| environment("STC_CLANG"))
        .or_else(|| request.manifest_clang.clone())
        .unwrap_or_else(|| "clang".into());
    match Command::new(&candidate).arg("--version").output() {
        Ok(output) if output.status.success() => Ok(candidate),
        Ok(_) => Err(format!("`{candidate} --version` failed")),
        Err(error) => Err(format!("cannot run clang `{candidate}`: {error}")),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RuntimeKind {
    Static,
    Shared,
}

impl From<LibType> for RuntimeKind {
    fn from(lib_type: LibType) -> Self {
        match lib_type {
            LibType::Static => Self::Static,
            LibType::Shared => Self::Shared,
        }
    }
}

impl RuntimeKind {
    fn file_name(self) -> &'static str {
        match self {
            Self::Static => {
                if cfg!(windows) {
                    "stc_runtime.lib"
                } else {
                    "libstc_runtime.a"
                }
            }
            Self::Shared => {
                if cfg!(windows) {
                    "stc_runtime.dll"
                } else if cfg!(target_os = "macos") {
                    "libstc_runtime.dylib"
                } else {
                    "libstc_runtime.so"
                }
            }
        }
    }
}

fn find_runtime(request: &Request, kind: RuntimeKind, release: bool) -> Result<PathBuf, String> {
    let file_name = kind.file_name();
    if let Some(required) = request
        .runtime
        .clone()
        .or_else(|| environment("STC_RUNTIME"))
        .or_else(|| request.manifest_runtime.clone())
        .map(PathBuf::from)
    {
        if required.is_file() {
            return Ok(required);
        }
        return Err(format!(
            "runtime host library `{}` was not found",
            required.display()
        ));
    }
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(directory) = exe.parent()
    {
        // An unpacked release package keeps `stc` in `bin/` and the runtime
        // archives in the sibling `lib/` directory (D-189).
        candidates.push(directory.join(file_name));
        candidates.push(directory.join("lib").join(file_name));
        if let Some(root) = directory.parent() {
            candidates.push(root.join("lib").join(file_name));
        }
    }
    if let Ok(current) = std::env::current_dir() {
        if release {
            candidates.push(current.join("target/release").join(file_name));
            candidates.push(current.join("target/debug").join(file_name));
        } else {
            candidates.push(current.join("target/debug").join(file_name));
            candidates.push(current.join("target/release").join(file_name));
        }
    }
    for candidate in candidates {
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    let action = if kind == RuntimeKind::Shared {
        "the shared host library"
    } else {
        "the static host archive"
    };
    Err(format!(
        "{action} `{file_name}` was not found; build it with \
         `cargo build -p stc-runtime` or pass `--runtime <path>`"
    ))
}

fn environment(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

#[allow(clippy::too_many_arguments)]
fn compile_ir(
    clang: &str,
    ir: &Path,
    object: &Path,
    target: Option<&str>,
    target_triple: &str,
    pic: bool,
    debug: bool,
    opt_level: OptLevel,
    log: Log,
) -> Result<(), String> {
    let mut command = Command::new(clang);
    if let Some(target) = target {
        command.arg(format!("--target={target}"));
    }
    if let Some((directory, ir_name, object_name)) = relative_tool_dir(ir, object) {
        command.current_dir(directory);
        command
            .args(["-x", "ir"])
            .arg(ir_name)
            .args(["-c", "-o"])
            .arg(object_name);
    } else {
        command
            .args(["-x", "ir"])
            .arg(ir)
            .args(["-c", "-o"])
            .arg(object);
    }
    if pic {
        command.arg("-fPIC");
    }
    command.arg(opt_level.clang_flag());
    if target_triple.contains("windows") {
        // LLVM stamps COFF objects with the wall-clock time when incremental
        // linker compatibility is enabled. Disable it so identical inputs
        // produce byte-identical objects in any output directory.
        command.arg("-mno-incremental-linker-compatible");
    }
    if target_triple.starts_with("aarch64-") {
        // The format-1 frame walk compares saved link registers with manifest
        // code ranges. Pointer authentication would sign those saved values
        // and make caller frames unrecognizable; generated code does not rely
        // on PAC/BTI, so emit without branch protection (D-202).
        command.arg("-mbranch-protection=none");
    }
    if debug {
        command.arg("-g");
        // Keep compilation-directory and object-name metadata relative so the
        // same inputs produce byte-identical objects in any output directory.
        command.arg("-fdebug-compilation-dir=.");
        if target_triple.contains("windows") && target_triple.contains("msvc") {
            command.args(["-gcodeview", "-gno-codeview-command-line"]);
            let object_name = object
                .file_name()
                .map_or_else(|| "stc.o".into(), |name| name.to_string_lossy());
            command
                .arg("-Xclang")
                .arg(format!("-object-file-name={object_name}"));
        } else {
            command.arg("-gdwarf-5");
        }
        if target_triple.contains("apple-darwin")
            && let Some(directory) = ir.parent()
        {
            // Apple clang records the resolved input path in the debug map
            // (`N_SO`) even for a relative input. Map both the artifact
            // directory and its canonical form (macOS temp paths live behind
            // `/private`) to `.`, so the module never embeds the build
            // directory.
            let mut prefixes = vec![directory.to_path_buf()];
            if let Ok(canonical) = std::fs::canonicalize(directory)
                && canonical != directory
            {
                prefixes.push(canonical);
            }
            for prefix in prefixes {
                command.arg(format!("-fdebug-prefix-map={}=.", prefix.display()));
                command.arg(format!("-ffile-prefix-map={}=.", prefix.display()));
            }
        }
    }
    run_tool(&mut command, log)
}

fn link_module(
    clang: &str,
    object: &Path,
    output: &Path,
    target: Option<&str>,
    log: Log,
) -> Result<(), String> {
    let mut command = Command::new(clang);
    if let Some(target) = target {
        command.arg(format!("--target={target}"));
    }
    if let Some((directory, object_name, output_name)) = relative_tool_dir(object, output) {
        command.current_dir(directory);
        command
            .arg(object_name)
            .arg("-shared")
            .arg("-o")
            .arg(output_name);
    } else {
        command.arg(object).arg("-shared").arg("-o").arg(output);
    }
    let target_triple = target.map_or_else(stc_codegen::host_triple, str::to_owned);
    if target.is_none() || is_host_triple(&target_triple) {
        for argument in system_link_args() {
            command.arg(argument);
        }
    }
    if target_triple.contains("windows") {
        command.args(["-Xlinker", "/NOIMPLIB"]);
        // A PE timestamp would make two builds of the same module differ by
        // wall-clock time. /Brepro turns it into a content-derived value.
        command.args(["-Xlinker", "/Brepro"]);
    }
    if target_triple.contains("apple-darwin") {
        pin_object_timestamp(object)?;
        // Mach-O defaults a dylib's install name to the output path, which
        // makes identical builds in different directories differ. Pin it to
        // the artifact's file name. The object is linked from the output
        // directory with a relative name, but ld still resolves it to an
        // absolute path for the debug map, so strip both spellings of the
        // directory from the `N_OSO` records.
        let install_name = output.file_name().map_or_else(
            || "module".to_string(),
            |name| name.to_string_lossy().into_owned(),
        );
        command.arg(format!("-Wl,-install_name,@rpath/{install_name}"));
        if let Some(directory) = object.parent() {
            // The linker resolves the object path against its (canonical)
            // working directory; strip that spelling from `N_OSO`.
            let directory =
                std::fs::canonicalize(directory).unwrap_or_else(|_| directory.to_path_buf());
            let mut text = directory.display().to_string();
            if !text.ends_with('/') {
                text.push('/');
            }
            command.args(["-Xlinker", "-oso_prefix", "-Xlinker", &text]);
        }
    }
    run_tool(&mut command, log)
}

/// Fixed timestamp for generated objects on Apple targets.
///
/// The Mach-O debug map (`N_OSO`) records the object file's modification time,
/// so two identical builds finish one second apart produce different modules.
const PINNED_OBJECT_TIME_SECS: u64 = 86_400;

/// Gives a generated object a fixed modification time.
fn pin_object_timestamp(object: &Path) -> Result<(), String> {
    let file = std::fs::File::options()
        .write(true)
        .open(object)
        .map_err(|error| format!("cannot open `{}`: {error}", object.display()))?;
    let time =
        std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(PINNED_OBJECT_TIME_SECS);
    file.set_times(std::fs::FileTimes::new().set_modified(time))
        .map_err(|error| {
            format!(
                "cannot pin the timestamp of `{}`: {error}",
                object.display()
            )
        })
}

/// Rewrites the `LC_UUID` command of a thin Mach-O file to a deterministic
/// value derived from the module's build ID.
///
/// Apple's `ld` initializes the UUID command before its content hash, so two
/// otherwise identical links in different directories still produce different
/// UUIDs. dyld requires an `LC_UUID` command, so `-no_uuid` is not an option.
/// Patching the command after the link keeps the module loadable and
/// byte-stable.
fn normalize_macho_uuid(path: &Path) -> Result<(), String> {
    const MH_MAGIC_64: u32 = 0xfeed_facf;
    const LC_UUID: u32 = 0x1b;
    let mut bytes = std::fs::read(path)
        .map_err(|error| format!("cannot read `{}`: {error}", path.display()))?;
    let header = bytes
        .get(..32)
        .ok_or_else(|| format!("`{}` is too short to be a Mach-O file", path.display()))?;
    let magic = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
    if magic != MH_MAGIC_64 {
        return Err(format!(
            "`{}` is not a 64-bit little-endian Mach-O file",
            path.display()
        ));
    }
    let ncmds = u32::from_le_bytes([header[16], header[17], header[18], header[19]]) as usize;
    let uuid = apple_module_uuid_bytes(path);
    let mut offset = 32usize;
    for _ in 0..ncmds {
        let command = bytes
            .get(offset..offset + 8)
            .ok_or_else(|| format!("truncated Mach-O load command in `{}`", path.display()))?;
        let cmd = u32::from_le_bytes([command[0], command[1], command[2], command[3]]);
        let cmdsize = u32::from_le_bytes([command[4], command[5], command[6], command[7]]) as usize;
        let end = offset
            .checked_add(cmdsize)
            .filter(|end| cmdsize >= 8 && *end <= bytes.len())
            .ok_or_else(|| format!("invalid Mach-O load command in `{}`", path.display()))?;
        if cmd == LC_UUID {
            if cmdsize != 24 {
                return Err(format!("invalid LC_UUID command in `{}`", path.display()));
            }
            bytes[offset + 8..offset + 24].copy_from_slice(&uuid);
            std::fs::write(path, &bytes)
                .map_err(|error| format!("cannot write `{}`: {error}", path.display()))?;
            return Ok(());
        }
        offset = end;
    }
    Err(format!("`{}` has no LC_UUID command", path.display()))
}

/// Returns the deterministic UUID bytes for a Mach-O module.
///
/// Module file names end in the 32-hex-digit build ID. A short or nonstandard
/// name uses a fixed fallback so the artifact is still loadable.
fn apple_module_uuid_bytes(output: &Path) -> [u8; 16] {
    let stem = output
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or_default();
    let suffix: String = stem
        .chars()
        .rev()
        .take(32)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    if suffix.len() == 32
        && let Ok(value) = u128::from_str_radix(&suffix, 16)
    {
        return value.to_be_bytes();
    }
    [
        0x53, 0x54, 0x43, 0x2d, 0x4d, 0x4f, 0x44, 0x55, 0x4c, 0x45, 0, 0, 0, 0, 0, 0,
    ]
}

fn link_exe(
    clang: &str,
    object: &Path,
    runtime: &Path,
    output: &Path,
    target: Option<&str>,
    log: Log,
) -> Result<(), String> {
    let mut command = Command::new(clang);
    if let Some(target) = target {
        command.arg(format!("--target={target}"));
    }
    let relative = relative_tool_dir(object, output);
    if let Some((directory, _, _)) = relative {
        command.current_dir(directory);
    }
    let (object_arg, output_arg) = relative.map_or_else(
        || (object.as_os_str(), output.as_os_str()),
        |(_, object_name, output_name)| (object_name, output_name),
    );
    command.arg(object_arg).arg(runtime);
    for argument in system_link_args() {
        command.arg(argument);
    }
    let target_triple = target.map_or_else(stc_codegen::host_triple, str::to_owned);
    if target_triple.contains("windows") {
        command.args(["-Xlinker", "/Brepro"]);
    }
    if target_triple.contains("apple-darwin") {
        pin_object_timestamp(object)?;
    }
    command.args(["-o"]).arg(output_arg);
    run_tool(&mut command, log)
}

fn run_tool(command: &mut Command, log: Log) -> Result<(), String> {
    if log.trace() {
        let mut rendered = command.get_program().to_string_lossy().into_owned();
        for argument in command.get_args() {
            rendered.push(' ');
            rendered.push_str(&argument.to_string_lossy());
        }
        eprintln!("+ {rendered}");
    }
    match command.output() {
        Ok(output) if output.status.success() => Ok(()),
        Ok(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
            Err(format!(
                "`{}` failed with status {}:\n{}",
                command.get_program().to_string_lossy(),
                output.status,
                stderr.trim_end()
            ))
        }
        Err(error) => Err(format!(
            "cannot run `{}`: {error}",
            command.get_program().to_string_lossy()
        )),
    }
}

fn duration(duration: Duration) -> String {
    format!("{:.1}ms", duration.as_secs_f64() * 1000.0)
}

fn usage_error(reporter: &mut Reporter, message: &str) -> u8 {
    reporter.plain("STC-E-BUILD-004", Severity::Error, message);
    2
}

fn toolchain_error(reporter: &mut Reporter, code: &'static str, message: &str) -> u8 {
    reporter.plain(code, Severity::Error, message);
    2
}

fn artifact_error(reporter: &mut Reporter, message: &str) -> u8 {
    reporter.plain("STC-E-BUILD-002", Severity::Error, message);
    1
}

fn build_failure(reporter: &mut Reporter, message: &str, ir_path: &Path) -> u8 {
    reporter.plain(
        "STC-E-BUILD-002",
        Severity::Error,
        &format!(
            "{message}\n  = note: the generated IR is kept at `{}`",
            ir_path.display()
        ),
    );
    1
}

/// Returns a shared parent and relative names when the two paths are siblings.
///
/// Running clang and the linker from the artifact directory with relative
/// names keeps host paths out of debug maps and Mach-O load commands.
fn relative_tool_dir<'a>(
    input: &'a Path,
    output: &'a Path,
) -> Option<(&'a Path, &'a std::ffi::OsStr, &'a std::ffi::OsStr)> {
    let directory = input.parent()?;
    if output.parent()? != directory {
        return None;
    }
    Some((directory, input.file_name()?, output.file_name()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macho_uuid_is_derived_from_the_build_id() {
        let bytes = apple_module_uuid_bytes(Path::new("app-0123456789abcdef0123456789abcdef.so"));
        assert_eq!(
            bytes,
            [
                0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0x01, 0x23, 0x45, 0x67, 0x89, 0xab,
                0xcd, 0xef,
            ]
        );
    }

    #[test]
    fn macho_uuid_normalization_rewrites_lc_uuid() {
        let path = std::env::temp_dir().join(format!(
            "stc-macho-uuid-{}-0123456789abcdef0123456789abcdef.dylib",
            std::process::id()
        ));
        let mut bytes = vec![0_u8; 32 + 24];
        bytes[0..4].copy_from_slice(&0xfeed_facf_u32.to_le_bytes());
        bytes[16..20].copy_from_slice(&1_u32.to_le_bytes());
        bytes[32..36].copy_from_slice(&0x1b_u32.to_le_bytes());
        bytes[36..40].copy_from_slice(&24_u32.to_le_bytes());
        std::fs::write(&path, &bytes).expect("write synthetic Mach-O file");
        normalize_macho_uuid(&path).expect("normalize the UUID");
        let patched = std::fs::read(&path).expect("read normalized file");
        let _ = std::fs::remove_file(&path);
        assert_eq!(
            &patched[40..56],
            &[
                0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0x01, 0x23, 0x45, 0x67, 0x89, 0xab,
                0xcd, 0xef,
            ]
        );
    }

    #[test]
    fn relative_tool_paths_require_a_shared_parent() {
        let input = Path::new("/tmp/out/app.ll");
        let output = Path::new("/tmp/out/app.o");
        let (directory, input_name, output_name) =
            relative_tool_dir(input, output).expect("siblings");
        assert_eq!(directory, Path::new("/tmp/out"));
        assert_eq!(input_name, "app.ll");
        assert_eq!(output_name, "app.o");
        assert!(relative_tool_dir(input, Path::new("/tmp/other/app.o")).is_none());
    }

    #[test]
    fn object_timestamp_is_pinned() {
        let path = std::env::temp_dir().join(format!("stc-mtime-{}.o", std::process::id()));
        std::fs::write(&path, b"x").expect("write an object placeholder");
        pin_object_timestamp(&path).expect("pin the timestamp");
        let modified = std::fs::metadata(&path)
            .expect("read metadata")
            .modified()
            .expect("read modification time");
        let _ = std::fs::remove_file(&path);
        assert_eq!(
            modified
                .duration_since(std::time::SystemTime::UNIX_EPOCH)
                .expect("time after the epoch")
                .as_secs(),
            PINNED_OBJECT_TIME_SECS
        );
    }
}
