//! `stc ethercat`: EtherCAT engineering commands (WL-7 phases 1-4).
//!
//! The handler only wires the typed engineering API to the terminal. All
//! engineering behavior, validation and diagnostics live in `stc-runtime`, so a
//! later TUI/GUI calls the same operations without duplicating logic (D-259,
//! D-270).
//!
//! Exit codes: `0` success, `1` the requested engineering operation was
//! rejected or a verification reported a non-clean result, `2` a usage error.
//! A verification result is never terminal text in the API: the CLI prints the
//! structured values it receives.

// The structured diagnostic payload (D-280) is the API contract: code,
// severity, device/position, expected/observed, capability and remedy. It is
// only constructed when an operation is rejected, never on a cycle path, so
// the large `Err` variant is intentional (see `stc_runtime::ethercat`).
#![allow(clippy::result_large_err)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use stc_got::json::Json;
use stc_runtime::ethercat::api::{
    DescriptionSummary, EngineeringService, SdoReadResult, SdoWriteResult, SourceInspection,
};
use stc_runtime::ethercat::config::{
    ConfigurationReport, DcChoice, EngineeringConfiguration, SdoValue, StartupAction,
    StartupOperation, StartupState, StartupVerification,
};
use stc_runtime::ethercat::diagnostics::{EngineeringDiagnostic, codes};
use stc_runtime::ethercat::diff::{
    CaptureSelection, ConfigurationDiff, ObservedConfiguration, capture_startup_values,
    compare_configuration,
};
use stc_runtime::ethercat::mock::MockEngineeringHost;
use stc_runtime::ethercat::pdo::LivePdoState;
use stc_runtime::ethercat::projection::ProfileProjection;
use stc_runtime::ethercat::sdo::{self, ObjectAddress, ObjectDictionary, SdoData, SdoType};
use stc_runtime::ethercat::setup::{DEFAULT_SESSION_FILE, SetupSession, SetupStatus};
use stc_runtime::ethercat::topology::{
    CaptureOptions, FieldCheck, ObservedTopology, SlaveInspection, Topology, TopologyComparison,
};

use crate::cli::{EthercatAction, Invocation};

#[cfg(target_os = "linux")]
mod driver;
pub(crate) mod managed_profile;

/// Runs one `stc ethercat` action and returns the process exit code.
pub(crate) fn run(invocation: &Invocation) -> u8 {
    let Some(action) = invocation.ethercat.action.as_ref() else {
        eprintln!("stc: `ethercat` needs an action");
        return 2;
    };
    let mut service = match &invocation.ethercat.esi_dir {
        Some(directory) => match EngineeringService::open(Path::new(directory)) {
            Ok(service) => service,
            Err(diagnostic) => return reject(&diagnostic),
        },
        None => EngineeringService::standalone(),
    };
    service.set_host(MockEngineeringHost::default());
    #[cfg(target_os = "linux")]
    {
        use EthercatAction::*;
        let setup = session(invocation);
        let live = match action {
            TopologyScan | SlavePdos { .. } => true,
            TopologyDiff | TopologyCapture { .. } | SlaveInspect { .. } => {
                invocation.ethercat.observed.is_none()
            }
            SdoList { .. } | SdoInspect { .. } | SdoRead { .. } | SdoWrite { .. } => {
                setup.is_some()
            }
            SetupEnter => {
                stc_runtime::io_ethercat::shim_path().is_file()
                    || std::env::var_os("STC_ETHERCAT_LIBRARY").is_some()
            }
            _ => false,
        };
        if live {
            let master = invocation
                .ethercat
                .master
                .or_else(|| setup.as_ref().map(|s| s.master))
                .unwrap_or(0);
            if let Err(error) = service.connect_igh(master, setup.as_ref()) {
                let capability = match action {
                    SlavePdos { .. } => "pdo-read-back",
                    SdoRead { .. } => "sdo-upload",
                    SdoWrite { .. } => "sdo-download",
                    _ => "identity",
                };
                return reject(
                    &error
                        .with_capability(capability)
                        .with_expected(format!("IgH {capability}")),
                );
            }
        }
    }
    match action {
        EthercatAction::DriverStatus | EthercatAction::DriverInstall(_) => {
            #[cfg(target_os = "linux")]
            {
                let source = match action {
                    EthercatAction::DriverInstall(path) => Some(path.as_deref()),
                    _ => None,
                };
                match driver::run(source, invocation.format.is_json()) {
                    Ok(()) => 0,
                    Err(e) => {
                        eprintln!("stc: EtherCAT driver: {e}");
                        1
                    }
                }
            }
            #[cfg(not(target_os = "linux"))]
            {
                eprintln!(
                    "stc: the live IgH driver requires Linux. Offline engineering remains available."
                );
                1
            }
        }
        EthercatAction::ConfigInit | EthercatAction::ConfigEdit(_) => {
            let result = match action {
                EthercatAction::ConfigInit if invocation.ethercat.topology.is_some() => {
                    load_topology(invocation).and_then(|t| service.from_topology(&t))
                }
                EthercatAction::ConfigEdit(edit) => {
                    load_config(invocation).and_then(|c| service.edit_configuration(&c, edit))
                }
                _ => Ok(EngineeringConfiguration::new(
                    invocation.ethercat.master.unwrap_or(0),
                )),
            };
            let draft = match result {
                Ok(c) => c,
                Err(d) => return reject(&d),
            };
            let path = Path::new(
                invocation
                    .ethercat
                    .config
                    .as_deref()
                    .expect("configuration path"),
            );
            if let Err(e) = persist_edit(path, &draft, matches!(action, EthercatAction::ConfigInit))
            {
                return reject(
                    &EngineeringDiagnostic::new(
                        codes::CONFIG_IO,
                        "config.edit",
                        "choose a writable path. Initialization never overwrites an existing file",
                    )
                    .with_source(path.display().to_string())
                    .with_observed(e.to_string()),
                );
            }
            emit_warnings(&draft.igh_warnings());
            if invocation.format.is_json() {
                println!("{}", draft.to_json().render());
            } else {
                println!("saved {} ({} devices)", path.display(), draft.slot_count());
                if draft.slot_count() == 0 {
                    println!(
                        "Empty draft. Use `stc ethercat config add --help` to add the first device."
                    );
                }
            }
            0
        }
        EthercatAction::List | EthercatAction::Search { .. } => {
            let descriptions = match action {
                EthercatAction::Search { query } => service.search(query),
                _ => service.list(),
            };
            match descriptions {
                Ok(descriptions) => {
                    emit_descriptions(invocation, &service, &descriptions);
                    0
                }
                Err(diagnostic) => reject(&diagnostic),
            }
        }
        EthercatAction::InspectSource { source } => {
            match service.inspect_source(Path::new(source)) {
                Ok(inspection) => {
                    emit_inspection(invocation, &inspection);
                    0
                }
                Err(diagnostic) => reject(&diagnostic),
            }
        }
        EthercatAction::InspectIdentity => {
            let (Some(vendor), Some(product)) =
                (invocation.ethercat.vendor, invocation.ethercat.product)
            else {
                eprintln!(
                    "stc: `stc ethercat esi inspect` needs `--vendor <id>` and `--product <id>`"
                );
                return 2;
            };
            match service.inspect_identity(vendor, product, invocation.ethercat.revision) {
                Ok(inspection) => {
                    emit_inspection(invocation, &inspection);
                    0
                }
                Err(diagnostic) => reject(&diagnostic),
            }
        }
        EthercatAction::TopologyShow => {
            let topology = match load_topology(invocation) {
                Ok(topology) => topology,
                Err(diagnostic) => return reject(&diagnostic),
            };
            match topology.validate() {
                Ok(()) => {
                    emit_topology(invocation, &topology, None);
                    0
                }
                Err(diagnostic) => {
                    emit_topology(invocation, &topology, Some(&diagnostic));
                    reject(&diagnostic)
                }
            }
        }
        EthercatAction::TopologyScan => match service.scan(session(invocation).as_ref()) {
            Ok(observed) => {
                emit_observed(invocation, &observed);
                0
            }
            Err(diagnostic) => reject(&diagnostic),
        },
        EthercatAction::TopologyDiff => {
            let topology = match load_topology(invocation) {
                Ok(topology) => topology,
                Err(diagnostic) => return reject(&diagnostic),
            };
            let observed = match load_observed(invocation, &service) {
                Ok(observed) => observed,
                Err(diagnostic) => return reject(&diagnostic),
            };
            match service.compare(&topology, &observed) {
                Ok(comparison) => {
                    emit_comparison(invocation, &comparison);
                    if comparison.is_match() { 0 } else { 1 }
                }
                Err(diagnostic) => reject(&diagnostic),
            }
        }
        EthercatAction::TopologyCapture { output } => {
            let base = match &invocation.ethercat.topology {
                Some(_) => match load_topology(invocation) {
                    Ok(topology) => Some(topology),
                    Err(diagnostic) => return reject(&diagnostic),
                },
                None => None,
            };
            let observed = match load_observed(invocation, &service) {
                Ok(observed) => observed,
                Err(diagnostic) => return reject(&diagnostic),
            };
            let options = CaptureOptions {
                pin_serial: invocation.ethercat.pin_serial,
                pin_alias: invocation.ethercat.pin_alias,
            };
            match service.capture(base.as_ref(), &observed, options) {
                Ok(topology) => {
                    if let Err(diagnostic) = write_topology(Path::new(output), &topology) {
                        return reject(&diagnostic);
                    }
                    emit_capture(invocation, output, &topology);
                    0
                }
                Err(diagnostic) => reject(&diagnostic),
            }
        }
        EthercatAction::SlaveInspect { position } => {
            let topology = match &invocation.ethercat.topology {
                Some(_) => match load_topology(invocation) {
                    Ok(topology) => Some(topology),
                    Err(diagnostic) => return reject(&diagnostic),
                },
                None => None,
            };
            let observed = match load_observed(invocation, &service) {
                Ok(observed) => observed,
                Err(diagnostic) => return reject(&diagnostic),
            };
            let inspection = stc_runtime::ethercat::topology::inspect_position(
                *position,
                &observed,
                topology.as_ref(),
            );
            emit_slave(invocation, &inspection);
            if inspection.result.is_clean() { 0 } else { 1 }
        }
        EthercatAction::SlavePdos { position } => {
            match service.slave_pdos(*position, session(invocation).as_ref()) {
                Ok(live) => {
                    emit_live_pdos(invocation, &live);
                    0
                }
                Err(diagnostic) => reject(&diagnostic),
            }
        }
        EthercatAction::SdoList { position } => {
            let configuration = match load_config(invocation) {
                Ok(configuration) => configuration,
                Err(diagnostic) => return reject(&diagnostic),
            };
            let (device, identity) = match device_identity(&configuration, *position, "sdo.list") {
                Ok(device) => device,
                Err(diagnostic) => return reject(&diagnostic),
            };
            match offline_dictionary(&service, invocation, &configuration, *position, identity) {
                Ok(dictionary) => {
                    emit_dictionary(invocation, &device, &dictionary);
                    emit_warnings(&dictionary.warnings);
                    0
                }
                Err(diagnostic) => reject(&diagnostic),
            }
        }
        EthercatAction::SdoInspect {
            position,
            index,
            subindex,
        } => {
            let configuration = match load_config(invocation) {
                Ok(configuration) => configuration,
                Err(diagnostic) => return reject(&diagnostic),
            };
            let (device, identity) = match device_identity(&configuration, *position, "sdo.inspect")
            {
                Ok(device) => device,
                Err(diagnostic) => return reject(&diagnostic),
            };
            let dictionary =
                match offline_dictionary(&service, invocation, &configuration, *position, identity)
                {
                    Ok(dictionary) => dictionary,
                    Err(diagnostic) => return reject(&diagnostic),
                };
            emit_warnings(&dictionary.warnings);
            match dictionary.object(*index, *subindex) {
                Some(object) => {
                    if invocation.format.is_json() {
                        print!(
                            "{}",
                            Json::object([
                                ("position".into(), Json::unsigned(u64::from(*position))),
                                ("device".into(), Json::string(device.as_str())),
                                ("object".into(), object.to_json()),
                            ])
                            .render()
                        );
                    } else {
                        println!("position: {position} ({device})");
                        println!(
                            "{} `{}` type={} access={} source={} online-only={}",
                            object.describe(),
                            object.name.as_deref().unwrap_or("-"),
                            object.data_type.as_deref().unwrap_or("-"),
                            object.access.as_deref().unwrap_or("-"),
                            object.source.as_str(),
                            object.online_only
                        );
                        if let Some(description) = &object.description {
                            println!("  description: {description}");
                        }
                        for conflict in &object.conflicts {
                            println!(
                                "  conflict {}: esi `{}` online `{}`",
                                conflict.field, conflict.esi, conflict.online
                            );
                        }
                    }
                    0
                }
                None => reject(&sdo::object_unavailable(
                    "sdo.inspect",
                    &device,
                    *position,
                    *index,
                    *subindex,
                )),
            }
        }
        EthercatAction::SdoRead {
            position,
            index,
            subindex,
        } => {
            let configuration = match load_config(invocation) {
                Ok(configuration) => configuration,
                Err(diagnostic) => return reject(&diagnostic),
            };
            if let Err(error) = service.check_sdo_target(&configuration, *position) {
                return reject(&error);
            }
            let (device, identity) = match device_identity(&configuration, *position, "sdo.read") {
                Ok(device) => device,
                Err(diagnostic) => return reject(&diagnostic),
            };
            match service.sdo_read(
                &device,
                ObjectAddress::new(*position, *index, *subindex),
                Some(identity),
                session(invocation).as_ref(),
            ) {
                Ok(result) => {
                    emit_sdo_read(invocation, &result);
                    emit_warnings(&result.warnings);
                    0
                }
                Err(diagnostic) => reject(&diagnostic),
            }
        }
        EthercatAction::SdoWrite {
            position,
            index,
            subindex,
            value,
        } => {
            let configuration = match load_config(invocation) {
                Ok(configuration) => configuration,
                Err(diagnostic) => return reject(&diagnostic),
            };
            if let Err(error) = service.check_sdo_target(&configuration, *position) {
                return reject(&error);
            }
            let (device, identity) = match device_identity(&configuration, *position, "sdo.write") {
                Ok(device) => device,
                Err(diagnostic) => return reject(&diagnostic),
            };
            let dictionary = match service.object_dictionary(
                *position,
                Some(identity),
                session(invocation).as_ref(),
            ) {
                Ok(dictionary) => dictionary,
                Err(diagnostic) => return reject(&diagnostic),
            };
            emit_warnings(&dictionary.warnings);
            let object = match dictionary.object(*index, *subindex) {
                Some(object) => object,
                None => {
                    return reject(&sdo::object_unavailable(
                        "sdo.write",
                        &device,
                        *position,
                        *index,
                        *subindex,
                    ));
                }
            };
            let ty = SdoType::from_declaration(object.data_type.as_deref());
            let parsed = match SdoData::parse(value, ty) {
                Ok(parsed) => parsed,
                Err(message) => {
                    return reject(&sdo::value_error(
                        "sdo.write",
                        &device,
                        *position,
                        *index,
                        *subindex,
                        "a value matching the declared type",
                        &message,
                    ));
                }
            };
            match service.sdo_write(
                &device,
                ObjectAddress::new(*position, *index, *subindex),
                &parsed,
                Some(identity),
                session(invocation).as_ref(),
            ) {
                Ok(result) => {
                    emit_sdo_write(invocation, &result);
                    emit_warnings(&result.warnings);
                    0
                }
                Err(diagnostic) => reject(&diagnostic),
            }
        }
        EthercatAction::ConfigShow => {
            let configuration = match load_config(invocation) {
                Ok(configuration) => configuration,
                Err(diagnostic) => return reject(&diagnostic),
            };
            emit_warnings(&configuration.igh_warnings());
            emit_config(invocation, &configuration);
            0
        }
        EthercatAction::ConfigValidate => {
            let configuration = match load_config(invocation) {
                Ok(configuration) => configuration,
                Err(diagnostic) => return reject(&diagnostic),
            };
            let report = service.validate_configuration(
                &configuration,
                &bound_channels(invocation),
                invocation.ethercat.cycle_ns.unwrap_or(1_000_000),
            );
            if !invocation.format.is_json() {
                emit_warnings(&report.warnings);
            }
            let mut code = if report.is_valid() { 0 } else { 1 };
            match invocation.ethercat.profile.as_deref() {
                None => emit_config_report(invocation, &report),
                Some(path) => match cross_check_projection(&configuration, path) {
                    Ok(differences) => {
                        emit_projection_check(invocation, &report, path, &differences);
                        if !differences.is_empty() {
                            code = 1;
                        }
                    }
                    Err(diagnostic) => return reject(&diagnostic),
                },
            }
            code
        }
        EthercatAction::ConfigDiff => {
            let configuration = match load_config(invocation) {
                Ok(configuration) => configuration,
                Err(diagnostic) => return reject(&diagnostic),
            };
            let observed = match load_observed_config(invocation) {
                Ok(observed) => observed,
                Err(diagnostic) => return reject(&diagnostic),
            };
            let diff = compare_configuration(&configuration, &observed);
            emit_config_diff(invocation, &diff);
            if diff.is_match() { 0 } else { 1 }
        }
        EthercatAction::ConfigCapture { output } => {
            let mut configuration = match load_config(invocation) {
                Ok(configuration) => configuration,
                Err(diagnostic) => return reject(&diagnostic),
            };
            let observed = match load_observed_config(invocation) {
                Ok(observed) => observed,
                Err(diagnostic) => return reject(&diagnostic),
            };
            let target_ids: Vec<String> = invocation
                .ethercat
                .targets
                .iter()
                .map(|(position, index, subindex)| {
                    format!("captured_{position}_0x{index:04x}_{subindex}")
                })
                .collect();
            let selections: Vec<CaptureSelection> = invocation
                .ethercat
                .targets
                .iter()
                .zip(&target_ids)
                .map(|((position, index, subindex), id)| CaptureSelection {
                    position: *position,
                    index: *index,
                    subindex: *subindex,
                    id: id.clone(),
                })
                .collect();
            match capture_startup_values(&mut configuration, &observed, &selections, 1000) {
                Ok(saved) => {
                    if let Err(diagnostic) = configuration.save(Path::new(output)) {
                        return reject(&diagnostic);
                    }
                    emit_startup_capture(invocation, output, &saved);
                    0
                }
                Err(diagnostic) => reject(&diagnostic),
            }
        }
        EthercatAction::ConfigSave => {
            let mut configuration = match load_config(invocation) {
                Ok(configuration) => configuration,
                Err(diagnostic) => return reject(&diagnostic),
            };
            let path = invocation
                .ethercat
                .config
                .as_deref()
                .expect("validated by the parser");
            if service.library().is_some() {
                for device in &mut configuration.devices {
                    if let Err(e) = service.import_startup_facts(device) {
                        return reject(&e);
                    }
                }
            }
            match configuration.save(Path::new(path)) {
                Ok(()) => {
                    println!("saved {path}");
                    0
                }
                Err(diagnostic) => reject(&diagnostic),
            }
        }
        EthercatAction::ConfigProject => {
            let configuration = match load_config(invocation) {
                Ok(configuration) => configuration,
                Err(diagnostic) => return reject(&diagnostic),
            };
            emit_warnings(&configuration.igh_warnings());
            let projection = match ProfileProjection::from_configuration(&configuration) {
                Ok(projection) => projection,
                Err(diagnostic) => return reject(&diagnostic),
            };
            match &invocation.ethercat.out {
                Some(path) => {
                    match managed_profile::write(Path::new(path), &configuration, &projection) {
                        Ok(()) => {
                            println!("wrote {path}");
                            0
                        }
                        Err(error) => {
                            let diagnostic = EngineeringDiagnostic::new(
                                codes::CONFIG_IO,
                                "config.project",
                                "check the destination or project to a new file for comparison",
                            )
                            .with_source(path.as_str())
                            .with_observed(format!("cannot write the projection: {error}"));
                            reject(&diagnostic)
                        }
                    }
                }
                None => {
                    if invocation.format.is_json() {
                        println!("{}", projection.to_json().render());
                    } else {
                        print!("{}", managed_profile::render(&projection));
                    }
                    0
                }
            }
        }
        EthercatAction::SdoSaveStartup {
            position,
            index,
            subindex,
            value,
        } => {
            let mut configuration = match load_config(invocation) {
                Ok(configuration) => configuration,
                Err(diagnostic) => return reject(&diagnostic),
            };
            let (device, _) = match device_identity(&configuration, *position, "startup.save") {
                Ok(device) => device,
                Err(diagnostic) => return reject(&diagnostic),
            };
            let target = configuration
                .devices
                .iter_mut()
                .find(|d| d.position == *position)
                .expect("device_identity resolved this position");
            if let Err(e) = service.import_startup_facts(target) {
                return reject(&e);
            }
            let facts = target.esi.as_ref().and_then(|e| e.objects.as_deref());
            let type_name = match invocation.ethercat.value_type.clone() {
                Some(name) => name,
                None => {
                    let Some(object) = facts.and_then(|objects| {
                        objects
                            .iter()
                            .find(|o| o.index == *index && o.subindex == *subindex)
                    }) else {
                        return reject(&sdo::object_unavailable(
                            "startup.save",
                            &device,
                            *position,
                            *index,
                            *subindex,
                        ));
                    };
                    match SdoType::from_declaration(object.data_type.as_deref())
                        .map(SdoType::startup_name)
                    {
                        Some(name) => name.to_owned(),
                        None => {
                            return reject(&EngineeringDiagnostic::new(
                                codes::CONFIG_PERSISTENCE,
                                "startup.save",
                                "pass `--type <name>` for an object without a declared scalar type",
                            )
                            .with_device(device.as_str())
                            .with_position(*position)
                            .with_object(*index, *subindex)
                            .with_expected("a declared startup value type")
                            .with_observed("no modelled scalar type"));
                        }
                    }
                }
            };
            let parsed = match SdoValue::parse(&type_name, value) {
                Ok(parsed) => parsed,
                Err(reason) => {
                    return reject(
                        &sdo::value_error(
                            "startup.save",
                            &device,
                            *position,
                            *index,
                            *subindex,
                            "a value matching the declared type",
                            &reason,
                        )
                        .with_expected(format!("a `{type_name}` value")),
                    );
                }
            };
            let Some(width) = invocation.ethercat.width else {
                return reject(
                    &EngineeringDiagnostic::new(
                        codes::CONFIG_PERSISTENCE,
                        "startup.save",
                        "pass `--width <8|16|32>` for a saved startup operation",
                    )
                    .with_device(device.as_str())
                    .with_position(*position)
                    .with_object(*index, *subindex)
                    .with_expected("an explicit startup SDO width"),
                );
            };
            let operation = StartupOperation {
                id: format!("startup_{position}_0x{index:04x}_{subindex}"),
                action: StartupAction::Write,
                index: *index,
                subindex: *subindex,
                value: parsed,
                width,
                state: match invocation.ethercat.state.as_deref() {
                    Some("safeop") => StartupState::SafeOp,
                    _ => StartupState::PreOp,
                },
                verify: match invocation.ethercat.verify.as_deref() {
                    Some("none") => StartupVerification::None,
                    Some("required") => StartupVerification::Required,
                    _ => StartupVerification::BestEffort,
                },
                timeout_ms: invocation.ethercat.timeout_ms.unwrap_or(1000),
            };
            if facts.is_none() {
                return reject(&EngineeringDiagnostic::new(codes::SDO_OBJECT_UNAVAILABLE,"startup.save","pass --esi-dir <library> to import the device's startup access and type facts").with_device(&device).with_object(*index,*subindex));
            }
            if let Err(diagnostic) = target.save_startup(operation.clone()) {
                return reject(&diagnostic);
            }
            let path = invocation
                .ethercat
                .config
                .as_deref()
                .expect("validated by the parser");
            if let Err(diagnostic) = configuration.save(Path::new(path)) {
                return reject(&diagnostic);
            }
            emit_warnings(&configuration.igh_warnings());
            emit_startup_saved(invocation, &device, *position, &operation, path);
            0
        }
        EthercatAction::SetupEnter => {
            let master = invocation
                .ethercat
                .master
                .unwrap_or_else(|| service.master());
            let path = session_path(invocation);
            match service.setup_enter(&path, master, now_unix()) {
                Ok(status) => {
                    emit_setup(invocation, &status);
                    0
                }
                Err(diagnostic) => reject(&diagnostic),
            }
        }
        EthercatAction::SetupLeave => {
            let path = session_path(invocation);
            match service.setup_leave(&path) {
                Ok(status) => {
                    emit_setup(invocation, &status);
                    0
                }
                Err(diagnostic) => reject(&diagnostic),
            }
        }
        EthercatAction::SetupStatus => {
            let path = session_path(invocation);
            match service.setup_status(&path) {
                Ok(status) => {
                    emit_setup(invocation, &status);
                    0
                }
                Err(diagnostic) => reject(&diagnostic),
            }
        }
    }
}

fn reject(diagnostic: &EngineeringDiagnostic) -> u8 {
    eprintln!("error[{}]: {}", diagnostic.code, diagnostic.message());
    1
}

fn emit_warnings(warnings: &[EngineeringDiagnostic]) {
    for warning in warnings {
        let message = warning.message();
        let detail = message
            .strip_prefix(warning.code)
            .and_then(|s| s.strip_prefix(": "))
            .unwrap_or(&message);
        eprintln!("warning[{}]: {detail}", warning.code);
    }
}

fn offline_dictionary(
    service: &EngineeringService,
    invocation: &Invocation,
    configuration: &EngineeringConfiguration,
    position: u16,
    identity: (u32, u32, u32),
) -> Result<sdo::ObjectDictionary, EngineeringDiagnostic> {
    let setup = session(invocation);
    if service.library().is_none()
        && setup.is_none()
        && let Some(objects) = configuration
            .devices
            .iter()
            .find(|d| d.position == position)
            .and_then(|d| d.esi.as_ref())
            .and_then(|e| e.objects.as_deref())
    {
        return Ok(sdo::ObjectDictionary::merge(position, objects, None, None));
    }
    service.object_dictionary(position, Some(identity), setup.as_ref())
}

fn device_identity(
    configuration: &EngineeringConfiguration,
    position: u16,
    operation: &'static str,
) -> Result<(String, (u32, u32, u32)), EngineeringDiagnostic> {
    configuration
        .devices
        .iter()
        .find(|device| device.position == position)
        .map(|device| {
            (
                device.name.clone(),
                (
                    device.identity.vendor_id,
                    device.identity.product_code,
                    device.identity.revision,
                ),
            )
        })
        .ok_or_else(|| {
            EngineeringDiagnostic::new(
                codes::MODE_INVALID,
                operation,
                "pass a configuration that defines the device at this position",
            )
            .with_position(position)
            .with_expected("a configured device at this position")
            .with_observed("no device in the engineering configuration")
        })
}

fn emit_dictionary(invocation: &Invocation, device: &str, dictionary: &ObjectDictionary) {
    if invocation.format.is_json() {
        let json = Json::object([
            ("device".into(), Json::string(device)),
            ("dictionary".into(), dictionary.to_json()),
        ]);
        print!("{}", json.render());
        return;
    }
    println!(
        "position: {} ({device}), {} object entr{}",
        dictionary.position,
        dictionary.objects.len(),
        if dictionary.objects.len() == 1 {
            "y"
        } else {
            "ies"
        }
    );
    for object in &dictionary.objects {
        println!(
            "{} `{}` type={} access={} source={} online-only={}",
            object.describe(),
            object.name.as_deref().unwrap_or("-"),
            object.data_type.as_deref().unwrap_or("-"),
            object.access.as_deref().unwrap_or("-"),
            object.source.as_str(),
            object.online_only
        );
        if let Some(description) = &object.description {
            println!("  description: {description}");
        }
        for conflict in &object.conflicts {
            println!(
                "  conflict {}: esi `{}` online `{}`",
                conflict.field, conflict.esi, conflict.online
            );
        }
    }
    if dictionary.is_empty() {
        println!("no object metadata available");
    }
}

fn emit_sdo_read(invocation: &Invocation, result: &SdoReadResult) {
    if invocation.format.is_json() {
        print!("{}", result.to_json().render());
        return;
    }
    println!("position: {} ({})", result.position, result.device);
    println!(
        "object: 0x{:04x}:{} `{}` type={} source={}",
        result.index,
        result.subindex,
        result.object_name.as_deref().unwrap_or("-"),
        result.declared_type.as_deref().unwrap_or("-"),
        result.source.as_str()
    );
    println!("value: {}", sdo_value_text(&result.value));
    println!("raw: {}", hex_bytes(&result.raw));
    println!(
        "al_state: {}",
        result
            .al_state
            .map_or_else(|| "-".to_owned(), |state| state.to_string())
    );
}

fn emit_sdo_write(invocation: &Invocation, result: &SdoWriteResult) {
    if invocation.format.is_json() {
        print!("{}", result.to_json().render());
        return;
    }
    println!("position: {} ({})", result.position, result.device);
    println!(
        "object: 0x{:04x}:{} `{}`",
        result.index,
        result.subindex,
        result.object_name.as_deref().unwrap_or("-")
    );
    println!("wrote: {}", sdo_value_text(&result.value));
    println!("raw: {}", hex_bytes(&result.raw));
    match result.verified {
        Some(true) => println!("read-back: match"),
        Some(false) => println!("read-back: different"),
        None => println!("read-back: unverified (unavailable, never reported as a match)"),
    }
    println!("persisted: false (a commissioning write is not a startup setting)");
}

fn sdo_value_text(value: &SdoData) -> String {
    match value {
        SdoData::Bool(value) => value.to_string(),
        SdoData::Unsigned(value) => value.to_string(),
        SdoData::Signed(value) => value.to_string(),
        SdoData::Float(value) => value.to_string(),
        SdoData::Text(value) => format!("\"{value}\""),
        SdoData::Bytes(bytes) => hex_bytes(bytes),
    }
}

fn hex_bytes(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}

fn session_path(invocation: &Invocation) -> PathBuf {
    PathBuf::from(
        invocation
            .ethercat
            .session
            .as_deref()
            .unwrap_or(DEFAULT_SESSION_FILE),
    )
}

/// The recorded setup session, when one exists and parses.
fn session(invocation: &Invocation) -> Option<SetupSession> {
    SetupSession::read_lossy(&session_path(invocation))
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

// Complete all checks before writing. Publish a completed file in the same
// directory so failed edits cannot truncate a user's working configuration.
fn persist_edit(
    path: &Path,
    draft: &EngineeringConfiguration,
    create: bool,
) -> std::io::Result<()> {
    use std::{fs, io::Write};
    if create {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(path)?;
        let result = file
            .write_all(draft.to_text().as_bytes())
            .and_then(|_| file.sync_all());
        if result.is_err() {
            drop(file);
            let _ = fs::remove_file(path);
        }
        return result;
    }
    let tmp = path.with_extension(format!("stc-{}.tmp", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&tmp)?;
    let result = (|| {
        file.set_permissions(fs::metadata(path)?.permissions())?;
        file.write_all(draft.to_text().as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    let _ = fs::remove_file(tmp);
    result
}

fn load_config(invocation: &Invocation) -> Result<EngineeringConfiguration, EngineeringDiagnostic> {
    let path = invocation
        .ethercat
        .config
        .as_deref()
        .expect("validated by the parser");
    let text = std::fs::read_to_string(path).map_err(|error| {
        EngineeringDiagnostic::new(
            codes::MODE_INVALID,
            "config.parse",
            "pass a readable draft or create it with `stc ethercat config init`",
        )
        .with_source(path)
        .with_observed(format!("cannot read the configuration: {error}"))
    })?;
    EngineeringConfiguration::parse(&text)
}

fn bound_channels(invocation: &Invocation) -> BTreeMap<String, Vec<String>> {
    let mut bound: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for entry in &invocation.ethercat.bound_channels {
        if let Some((device, channel)) = entry.split_once(':') {
            bound
                .entry(device.to_owned())
                .or_default()
                .push(channel.to_owned());
        }
    }
    bound
}

fn load_observed_config(
    invocation: &Invocation,
) -> Result<ObservedConfiguration, EngineeringDiagnostic> {
    let path = invocation
        .ethercat
        .observed_config
        .as_deref()
        .expect("validated by the parser");
    let text = std::fs::read_to_string(path).map_err(|error| {
        EngineeringDiagnostic::new(
            codes::CONFIG_IO,
            "config.diff",
            "record an observation and pass its readable JSON document",
        )
        .with_source(path)
        .with_observed(format!("cannot read the observation: {error}"))
    })?;
    ObservedConfiguration::parse(&text)
}

fn emit_config_diff(invocation: &Invocation, diff: &ConfigurationDiff) {
    if invocation.format.is_json() {
        println!("{}", diff.to_json().render());
        return;
    }
    println!(
        "master {}: {}",
        diff.master,
        if diff.is_match() {
            "configuration matches"
        } else {
            "configuration differs"
        }
    );
    for device in &diff.devices {
        println!(
            "  {} position {}: {}",
            device.name,
            device.position,
            device.result.as_str()
        );
        for check in &device.checks {
            let object = check.object.map_or_else(String::new, |(index, subindex)| {
                format!(" 0x{index:04x}:{subindex}")
            });
            let expected = check.expected.as_deref().unwrap_or("-");
            let observed = check.observed.as_deref().unwrap_or("-");
            println!(
                "    {:<12} {:<10}{:<12} expected: {expected}; observed: {observed}",
                check.result.as_str(),
                check.field,
                object
            );
        }
    }
    for position in &diff.extra {
        println!("  position {position}: observed but not configured");
    }
}

fn emit_startup_capture(invocation: &Invocation, output: &str, saved: &[(u16, String)]) {
    if invocation.format.is_json() {
        let json = Json::object([
            ("config".into(), Json::string(output)),
            (
                "saved".into(),
                Json::Array(
                    saved
                        .iter()
                        .map(|(position, id)| {
                            Json::object([
                                ("position".into(), Json::unsigned(u64::from(*position))),
                                ("id".into(), Json::string(id.as_str())),
                            ])
                        })
                        .collect(),
                ),
            ),
        ]);
        println!("{}", json.render());
        return;
    }
    for (position, id) in saved {
        println!("saved startup operation `{id}` at position {position}");
    }
    println!("wrote {output}");
}

fn emit_startup_saved(
    invocation: &Invocation,
    device: &str,
    position: u16,
    operation: &StartupOperation,
    path: &str,
) {
    if invocation.format.is_json() {
        let json = Json::object([
            ("config".into(), Json::string(path)),
            ("device".into(), Json::string(device)),
            ("position".into(), Json::unsigned(u64::from(position))),
            ("id".into(), Json::string(operation.id.as_str())),
            ("index".into(), Json::unsigned(u64::from(operation.index))),
            (
                "subindex".into(),
                Json::unsigned(u64::from(operation.subindex)),
            ),
            ("type".into(), Json::string(operation.value.type_name())),
            ("value".into(), Json::string(operation.value.profile_text())),
        ]);
        println!("{}", json.render());
        return;
    }
    println!(
        "saved startup operation `{}` on {device} (0x{:04x}:{}) = {} {}\nwrote {path}",
        operation.id,
        operation.index,
        operation.subindex,
        operation.value.type_name(),
        operation.value.profile_text()
    );
}

/// One divergence between the engineering projection and the profile.
pub(crate) struct ProjectionDifference {
    pub(crate) device: String,
    pub(crate) field: String,
    pub(crate) expected: String,
    pub(crate) observed: String,
}

/// Cross-checks the selected-mode projection against a machine profile.
///
/// Only the keys the projection owns are compared; profile keys the compiler
/// owns (such as `watchdog` or `recovery-cycles`) are not projection output and
/// are ignored. Profile devices the engineering file does not configure are
/// left alone: the profile may address other backends.
fn cross_check_projection(
    configuration: &EngineeringConfiguration,
    profile_path: &str,
) -> Result<Vec<ProjectionDifference>, EngineeringDiagnostic> {
    let text = std::fs::read_to_string(profile_path).map_err(|error| {
        EngineeringDiagnostic::new(
            codes::CONFIG_IO,
            "config.cross-check",
            "pass a readable machine profile to cross-check the projection",
        )
        .with_source(profile_path)
        .with_observed(format!("cannot read the profile: {error}"))
    })?;
    let profile =
        stc_manifest::parse_profile(&text, stc_span::FileId::new(0)).map_err(|errors| {
            let detail = errors.first().map_or_else(
                || "the profile is invalid".to_owned(),
                |error| format!("{}: {}", error.code, error.message),
            );
            EngineeringDiagnostic::new(
                codes::CONFIG_IO,
                "config.cross-check",
                "pass a valid machine profile to cross-check the projection",
            )
            .with_source(profile_path)
            .with_observed(detail)
        })?;
    projection_differences(configuration, &profile)
}

/// Compares a selected-mode projection against a parsed machine profile.
///
/// A build cross-checks the persisted projection without re-reading the file;
/// the CLI reads and parses first and then calls this function.
pub(crate) fn projection_differences(
    configuration: &EngineeringConfiguration,
    profile: &stc_manifest::Profile,
) -> Result<Vec<ProjectionDifference>, EngineeringDiagnostic> {
    let projection = ProfileProjection::from_configuration(configuration)?;
    let projected = projection.to_json();
    let Some(projected_devices) = projected.as_object().and_then(|root| root.get("device")) else {
        return Ok(Vec::new());
    };
    let Some(projected_devices) = projected_devices.as_object() else {
        return Ok(Vec::new());
    };
    let mut differences = Vec::new();
    for (name, expected) in projected_devices {
        let Some(device) = profile.devices.iter().find(|device| &device.name == name) else {
            differences.push(ProjectionDifference {
                device: name.clone(),
                field: "device".into(),
                expected: "a profile device table".into(),
                observed: "no profile device table".into(),
            });
            continue;
        };
        let observed = profile_device_json(&device.config);
        let Some(expected_fields) = expected.as_object() else {
            continue;
        };
        for (field, expected_value) in expected_fields {
            let observed_value = observed
                .as_object()
                .and_then(|observed| observed.get(field))
                .cloned()
                .unwrap_or(Json::Null);
            if &observed_value != expected_value {
                differences.push(ProjectionDifference {
                    device: name.clone(),
                    field: field.clone(),
                    expected: expected_value.render(),
                    observed: observed_value.render(),
                });
            }
        }
    }
    Ok(differences)
}

/// Normalizes one profile device table to the projection's value shape.
fn profile_device_json(config: &stc_manifest::ConfigValue) -> Json {
    let stc_manifest::ConfigValue::Table(table) = config else {
        return Json::Object(BTreeMap::new());
    };
    let mut out = BTreeMap::new();
    for key in ["master", "position", "serial", "alias"] {
        if let Some(value) = table.get(key) {
            out.insert(key.to_owned(), profile_number(value));
        }
    }
    for key in ["vendor", "product", "revision"] {
        if let Some(value) = table.get(key) {
            out.insert(key.to_owned(), profile_index(value));
        }
    }
    out.insert(
        "mode".into(),
        table.get("mode").map_or(Json::Null, project_value),
    );
    out.insert(
        "syncs".into(),
        Json::Array(
            profile_tables(table.get("syncs"))
                .into_iter()
                .map(|sync| {
                    Json::object([
                        (
                            "index".into(),
                            sync.get("index").map_or(Json::Null, profile_index),
                        ),
                        (
                            "direction".into(),
                            sync.get("direction").map_or(Json::Null, project_value),
                        ),
                        (
                            "pdos".into(),
                            Json::Array(
                                profile_tables(sync.get("pdos"))
                                    .into_iter()
                                    .map(|pdo| {
                                        Json::object([
                                            (
                                                "index".into(),
                                                pdo.get("index").map_or(Json::Null, profile_index),
                                            ),
                                            (
                                                "entries".into(),
                                                Json::Array(
                                                    profile_tables(pdo.get("entries"))
                                                        .into_iter()
                                                        .map(|entry| {
                                                            Json::object([
                                                                (
                                                                    "index".into(),
                                                                    entry.get("index").map_or(
                                                                        Json::Null,
                                                                        profile_index,
                                                                    ),
                                                                ),
                                                                (
                                                                    "subindex".into(),
                                                                    entry.get("subindex").map_or(
                                                                        Json::Null,
                                                                        profile_number,
                                                                    ),
                                                                ),
                                                                (
                                                                    "bits".into(),
                                                                    entry.get("bits").map_or(
                                                                        Json::Null,
                                                                        profile_number,
                                                                    ),
                                                                ),
                                                            ])
                                                        })
                                                        .collect(),
                                                ),
                                            ),
                                        ])
                                    })
                                    .collect(),
                            ),
                        ),
                    ])
                })
                .collect(),
        ),
    );
    out.insert(
        "pdo-channels".into(),
        Json::Array(
            profile_tables(table.get("pdo-channels"))
                .into_iter()
                .map(|channel| {
                    let entry = channel.get("entry").and_then(profile_table);
                    Json::object([
                        (
                            "name".into(),
                            channel.get("name").map_or(Json::Null, project_value),
                        ),
                        (
                            "entry".into(),
                            entry.map_or(Json::Null, |entry| {
                                Json::object([
                                    (
                                        "index".into(),
                                        entry.get("index").map_or(Json::Null, profile_index),
                                    ),
                                    (
                                        "subindex".into(),
                                        entry.get("subindex").map_or(Json::Null, profile_number),
                                    ),
                                ])
                            }),
                        ),
                        (
                            "bit".into(),
                            channel.get("bit").map_or(Json::Null, profile_number),
                        ),
                        (
                            "width".into(),
                            channel.get("width").map_or(Json::Null, profile_number),
                        ),
                    ])
                })
                .collect(),
        ),
    );
    out.insert(
        "dc".into(),
        table
            .get("dc")
            .and_then(profile_table)
            .map_or(Json::Null, |dc| {
                Json::object([
                    (
                        "assign-activate".into(),
                        dc.get("assign-activate").map_or(Json::Null, profile_number),
                    ),
                    (
                        "sync0-cycle".into(),
                        dc.get("sync0-cycle").map_or(Json::Null, profile_number),
                    ),
                    (
                        "sync0-shift".into(),
                        dc.get("sync0-shift").map_or(Json::Null, profile_number),
                    ),
                    (
                        "sync1-cycle".into(),
                        dc.get("sync1-cycle").map_or(Json::Null, profile_number),
                    ),
                    (
                        "sync1-shift".into(),
                        dc.get("sync1-shift").map_or(Json::Null, profile_number),
                    ),
                ])
            }),
    );
    out.insert(
        "startup".into(),
        Json::Array(
            profile_tables(table.get("startup"))
                .into_iter()
                .map(|operation| {
                    let field = |key: &str, number: bool| {
                        operation.get(key).map_or(Json::Null, |value| {
                            if number {
                                profile_number(value)
                            } else {
                                project_value(value)
                            }
                        })
                    };
                    Json::object([
                        ("id".into(), field("id", false)),
                        ("action".into(), field("action", false)),
                        (
                            "index".into(),
                            operation.get("index").map_or(Json::Null, profile_index),
                        ),
                        ("width".into(), field("width", true)),
                        ("subindex".into(), field("subindex", true)),
                        ("type".into(), field("type", false)),
                        ("value".into(), field("value", false)),
                        ("state".into(), field("state", false)),
                        ("verify".into(), field("verify", false)),
                        ("timeout-ms".into(), field("timeout-ms", true)),
                    ])
                })
                .collect(),
        ),
    );
    Json::Object(out)
}

fn profile_table(
    value: &stc_manifest::ConfigValue,
) -> Option<&BTreeMap<String, stc_manifest::ConfigValue>> {
    match value {
        stc_manifest::ConfigValue::Table(table) => Some(table),
        _ => None,
    }
}

fn profile_tables(
    value: Option<&stc_manifest::ConfigValue>,
) -> Vec<&BTreeMap<String, stc_manifest::ConfigValue>> {
    match value {
        Some(stc_manifest::ConfigValue::Array(items)) => {
            items.iter().filter_map(profile_table).collect()
        }
        _ => Vec::new(),
    }
}

fn project_value(value: &stc_manifest::ConfigValue) -> Json {
    match value {
        stc_manifest::ConfigValue::String(text) => Json::string(text.as_str()),
        stc_manifest::ConfigValue::Integer(number) => Json::signed(*number),
        stc_manifest::ConfigValue::Boolean(flag) => Json::Bool(*flag),
        stc_manifest::ConfigValue::Datetime(text) => Json::string(text.as_str()),
        stc_manifest::ConfigValue::Float(number) => Json::string(number.to_string()),
        stc_manifest::ConfigValue::Array(items) => {
            Json::Array(items.iter().map(project_value).collect())
        }
        stc_manifest::ConfigValue::Table(table) => Json::Object(
            table
                .iter()
                .map(|(key, value)| (key.clone(), project_value(value)))
                .collect(),
        ),
    }
}

fn profile_number(value: &stc_manifest::ConfigValue) -> Json {
    match value {
        stc_manifest::ConfigValue::Integer(number) => Json::signed(*number),
        _ => project_value(value),
    }
}

fn profile_index(value: &stc_manifest::ConfigValue) -> Json {
    match value {
        stc_manifest::ConfigValue::Integer(number) => Json::signed(*number),
        stc_manifest::ConfigValue::String(text) => {
            let text = text.trim();
            let digits = text
                .strip_prefix("0x")
                .or_else(|| text.strip_prefix("0X"))
                .or_else(|| text.strip_prefix("#x"))
                .or_else(|| text.strip_prefix("#X"))
                .unwrap_or(text);
            match u64::from_str_radix(digits, 16) {
                Ok(number) => Json::unsigned(number),
                Err(_) => Json::string(text),
            }
        }
        other => project_value(other),
    }
}

fn emit_projection_check(
    invocation: &Invocation,
    report: &ConfigurationReport,
    profile: &str,
    differences: &[ProjectionDifference],
) {
    if invocation.format.is_json() {
        let json = Json::object([
            ("report".into(), report.to_json()),
            (
                "projection".into(),
                Json::object([
                    ("profile".into(), Json::string(profile)),
                    ("match".into(), Json::Bool(differences.is_empty())),
                    (
                        "differences".into(),
                        Json::Array(
                            differences
                                .iter()
                                .map(|difference| {
                                    Json::object([
                                        ("device".into(), Json::string(difference.device.as_str())),
                                        ("field".into(), Json::string(difference.field.as_str())),
                                        (
                                            "expected".into(),
                                            Json::string(difference.expected.as_str()),
                                        ),
                                        (
                                            "observed".into(),
                                            Json::string(difference.observed.as_str()),
                                        ),
                                    ])
                                })
                                .collect(),
                        ),
                    ),
                ]),
            ),
        ]);
        print!("{}", json.render());
        return;
    }
    emit_config_report(invocation, report);
    if differences.is_empty() {
        println!("projection: matches {profile}");
        return;
    }
    println!("projection: differs from {profile}");
    for difference in differences {
        println!(
            "  {} {}: expected {}; observed {}",
            difference.device, difference.field, difference.expected, difference.observed
        );
    }
}

fn load_topology(invocation: &Invocation) -> Result<Topology, EngineeringDiagnostic> {
    let path = invocation
        .ethercat
        .topology
        .as_deref()
        .expect("validated by the parser");
    let text = std::fs::read_to_string(path).map_err(|error| {
        EngineeringDiagnostic::new(
            codes::TOPOLOGY_POSITION,
            "topology.show",
            "pass a readable topology draft, or capture one with `topology capture`",
        )
        .with_source(path)
        .with_observed(format!("cannot read the draft: {error}"))
    })?;
    Topology::parse(&text)
}

fn write_topology(path: &Path, topology: &Topology) -> Result<(), EngineeringDiagnostic> {
    std::fs::write(path, topology.to_text()).map_err(|error| {
        EngineeringDiagnostic::new(
            codes::TOPOLOGY_POSITION,
            "topology.capture",
            "pass a writable output path for the draft",
        )
        .with_source(path.display().to_string())
        .with_observed(format!("cannot write the draft: {error}"))
    })
}

/// Reads a recorded observation, or scans the bus when none was supplied.
fn load_observed(
    invocation: &Invocation,
    service: &EngineeringService,
) -> Result<ObservedTopology, EngineeringDiagnostic> {
    match &invocation.ethercat.observed {
        Some(path) => {
            let text = std::fs::read_to_string(path).map_err(|error| {
                EngineeringDiagnostic::new(
                    codes::TOPOLOGY_POSITION,
                    "topology.observe",
                    "pass a readable observation file, or scan the bus without `--observed`",
                )
                .with_source(path.as_str())
                .with_observed(format!("cannot read the observation: {error}"))
            })?;
            ObservedTopology::parse(&text)
        }
        None => service.scan(session(invocation).as_ref()),
    }
}

fn emit_descriptions(
    invocation: &Invocation,
    service: &EngineeringService,
    descriptions: &[DescriptionSummary],
) {
    if invocation.format.is_json() {
        let json = Json::object([
            (
                "descriptions".into(),
                Json::Array(
                    descriptions
                        .iter()
                        .map(DescriptionSummary::to_json)
                        .collect(),
                ),
            ),
            (
                "problems".into(),
                Json::Array(
                    service
                        .problems()
                        .iter()
                        .map(EngineeringDiagnostic::to_json)
                        .collect(),
                ),
            ),
        ]);
        print!("{}", json.render());
    } else {
        for problem in service.problems() {
            eprintln!("warning: {}", problem.message());
        }
        if descriptions.is_empty() {
            println!("no ESI device descriptions found");
            return;
        }
        for description in descriptions {
            if description.invisible {
                println!(
                    "{}#{}: {} ({}) vendor=#x{:08x} invisible (no bus position)",
                    description.source.display(),
                    description.device_index,
                    description.type_name,
                    description.name,
                    description.vendor_id
                );
                continue;
            }
            println!(
                "{}#{}: {} ({}) vendor=#x{:08x} product=#x{:08x} revision=#x{:08x}",
                description.source.display(),
                description.device_index,
                description.type_name,
                description.name,
                description.vendor_id,
                description.product_code,
                description.revision
            );
        }
    }
}

fn emit_inspection(invocation: &Invocation, inspection: &SourceInspection) {
    if invocation.format.is_json() {
        print!("{}", inspection.to_json().render());
        return;
    }
    println!("source: {}", inspection.source.display());
    println!(
        "vendor: #x{:08x} ({})",
        inspection.vendor_id, inspection.vendor_name
    );
    if !inspection.pinned && !inspection.devices.is_empty() {
        println!("revision: unpinned (highest declared revision selected)");
    }
    for device in &inspection.devices {
        println!(
            "device: {} ({}) vendor=#x{:08x} product=#x{:08x} revision=#x{:08x}",
            device.type_name, device.name, device.vendor_id, device.product_code, device.revision
        );
        println!("  digest: {}", device.digest);
        println!("  sync managers: {}", device.sync_managers.len());
        println!(
            "  pdos: rx={} tx={}",
            device.rx_pdos.len(),
            device.tx_pdos.len()
        );
        for (direction, pdo) in device.pdos() {
            println!(
                "    {} 0x{:04x} sm={} fixed={} mandatory={} exclude={:?} excluded-sm={:?} entries={}",
                direction.as_str(),
                pdo.index,
                pdo.sm.map_or_else(|| "-".to_owned(), |sm| sm.to_string()),
                pdo.fixed,
                pdo.mandatory,
                pdo.exclude,
                pdo.excluded_sm,
                pdo.entries.len()
            );
            for entry in &pdo.entries {
                println!(
                    "      entry 0x{:04x}:{} bits={} name={} type={}",
                    entry.index,
                    entry.subindex,
                    entry.bit_len,
                    entry.name.as_deref().unwrap_or("-"),
                    entry.data_type.as_deref().unwrap_or("-")
                );
            }
        }
        match &device.dc {
            None => println!("  dc: none declared"),
            Some(dc) => {
                for mode in &dc.op_modes {
                    println!(
                        "  dc op mode {} `{}` assign-activate=#x{:04x} sync0={} factor={:?} shift0={} sync1={:?} shift1={:?}",
                        mode.index,
                        mode.name,
                        mode.assign_activate,
                        mode.sync0_cycle,
                        mode.sync0_factor,
                        mode.sync0_shift,
                        mode.sync1_cycle,
                        mode.sync1_shift
                    );
                    if let Some(description) = &mode.description {
                        println!("      description: {description}");
                    }
                }
            }
        }
        println!(
            "  coe: sdo-info={} pdo-assign={} pdo-config={} complete-access={}",
            device.mailbox.sdo_info,
            device.mailbox.pdo_assign,
            device.mailbox.pdo_config,
            device.mailbox.complete_access
        );
        println!("  dictionary objects: {}", device.dictionary.len());
    }
    for unsupported in &inspection.unsupported {
        println!("unsupported: {unsupported}");
    }
}

fn emit_topology(
    invocation: &Invocation,
    topology: &Topology,
    diagnostic: Option<&EngineeringDiagnostic>,
) {
    if invocation.format.is_json() {
        let json = Json::object([
            ("topology".into(), topology.to_json()),
            ("valid".into(), Json::Bool(diagnostic.is_none())),
            (
                "diagnostics".into(),
                Json::Array(
                    diagnostic
                        .iter()
                        .map(|diagnostic| diagnostic.to_json())
                        .collect(),
                ),
            ),
        ]);
        print!("{}", json.render());
        return;
    }
    println!(
        "topology: master {}, {} device(s)",
        topology.master,
        topology.devices.len()
    );
    for device in &topology.devices {
        println!(
            "  position {}: {} identity={}",
            device.position,
            device.name,
            device.identity.describe()
        );
        println!(
            "    serial: {}  alias: {}",
            device
                .serial
                .map_or_else(|| "none".to_owned(), |value| value.to_string()),
            device
                .alias
                .map_or_else(|| "none".to_owned(), |value| value.to_string())
        );
    }
    match diagnostic {
        Some(diagnostic) => eprintln!("error[{}]: {}", diagnostic.code, diagnostic.message()),
        None => println!("valid: dense positions with exact identities"),
    }
}

fn emit_observed(invocation: &Invocation, observed: &ObservedTopology) {
    if invocation.format.is_json() {
        print!("{}", observed.to_json().render());
        return;
    }
    println!("master: {}", observed.master);
    if observed.slaves.is_empty() {
        println!("no slaves respond on the bus");
        return;
    }
    for slave in &observed.slaves {
        println!(
            "position {}: online={} al_state={} vendor=#x{:08x} product=#x{:08x} revision=#x{:08x}",
            slave.position,
            slave.online,
            slave
                .al_state
                .map_or_else(|| "-".to_owned(), |state| state.to_string()),
            slave.vendor_id,
            slave.product_code,
            slave.revision
        );
        println!(
            "  serial: {}  alias: {}",
            slave
                .serial
                .map_or_else(|| "not readable".to_owned(), |value| value.to_string()),
            slave
                .alias
                .map_or_else(|| "not readable".to_owned(), |value| value.to_string())
        );
    }
}

fn emit_comparison(invocation: &Invocation, comparison: &TopologyComparison) {
    if invocation.format.is_json() {
        print!("{}", comparison.to_json().render());
        return;
    }
    println!("master: {}", comparison.master);
    for position in &comparison.positions {
        println!(
            "position {} ({}): {}",
            position.position,
            position.device,
            position.result.as_str()
        );
        for check in &position.checks {
            println!("  {}", check_line(check));
        }
    }
    for slave in &comparison.extra {
        println!(
            "extra slave at position {}: vendor=#x{:08x} product=#x{:08x} revision=#x{:08x}",
            slave.position, slave.vendor_id, slave.product_code, slave.revision
        );
    }
    for diagnostic in &comparison.diagnostics {
        println!("diagnostic: {}", diagnostic.message());
    }
    let matched = comparison
        .positions
        .iter()
        .filter(|position| position.result.is_clean())
        .count();
    println!(
        "summary: {matched} of {} positions match, {} extra slave(s)",
        comparison.positions.len(),
        comparison.extra.len()
    );
    if comparison.is_match() {
        println!("result: match");
    } else {
        println!("result: different");
    }
}

fn emit_capture(invocation: &Invocation, output: &str, topology: &Topology) {
    if invocation.format.is_json() {
        let json = Json::object([
            ("output".into(), Json::string(output)),
            ("topology".into(), topology.to_json()),
        ]);
        print!("{}", json.render());
        return;
    }
    println!(
        "captured {} device(s) into {output}",
        topology.devices.len()
    );
    println!("serial and alias are captured only with `--pin-serial` and `--pin-alias`");
}

fn emit_slave(invocation: &Invocation, inspection: &SlaveInspection) {
    if invocation.format.is_json() {
        print!("{}", inspection.to_json().render());
        return;
    }
    println!("position: {}", inspection.position);
    match &inspection.observed {
        None => println!("observed: no slave responds at this position"),
        Some(slave) => {
            println!(
                "observed: online={} al_state={} vendor=#x{:08x} product=#x{:08x} revision=#x{:08x}",
                slave.online,
                slave
                    .al_state
                    .map_or_else(|| "-".to_owned(), |state| state.to_string()),
                slave.vendor_id,
                slave.product_code,
                slave.revision
            );
            println!(
                "  serial: {}  alias: {}",
                slave
                    .serial
                    .map_or_else(|| "not readable".to_owned(), |value| value.to_string()),
                slave
                    .alias
                    .map_or_else(|| "not readable".to_owned(), |value| value.to_string())
            );
        }
    }
    match &inspection.configured {
        None => println!("configured: no project device at this position"),
        Some(device) => println!(
            "configured: {} identity={}",
            device.name,
            device.identity.describe()
        ),
    }
    println!("result: {}", inspection.result.as_str());
    for check in &inspection.checks {
        println!("  {}", check_line(check));
    }
    for diagnostic in &inspection.diagnostics {
        println!("diagnostic: {}", diagnostic.message());
    }
}

fn check_line(check: &FieldCheck) -> String {
    let mut line = format!("{}: {}", check.field, check.result.as_str());
    match (&check.expected, &check.observed) {
        (Some(expected), Some(observed)) => {
            line.push_str(&format!(" (expected {expected}, observed {observed})"));
        }
        (None, Some(observed)) => line.push_str(&format!(" ({observed})")),
        (Some(expected), None) => line.push_str(&format!(" ({expected})")),
        (None, None) => {}
    }
    line
}

fn emit_live_pdos(invocation: &Invocation, live: &LivePdoState) {
    if invocation.format.is_json() {
        print!("{}", live.to_json().render());
        return;
    }
    println!("position: {}", live.position);
    if live.assignment.is_empty() && live.mapping.is_empty() {
        println!("read-back: unavailable (verification reports `unverified`, never a match)");
        return;
    }
    for assignment in &live.assignment {
        let pdos = assignment
            .pdos
            .iter()
            .map(|index| format!("0x{index:04x}"))
            .collect::<Vec<_>>()
            .join(", ");
        println!("sync manager {}: {pdos}", assignment.sm);
    }
    for mapping in &live.mapping {
        println!("pdo 0x{:04x}:", mapping.pdo);
        for entry in &mapping.entries {
            println!(
                "  entry 0x{:04x}:{} bits={}",
                entry.index, entry.subindex, entry.bit_len
            );
        }
    }
}

fn emit_config(invocation: &Invocation, configuration: &EngineeringConfiguration) {
    if invocation.format.is_json() {
        print!("{}", configuration.to_json().render());
        return;
    }
    println!(
        "configuration: master {}, {} device(s)",
        configuration.master,
        configuration.slot_count()
    );
    for slot in 0..configuration.slot_count() {
        if let Some(m) = configuration
            .invisible
            .iter()
            .find(|m| usize::from(m.slot) == slot)
        {
            println!(
                "  slot {slot}: {} {} (invisible, no bus position)",
                m.name, m.type_name
            );
            continue;
        }
        let Some(pos) = configuration.bus_position(slot as u16) else {
            continue;
        };
        let Some(device) = configuration.devices.iter().find(|d| d.position == pos) else {
            continue;
        };
        if !configuration.invisible.is_empty() {
            print!("  slot {slot},");
        }
        println!(
            "  position {}: {} identity={} selected={} modes={}",
            device.position,
            device.name,
            device.identity.describe(),
            device.selected,
            device.modes.len()
        );
        if let Some(esi) = &device.esi {
            println!("    esi: {} ({})", esi.source, esi.digest);
        } else {
            println!("    esi: none persisted");
        }
        for mode in &device.modes {
            let marker = if mode.name == device.selected {
                "*"
            } else {
                " "
            };
            if let Some(description) = &mode.description {
                println!("      {}: {description}", mode.name);
            }
            let dc = match &mode.dc {
                DcChoice::FreeRun => "free-run".to_owned(),
                DcChoice::OpMode(timing) => {
                    format!("op-mode `{}` sync0={} ns", timing.name, timing.sync0_cycle)
                }
            };
            println!(
                "    {marker} {}: {} PDO(s), {} channel(s), {} startup op(s), dc {dc}",
                mode.name,
                mode.pdos.pdos.len(),
                mode.channels.len(),
                mode.startup.len()
            );
        }
    }
}

fn emit_config_report(invocation: &Invocation, report: &ConfigurationReport) {
    if invocation.format.is_json() {
        print!("{}", report.to_json().render());
        return;
    }
    println!("master: {}", report.master);
    for device in &report.devices {
        println!(
            "position {} ({}): {} selected={} esi-resolved={}",
            device.position,
            device.name,
            if device.result.is_some() {
                "invalid"
            } else {
                "valid"
            },
            device.selected.as_deref().unwrap_or("none"),
            device.esi_resolved
        );
    }
    for diagnostic in &report.diagnostics {
        println!("diagnostic: {}", diagnostic.message());
    }
    println!(
        "result: {}",
        if report.is_valid() {
            "valid"
        } else {
            "invalid"
        }
    );
}

fn emit_setup(invocation: &Invocation, status: &SetupStatus) {
    if invocation.format.is_json() {
        print!("{}", status.to_json().render());
        return;
    }
    match &status.session {
        None => println!("setup: not active"),
        Some(session) => println!(
            "setup: active (session {}, pid {}, master {}, started {})",
            session.session, session.pid, session.master, session.started_unix
        ),
    }
    match (status.master_held, &status.master_owner) {
        (Some(true), Some(owner)) => println!("master: held by `{owner}`"),
        (Some(false), Some(owner)) => {
            println!("master: owned by `{owner}` (ownership conflict; no automatic stop)");
        }
        (_, Some(owner)) => println!("master: owned by `{owner}`"),
        (_, None) => println!("master: no owner reported (idle or not observable on this host)"),
    }
    if status.recovered {
        println!("recovered: an unreadable session record was discarded");
    }
    if status.session.is_some() && status.master_held.is_none() {
        println!(
            "note: the master reservation lapses with the owning process; run `stc ethercat \
             setup leave` to clear a session left by an interrupted invocation"
        );
    }
}
