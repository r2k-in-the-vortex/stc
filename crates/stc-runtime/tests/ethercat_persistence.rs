//! WL-7 phase 5 configuration-persistence, projection and diff tests.
//!
//! The suite runs offline on every host: the engineering file, the recorded
//! observation and the compiler-facing projection are all plain documents.

use stc_got::json::Json;
use stc_runtime::ethercat::config::{
    DcChoice, EngineeringConfiguration, SdoValue, StartupAction, StartupOperation, StartupState,
    StartupVerification,
};
use stc_runtime::ethercat::diagnostics::codes;
use stc_runtime::ethercat::diff::{
    CaptureSelection, ObservedConfiguration, ObservedDevice, capture_startup_values,
    compare_configuration,
};
use stc_runtime::ethercat::esi::model::PdoDirection;
use stc_runtime::ethercat::projection::ProfileProjection;
use stc_runtime::ethercat::topology::CheckResult;

const PDOS: &str = r#"[
  {"direction":"rx","index":5632,"sm":2,"fixed":false,"mandatory":false,
   "entries":[{"index":28672,"subindex":1,"bit_len":16,"declared_in":5632}]},
  {"direction":"tx","index":6656,"sm":3,"fixed":false,"mandatory":false,
   "entries":[{"index":24576,"subindex":1,"bit_len":16,"declared_in":6656}]}
]"#;

const STARTUP: &str = r#"{"id":"op","action":"write","index":24672,"subindex":0,
  "value":{"type":"unsigned","value":8},"width":32,"state":"preop","verify":"required",
  "timeout_ms":1000}"#;

fn document(serial: &str, alias: &str) -> String {
    format!(
        r#"{{
  "format": 1,
  "protocol": "stc-ethercat-config/1",
  "master": 0,
  "devices": [
    {{
      "name": "servo",
      "position": 0,
      "vendor_id": 6,
      "product_code": 257,
      "revision": 1,
      "serial": {serial},
      "alias": {alias},
      "esi": {{"source": "esi/servo.xml", "digest": "digest"}},
      "mailbox": {{"pdo_assign": true, "pdo_config": true}},
      "selected": "production",
      "modes": [
        {{
          "name": "production",
          "description": "production mode",
          "provenance": "ESI op mode 0",
          "pdos": {PDOS},
          "channels": [
            {{"name": "out0", "pdo": 5632, "entry": {{"index": 28672, "subindex": 1}},
              "direction": "rx", "bit": 0, "width": 16}},
            {{"name": "in0", "pdo": 6656, "entry": {{"index": 24576, "subindex": 1}},
              "direction": "tx", "bit": 0, "width": 16}}
          ],
          "startup": [{STARTUP}],
          "dc": {{"mode": "free-run"}}
        }},
        {{
          "name": "commissioning",
          "description": "commissioning mode",
          "provenance": null,
          "pdos": {PDOS},
          "channels": [
            {{"name": "alt_out", "pdo": 5632, "entry": {{"index": 28672, "subindex": 1}},
              "direction": "rx", "bit": 0, "width": 16}}
          ],
          "startup": [{STARTUP}],
          "dc": {{"mode": "free-run"}}
        }}
      ]
    }}
  ]
}}"#
    )
}

fn configuration() -> EngineeringConfiguration {
    EngineeringConfiguration::parse(&document("123456", "7")).expect("valid configuration")
}

fn observed_document() -> String {
    r#"{
  "format": 1,
  "protocol": "stc-ethercat-observed/1",
  "master": 0,
  "devices": [
    {
      "position": 0,
      "vendor_id": 6,
      "product_code": 257,
      "revision": 1,
      "serial": 123456,
      "alias": 7,
      "pdos": {
        "assignment": [{"sm": 2, "pdos": [5632]}, {"sm": 3, "pdos": [6656]}],
        "mapping": [
          {"pdo": 5632, "entries": [{"index": 28672, "subindex": 1, "bit_len": 16}]},
          {"pdo": 6656, "entries": [{"index": 24576, "subindex": 1, "bit_len": 16}]}
        ]
      },
      "sdo": [
        {"index": 24672, "subindex": 0, "value": {"type": "unsigned", "value": 8}}
      ]
    }
  ]
}"#
    .to_owned()
}

fn temp_path(name: &str) -> std::path::PathBuf {
    let directory = std::env::temp_dir().join(format!("stc-wl7-p5-{}", std::process::id()));
    std::fs::create_dir_all(&directory).expect("temp directory");
    directory.join(name)
}

#[test]
fn the_configuration_round_trips_and_saves_canonically() {
    let configuration = configuration();
    assert_eq!(configuration.devices[0].serial, Some(123_456));
    assert_eq!(configuration.devices[0].alias, Some(7));
    assert_eq!(configuration.devices[0].position, 0);
    assert_eq!(
        configuration.topology().devices[0].serial,
        Some(123_456),
        "the persisted instance check is a hard desired-topology check"
    );

    let text = configuration.to_text();
    let reparsed = EngineeringConfiguration::parse(&text).expect("canonical text parses");
    assert_eq!(configuration, reparsed);
    assert_eq!(text, reparsed.to_text());

    let path = temp_path("io.json");
    configuration.save(&path).expect("save succeeds");
    assert_eq!(
        EngineeringConfiguration::load(&path).expect("load succeeds"),
        configuration
    );
    let saved = std::fs::read_to_string(&path).expect("saved text");
    configuration.save(&path).expect("second save succeeds");
    assert_eq!(
        std::fs::read_to_string(&path).expect("saved text"),
        saved,
        "saving an unedited configuration reproduces the same bytes"
    );
    std::fs::remove_file(&path).expect("cleanup");
}

#[test]
fn a_missing_configuration_reports_the_io_code() {
    let path = temp_path("does-not-exist.json");
    let error = EngineeringConfiguration::load(&path).expect_err("missing file");
    assert_eq!(error.code, codes::CONFIG_IO);
    assert_eq!(error.operation, "config.load");
}

#[test]
fn the_retired_startup_timeout_is_rejected_by_the_schema() {
    for key in ["startup-timeout", "startup_timeout"] {
        let text = document("null", "null").replace(
            "\"position\": 0,",
            &format!("\"position\": 0, \"{key}\": \"5s\","),
        );
        let error = EngineeringConfiguration::parse(&text).expect_err("retired key");
        assert_eq!(error.code, codes::CONFIG_PERSISTENCE);
        assert!(
            error.message().contains(key),
            "the message names the retired key: {}",
            error.message()
        );
    }

    let mode_level = document("null", "null").replace(
        "\"dc\": {\"mode\": \"free-run\"}",
        "\"startup-timeout\": \"5s\", \"dc\": {\"mode\": \"free-run\"}",
    );
    assert_eq!(
        EngineeringConfiguration::parse(&mode_level)
            .expect_err("retired mode key")
            .code,
        codes::CONFIG_PERSISTENCE
    );
}

#[test]
fn typed_startup_values_keep_exact_float_bits() {
    assert_eq!(SdoValue::parse("f32", "1.5"), Ok(SdoValue::float32(1.5)));
    assert_eq!(
        SdoValue::parse("f64", "-0.25"),
        Ok(SdoValue::float64(-0.25))
    );
    assert_eq!(
        SdoValue::parse("unsigned", "0x10"),
        Ok(SdoValue::Unsigned(16))
    );
    assert_eq!(SdoValue::parse("signed", "-8"), Ok(SdoValue::Signed(-8)));
    assert_eq!(
        SdoValue::parse("bytes", "0x0102"),
        Ok(SdoValue::Bytes(vec![0x01, 0x02]))
    );
    assert_eq!(SdoValue::parse("bool", "true"), Ok(SdoValue::Bool(true)));
    assert!(SdoValue::parse("unsigned", "1.5").is_err());
    assert!(SdoValue::parse("bytes", "0x1").is_err());

    let float = SdoValue::float32(0.1);
    assert_eq!(float.type_name(), "f32");
    assert_eq!(float.profile_text(), "0.1");
    assert_eq!(
        SdoValue::float32(f32::from_bits(0x3dcc_cccd)),
        SdoValue::parse("f32", "0.1").expect("parse")
    );
    let rendered = float.to_json().render();
    assert!(rendered.contains("\"type\": \"f32\""), "{rendered}");
    assert!(rendered.contains("\"value\": \"0.1\""), "{rendered}");

    let mut configuration = configuration();
    configuration.devices[0].modes[0].startup[0].value = float.clone();
    assert_eq!(
        EngineeringConfiguration::parse(&configuration.to_text())
            .expect("float startup value round-trips")
            .devices[0]
            .modes[0]
            .startup[0]
            .value,
        float
    );
}

#[test]
fn startup_settings_save_only_into_the_selected_mode() {
    let mut configuration = configuration();
    let device = &mut configuration.devices[0];
    let operation = StartupOperation {
        id: "captured-target".into(),
        action: StartupAction::Write,
        index: 0x6060,
        subindex: 0,
        value: SdoValue::Signed(8),
        width: 8,
        state: StartupState::PreOp,
        verify: StartupVerification::BestEffort,
        timeout_ms: 1_000,
    };
    device.save_startup(operation.clone()).expect("save");
    assert_eq!(device.modes[0].startup.len(), 2);
    assert_eq!(device.modes[1].startup.len(), 1, "an alternate is inert");

    assert_eq!(
        device
            .save_startup(operation.clone())
            .expect_err("duplicate id")
            .code,
        codes::MODE_INVALID
    );

    let mut pdo_object = operation.clone();
    pdo_object.id = "pdo-object".into();
    pdo_object.index = 0x1600;
    assert_eq!(
        device
            .save_startup(pdo_object)
            .expect_err("PDO configuration object")
            .code,
        codes::MODE_INVALID
    );

    let mut verify_without_readback = operation.clone();
    verify_without_readback.id = "verify-none".into();
    verify_without_readback.action = StartupAction::Verify;
    verify_without_readback.verify = StartupVerification::None;
    assert_eq!(
        device
            .save_startup(verify_without_readback)
            .expect_err("verify needs a read-back")
            .code,
        codes::MODE_INVALID
    );

    let mut missing_mode = device.clone();
    missing_mode.selected = "absent".into();
    assert_eq!(
        missing_mode
            .save_startup(operation)
            .expect_err("no selected mode")
            .code,
        codes::MODE_INVALID
    );
}

#[test]
fn the_projection_covers_only_the_selected_mode() {
    let configuration = configuration();
    let projection = ProfileProjection::from_configuration(&configuration).expect("projection");
    assert_eq!(projection.master, 0);
    assert_eq!(projection.devices.len(), 1);
    let device = &projection.devices[0];
    assert_eq!(device.mode, "production");
    assert_eq!(device.serial, Some(123_456));
    assert_eq!(device.alias, Some(7));
    assert_eq!(device.dc, None, "free-run has no DC table");
    assert_eq!(device.syncs.len(), 2);
    assert_eq!(device.syncs[0].index, 2);
    assert_eq!(device.syncs[0].direction, PdoDirection::Rx);
    assert_eq!(device.syncs[1].direction, PdoDirection::Tx);
    assert_eq!(device.channels.len(), 2);

    let text = projection.to_text();
    assert_eq!(
        text,
        projection.to_text(),
        "the projection is deterministic"
    );
    assert!(text.contains("[device.servo]"));
    assert!(text.contains("mode = \"production\""));
    assert!(text.contains("[[device.servo.syncs]]"));
    assert!(text.contains("watchdog = \"enable\""));
    assert!(text.contains("index = \"0x1600\""));
    assert!(text.contains("width = 16"));
    assert!(text.contains("[[device.servo.startup]]"));
    assert!(!text.contains("commissioning"));
    assert!(!text.contains("alt_out"));

    let json = projection.to_json().render();
    assert!(json.contains("\"direction\": \"output\""), "{json}");
    assert!(json.contains("\"pdo-channels\""));

    let mut switched = configuration.clone();
    switched.devices[0].selected = "commissioning".into();
    let switched = ProfileProjection::from_configuration(&switched).expect("projection");
    assert_eq!(switched.devices[0].channels.len(), 1);
    assert_eq!(switched.devices[0].channels[0].name, "alt_out");
}

#[test]
fn the_observed_document_round_trips() {
    let observed = ObservedConfiguration::parse(&observed_document()).expect("observation");
    assert_eq!(observed.master, 0);
    assert_eq!(observed.devices.len(), 1);
    assert_eq!(observed.device(0).expect("device").serial, Some(123_456));
    assert_eq!(
        ObservedConfiguration::parse(&observed.to_text()).expect("round-trip"),
        observed
    );
    assert_eq!(
        ObservedConfiguration::parse(
            &observed_document().replace("\"alias\": 7", "\"alias\": 7, \"extra\": 1")
        )
        .expect_err("unknown key")
        .code,
        codes::CONFIG_PERSISTENCE
    );
}

#[test]
fn the_comparison_is_match_different_unverified_or_not_applicable() {
    let configuration = configuration();
    let observed = ObservedConfiguration::parse(&observed_document()).expect("observation");
    let diff = compare_configuration(&configuration, &observed);
    assert!(diff.is_match(), "{:?}", diff);
    assert_eq!(diff.devices[0].result, CheckResult::Match);

    let mut changed = observed.clone();
    changed.devices[0].serial = Some(1);
    changed.devices[0].alias = None;
    changed.devices[0]
        .sdo
        .insert((0x6060, 0), SdoValue::Signed(-8));
    let diff = compare_configuration(&configuration, &changed);
    assert!(!diff.is_match());
    let serial = diff.devices[0]
        .checks
        .iter()
        .find(|check| check.field == "serial")
        .expect("serial check");
    assert_eq!(serial.result, CheckResult::Different);
    let alias = diff.devices[0]
        .checks
        .iter()
        .find(|check| check.field == "alias")
        .expect("alias check");
    assert_eq!(alias.result, CheckResult::Unverified);
    let startup = diff.devices[0]
        .checks
        .iter()
        .find(|check| check.field == "startup")
        .expect("startup check");
    assert_eq!(startup.result, CheckResult::Different);

    let mut unverified = observed.clone();
    unverified.devices[0].pdos = None;
    unverified.devices[0].sdo.clear();
    let diff = compare_configuration(&configuration, &unverified);
    assert!(!diff.is_match());
    assert_eq!(
        diff.devices[0]
            .checks
            .iter()
            .find(|check| check.field == "pdo")
            .expect("pdo check")
            .result,
        CheckResult::Unverified
    );
    assert_eq!(
        diff.devices[0]
            .checks
            .iter()
            .find(|check| check.field == "startup")
            .expect("startup check")
            .result,
        CheckResult::Unverified
    );

    let mut extra = observed.clone();
    extra.insert(ObservedDevice::new(5));
    let diff = compare_configuration(&configuration, &extra);
    assert_eq!(diff.extra, vec![5]);
    assert!(!diff.is_match());

    let mut free_run = configuration.clone();
    free_run.devices[0].modes[0].dc = DcChoice::FreeRun;
    let diff = compare_configuration(&free_run, &observed);
    assert_eq!(
        diff.devices[0]
            .checks
            .iter()
            .find(|check| check.field == "dc")
            .expect("dc check")
            .result,
        CheckResult::NotApplicable
    );
}

#[test]
fn capture_appends_observed_values_explicitly() {
    let mut configuration = configuration();
    let observed = ObservedConfiguration::parse(&observed_document()).expect("observation");
    let captured = capture_startup_values(
        &mut configuration,
        &observed,
        &[CaptureSelection {
            position: 0,
            index: 0x6060,
            subindex: 0,
            id: "captured_0_0x6060_0".into(),
        }],
        500,
    )
    .expect("capture");
    assert_eq!(captured, vec![(0, "captured_0_0x6060_0".to_owned())]);
    let device = &configuration.devices[0];
    assert_eq!(device.modes[0].startup.len(), 2);
    let saved = device.modes[0].startup.last().expect("saved");
    assert_eq!(saved.value, SdoValue::Unsigned(8));
    assert_eq!(saved.timeout_ms, 500);
    assert_eq!(device.modes[1].startup.len(), 1);

    assert_eq!(
        capture_startup_values(
            &mut configuration,
            &observed,
            &[CaptureSelection {
                position: 0,
                index: 0x6060,
                subindex: 0,
                id: "captured_0_0x6060_0".into(),
            }],
            500,
        )
        .expect_err("the id is already used")
        .code,
        codes::MODE_INVALID
    );

    assert_eq!(
        capture_startup_values(
            &mut configuration,
            &observed,
            &[CaptureSelection {
                position: 3,
                index: 0x6060,
                subindex: 0,
                id: "captured_3".into(),
            }],
            500,
        )
        .expect_err("unconfigured position")
        .code,
        codes::CONFIG_PERSISTENCE
    );

    assert_eq!(
        capture_startup_values(
            &mut configuration,
            &observed,
            &[CaptureSelection {
                position: 0,
                index: 0x6061,
                subindex: 0,
                id: "captured_missing".into(),
            }],
            500,
        )
        .expect_err("no observed value")
        .code,
        codes::CONFIG_PERSISTENCE
    );
}

#[test]
fn the_projection_json_never_leaks_an_alternate_mode() {
    let configuration = configuration();
    let json = ProfileProjection::from_configuration(&configuration)
        .expect("projection")
        .to_json();
    let rendered = json.render();
    assert!(rendered.contains("\"mode\": \"production\""));
    assert!(!rendered.contains("alt_out"));
    assert!(rendered.contains("\"dc\": null"));
    // The projection is a value tree: the cross-check compares it field by
    // field instead of re-parsing terminal text.
    assert!(matches!(json, Json::Object(_)));
}
