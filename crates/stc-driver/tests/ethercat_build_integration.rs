//! WL-7 phase 6: build-time EtherCAT engineering integration.
//!
//! The tests drive the built binary against a project whose `[io].engineering`
//! document is the authoring source and whose `[io].config` profile is its
//! projection. No EtherCAT hardware, shim or ESI file is involved: the build
//! validates persisted facts only.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn stc() -> &'static str {
    env!("CARGO_BIN_EXE_stc")
}

struct TestDir {
    path: PathBuf,
}

impl TestDir {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("stc-ethercat-build-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create project directory");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn write(&self, relative: &str, contents: &str) {
        let path = self.path.join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create project directory");
        }
        std::fs::write(path, contents).expect("write project file");
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(stc())
            .args(args)
            .current_dir(&self.path)
            .output()
            .expect("run stc")
    }

    fn build(&self) -> Output {
        self.run(&["build", "--emit", "ir,metadata"])
    }

    fn metadata(&self) -> serde_json::Value {
        let text = std::fs::read_to_string(self.path.join("target/stc/debug/app.stc-meta.json"))
            .expect("metadata sidecar");
        serde_json::from_str(&text).expect("metadata JSON")
    }

    /// Projects the engineering document into the machine profile.
    fn project_profile(&self) {
        std::fs::create_dir_all(self.path.join("profiles")).expect("profiles dir");
        let output = self.run(&[
            "ethercat",
            "config",
            "project",
            "--config",
            "ethercat/engineering.json",
            "--out",
            "profiles/machine.toml",
        ]);
        assert!(
            output.status.success(),
            "projection failed:\n{}",
            stderr(&output)
        );
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Writes a project with one EtherCAT device and the given `[io]` settings.
fn project(name: &str, io: &str, profile: Option<&str>) -> TestDir {
    let directory = TestDir::new(name);
    directory.write(
        "stc.toml",
        &format!(
            r#"schema = 1

[package]
name = "app"
version = "0.1.0"
language = "stc-2013-oop-utf8-v1"

[project]
sources = ["src/**/*.st"]

[io]
{io}

[[io.devices]]
name = "io"
kind = "ethercat"

[[io.devices.channels]]
name = "OUT0"
direction = "output"
width = 8

[[io.devices.channels]]
name = "IN0"
direction = "input"
width = 8
"#
        ),
    );
    directory.write(
        "src/main.st",
        "PROGRAM Main\nVAR x : BYTE; END_VAR\n  x := x;\nEND_PROGRAM\n",
    );
    if let Some(profile) = profile {
        directory.write("profiles/machine.toml", profile);
    }
    directory
}

const ENGINEERING: &str = r#"{
  "format": 1,
  "protocol": "stc-ethercat-config/1",
  "master": 0,
  "devices": [
    {
      "name": "io",
      "position": 0,
      "vendor_id": 2008,
      "product_code": 12370,
      "revision": 1114112,
      "serial": null,
      "alias": null,
      "esi": {"source": "esi/diewu_16io.xml", "digest": "synthetic"},
      "mailbox": {"pdo_assign": true, "pdo_config": true},
      "selected": "digital",
      "modes": [
        {
          "name": "digital",
          "description": "Digital IO",
          "provenance": null,
          "pdos": [
            {
              "direction": "rx",
              "index": 5632,
              "sm": 2,
              "fixed": false,
              "mandatory": true,
              "exclude": [],
              "excluded_sm": [],
              "entries": [
                {"index": 28672, "subindex": 1, "bit_len": 8, "declared_in": 5632}
              ]
            },
            {
              "direction": "tx",
              "index": 6656,
              "sm": 3,
              "fixed": true,
              "mandatory": true,
              "exclude": [],
              "excluded_sm": [],
              "entries": [
                {"index": 24576, "subindex": 1, "bit_len": 8, "declared_in": 6656}
              ]
            }
          ],
          "channels": [
            {
              "name": "OUT0",
              "pdo": 5632,
              "entry": {"index": 28672, "subindex": 1},
              "direction": "rx",
              "bit": 0,
              "width": 8
            },
            {
              "name": "IN0",
              "pdo": 6656,
              "entry": {"index": 24576, "subindex": 1},
              "direction": "tx",
              "bit": 0,
              "width": 8
            }
          ],
          "startup": [],
          "dc": {"mode": "free-run"}
        }
      ]
    }
  ]
}
"#;

fn bare_io(name: &str, extra: &str) -> TestDir {
    let dir = project(name, "", None);
    let text = std::fs::read_to_string(dir.path().join("stc.toml")).unwrap();
    dir.write(
        "stc.toml",
        &format!(
            "{}# persistent comment\n{extra}",
            text.split_once("[io]").unwrap().0
        ),
    );
    dir.write("ethercat/engineering.json", ENGINEERING);
    dir.write("src/main.st","VAR_GLOBAL\n  sensor AT %IB0 : BYTE;\n  drive AT %QB0 : BYTE;\nEND_VAR\nPROGRAM Main\n  drive := sensor;\nEND_PROGRAM\n");
    dir
}

#[test]
fn discovered_channels_are_read_only_until_bind_then_compile() {
    let dir = bare_io("discover", "");
    let manifest = dir.path().join("stc.toml");
    let original = std::fs::read(&manifest).unwrap();
    let run = |args: &[&str]| {
        let out = dir.run(args);
        assert!(out.status.success(), "{args:?}: {}", stderr(&out));
        String::from_utf8(out.stdout).unwrap()
    };
    let list = || {
        serde_json::from_str::<serde_json::Value>(&run(&[
            "io",
            "list",
            "--flat",
            "--message-format",
            "json",
        ]))
        .unwrap()
    };
    assert_eq!(list()["counts"]["total"], 2);
    assert_eq!(list()["rows"][0]["declared"], false);
    assert!(run(&["io", "list", "--physical"]).contains("Master 0"));
    run(&["io", "group", "create", "Line/Inputs"]);
    run(&["io", "group", "add", "Line/Inputs", "io.IN*"]);
    assert!(
        !dir.run(&["io", "bind", "io.Unknown", "sensor"])
            .status
            .success()
    );
    assert_eq!(std::fs::read(&manifest).unwrap(), original);
    let profile = dir.path().join("profiles/machine.toml");
    assert!(!profile.exists());
    run(&["io", "bind", "io.IN0", "sensor"]);
    let linked = std::fs::read_to_string(&manifest).unwrap();
    assert!(linked.contains("# persistent comment"));
    assert_eq!(linked.matches("[[io.devices.channels]]").count(), 2);
    assert_eq!(linked.matches("[[io.bindings]]").count(), 1);
    assert_eq!(list()["rows"][0]["declared"], true);
    assert_eq!(list()["rows"][0]["group"], "Line/Inputs");
    let first = std::fs::read(&profile).unwrap();
    let build = dir.build();
    assert!(build.status.success(), "{}", stderr(&build));
    run(&["io", "bind", "io.OUT0", "drive"]);
    assert_eq!(list()["counts"]["bound"], 2);
    assert_eq!(std::fs::read(&profile).unwrap(), first);
    run(&["io", "unbind", "io.OUT0"]);
    assert_eq!(list()["counts"]["bound"], 1);
    assert_eq!(
        std::fs::read_to_string(manifest)
            .unwrap()
            .matches("[[io.devices.channels]]")
            .count(),
        2
    );
}

#[test]
fn explicit_engineering_merges_missing_tables_without_damaging_other_backends() {
    let dir = bare_io(
        "discovery-mixed",
        r#"[io]
engineering="other.json"
config="io/mixed.toml"
[[io.devices]]
name="pump"
kind="modbus-tcp"
channels=[{name="Speed",direction="input",width=16}]
[[io.devices]]
name="io"
kind="ethercat"
channels=[{name="IN0",direction="input",width=8}]
[[io.bindings]]
variable="sensor"
device="io"
channel=0
direction="input"
"#,
    );
    dir.write("other.json", ENGINEERING);
    dir.write("ethercat/engineering.json", "not the selected document");
    let old = "[device.pump]\n# don't lose this\nbind = [\"127.0.0.1:1502\"]\n";
    dir.write("io/mixed.toml", old);
    let list = dir.run(&["io", "list", "--flat"]);
    assert!(list.status.success(), "{}", stderr(&list));
    let printed = String::from_utf8(list.stdout).unwrap();
    for id in ["io.IN0", "io.OUT0", "pump.Speed"] {
        assert_eq!(printed.matches(id).count(), 1)
    }
    let bind = dir.run(&["io", "bind", "io.OUT0", "drive"]);
    assert!(bind.status.success(), "{}", stderr(&bind));
    assert!(
        std::fs::read_to_string(dir.path().join("io/mixed.toml"))
            .unwrap()
            .starts_with(old)
    );
    let result = dir.run(&["io", "bindings"]);
    assert!(
        String::from_utf8(result.stdout)
            .unwrap()
            .lines()
            .any(|s| s.contains("io.IN0") && s.contains("sensor"))
    );
}

#[test]
fn drift_does_not_overwrite_a_profile_or_manifest() {
    let dir = bare_io("discovery-drift", "");
    dir.write("profiles/machine.toml", "[device.io]\nmaster=99\n");
    let before = std::fs::read(dir.path().join("stc.toml")).unwrap();
    let result = dir.run(&["io", "bind", "io.IN0", "sensor"]);
    assert!(!result.status.success());
    assert!(stderr(&result).contains("conflicts"), "{}", stderr(&result));
    assert_eq!(std::fs::read(dir.path().join("stc.toml")).unwrap(), before);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("profiles/machine.toml")).unwrap(),
        "[device.io]\nmaster=99\n"
    );
}

#[test]
fn other_backend_bind_does_not_import_an_ethercat_draft() {
    let dir = bare_io(
        "discovery-mqtt",
        r#"[io]
[[io.devices]]
name="broker"
kind="mqtt"
channels=[{name="Start",direction="input",width=8}]
"#,
    );
    let result = dir.run(&["io", "bind", "broker.Start", "sensor"]);
    assert!(result.status.success(), "{}", stderr(&result));
    let saved = std::fs::read_to_string(dir.path().join("stc.toml")).unwrap();
    assert!(!saved.contains("ethercat"));
    assert!(!dir.path().join("profiles/machine.toml").exists());
    let result = dir.run(&["io", "list", "--backend", "ethercat"]);
    assert!(result.status.success(), "{}", stderr(&result));
    assert!(String::from_utf8(result.stdout).unwrap().contains("io.IN0"));
}

#[test]
fn incompatible_declaration_blocks_import_without_rewriting_the_manifest() {
    let dir = bare_io(
        "discovery-width",
        r#"[io]
[[io.devices]]
name="io"
kind="ethercat"
channels=[{name="IN0",direction="input",width=16}]
"#,
    );
    let manifest = dir.path().join("stc.toml");
    let before = std::fs::read(&manifest).unwrap();
    let result = dir.run(&["io", "bind", "io.OUT0", "drive"]);
    assert!(!result.status.success());
    assert!(stderr(&result).contains("io.IN0"), "{}", stderr(&result));
    assert_eq!(std::fs::read(manifest).unwrap(), before);
    assert!(!dir.path().join("profiles/machine.toml").exists());
}

fn set_master(dir: &TestDir, master: u32) {
    dir.write(
        "ethercat/engineering.json",
        &ENGINEERING.replace("\"master\": 0", &format!("\"master\": {master}")),
    );
}

#[test]
fn refreshed_binding_preserves_other_backends_and_routes() {
    let dir = bare_io(
        "managed-mixed",
        r#"[io]
[[io.devices]]
name="pump"
kind="modbus-tcp"
channels=[{name="Speed",direction="input",width=16}]
[[io.devices]]
name="broker"
kind="mqtt"
channels=[{name="Temp",direction="input",width=32}]
"#,
    );
    let path = dir.path().join("profiles/machine.toml");
    let other = r#"# manual device tables
[device.pump]
bind = ["127.0.0.1:1502"]
[device.broker]
host = "example.local"

[[routes]]
source = { kind = "physical-input", device = "pump", channel = "Speed" }
sinks = [{ kind = "plc-input", variable = "pressure" }]
"#;
    dir.write("profiles/machine.toml", other);
    dir.project_profile();
    let first = std::fs::read_to_string(&path).unwrap();
    assert!(first.starts_with(other) && first.contains("# stc:ethercat:v1"));
    let tail = "\n# independently maintained footer\n";
    dir.write("profiles/machine.toml", &format!("{first}{tail}"));
    set_master(&dir, 1);
    let result = dir.run(&["io", "bind", "sensor", "io.IN0"]);
    assert!(result.status.success(), "{}", stderr(&result));
    let refreshed = std::fs::read_to_string(&path).unwrap();
    assert!(refreshed.starts_with(other) && refreshed.ends_with(tail));
    assert!(refreshed.contains("master = 1"));
    assert_eq!(refreshed.matches("[device.io]").count(), 1);
    let result = dir.run(&["io", "bind", "io.OUT0", "drive"]);
    assert!(result.status.success(), "{}", stderr(&result));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), refreshed);
    set_master(&dir, 2);
    dir.project_profile();
    let last = std::fs::read_to_string(&path).unwrap();
    assert!(last.starts_with(other) && last.ends_with(tail) && last.contains("master = 2"));
}

#[test]
fn edited_generated_table_is_protected_for_both_writers() {
    let dir = bare_io("protected", "");
    dir.project_profile();
    let path = dir.path().join("profiles/machine.toml");
    let original = std::fs::read_to_string(&path).unwrap();
    let manifest = std::fs::read(dir.path().join("stc.toml")).unwrap();
    set_master(&dir, 1);
    for change in [
        original.replace("master = 0", "master = 99"),
        original.replace("master = 0", "# keep this note\nmaster = 0"),
        original.replace("# stc:ethercat:v1", "# untracked"),
    ] {
        dir.write("profiles/machine.toml", &change);
        for args in [
            &["io", "bind", "io.IN0", "sensor"][..],
            &[
                "ethercat",
                "config",
                "project",
                "--config",
                "ethercat/engineering.json",
                "--out",
                "profiles/machine.toml",
            ],
        ] {
            let result = dir.run(args);
            assert!(!result.status.success());
            assert!(stderr(&result).contains("conflicts"), "{}", stderr(&result));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), change);
            assert_eq!(
                std::fs::read(dir.path().join("stc.toml")).unwrap(),
                manifest
            );
        }
    }
}

#[test]
fn legacy_projected_profile_allows_only_additive_channels() {
    let dir = bare_io("legacy-expansion", "");
    let config =
        stc_runtime::ethercat::config::EngineeringConfiguration::parse(ENGINEERING).unwrap();
    let mut projection =
        stc_runtime::ethercat::projection::ProfileProjection::from_configuration(&config).unwrap();
    projection.devices[0].channels.pop();
    let old = projection.to_text();
    dir.write("profiles/machine.toml", &format!("# hand edited\n{old}"));
    assert!(
        !dir.run(&["io", "bind", "sensor", "io.IN0"])
            .status
            .success()
    );
    dir.write("profiles/machine.toml", &old);
    let result = dir.run(&["io", "bind", "sensor", "io.IN0"]);
    assert!(result.status.success(), "{}", stderr(&result));
    let text = std::fs::read_to_string(dir.path().join("profiles/machine.toml")).unwrap();
    assert!(text.contains("# stc:ethercat:v1") && text.contains("IN0") && text.contains("OUT0"));
}

#[test]
fn explicit_legacy_upgrade_tracks_devices_independently() {
    use stc_runtime::ethercat::{config::EngineeringConfiguration, projection::ProfileProjection};
    let dir = bare_io("per-device", "");
    let mut config = EngineeringConfiguration::parse(ENGINEERING).unwrap();
    let mut second = config.devices[0].clone();
    second.name = "second".into();
    second.position = 1;
    config.devices.push(second);
    dir.write("ethercat/engineering.json", &config.to_text());
    let path = dir.path().join("profiles/machine.toml");
    let legacy = ProfileProjection::from_configuration(&config)
        .unwrap()
        .to_text();
    dir.write("profiles/machine.toml", &legacy);
    dir.project_profile();
    let marked = std::fs::read_to_string(&path).unwrap();
    assert_eq!(marked.matches("# stc:ethercat:v1").count(), 2);
    let manual = marked.replace("[device.io]", "[device.io]\n# commissioned by hand");
    let first = manual.split_once("# stc:end-ethercat").unwrap().0;
    dir.write("profiles/machine.toml", &manual);
    config.devices[1].alias = Some(42);
    dir.write("ethercat/engineering.json", &config.to_text());
    dir.project_profile();
    let refreshed = std::fs::read_to_string(&path).unwrap();
    assert!(refreshed.starts_with(first));
    assert!(refreshed.contains("alias = 42"));
    assert_eq!(refreshed.matches("[device.second]").count(), 1);
}

#[test]
fn cli_routes_compile_and_survive_generated_profile_refresh() {
    let dir = bare_io("routes-build", "");
    dir.write(
        "src/main.st",
        "VAR_GLOBAL
 sensor AT %IB0 : BYTE;
 spare AT %IB1 : BYTE;
 feedback AT %IB2 : BYTE;
 drive AT %QB0 : BYTE;
END_VAR
PROGRAM Main
 drive := sensor;
END_PROGRAM",
    );
    let ok = |cmd: &str| {
        let args = cmd.split_whitespace().collect::<Vec<_>>();
        let result = dir.run(&args);
        assert!(result.status.success(), "{cmd}: {}", stderr(&result));
    };
    ok("io bind io.IN0 io.OUT0");
    ok("io bind sensor io.IN0");
    ok("io bind io.IN0 spare");
    ok("io bind drive feedback");
    ok("io validate");
    let out = dir.build();
    assert!(out.status.success(), "{}", stderr(&out));
    let manifest = dir.path().join("stc.toml");
    let profile = dir.path().join("profiles/machine.toml");
    let before = std::fs::read(&manifest).unwrap();
    let raw = std::fs::read_to_string(&profile).unwrap();
    assert_eq!(raw.matches("[[routes]]").count(), 4);
    for cmd in [
        "io bind drive io.OUT0",
        "io bind io.IN0 feedback",
        "io unbind io.IN0",
    ] {
        assert!(
            !dir.run(&cmd.split_whitespace().collect::<Vec<_>>())
                .status
                .success()
        );
        assert_eq!(std::fs::read(&manifest).unwrap(), before);
        assert_eq!(std::fs::read_to_string(&profile).unwrap(), raw);
    }
    ok("io unbind io.OUT0 io.IN0");
    ok("io unbind sensor");
    set_master(&dir, 1);
    ok("io bind drive io.OUT0");
    let after = std::fs::read_to_string(&profile).unwrap();
    assert!(after.contains("master = 1"));
    assert_eq!(after.matches("[[routes]]").count(), 3);
    let out = dir.build();
    assert!(out.status.success(), "{}", stderr(&out));
}

fn canonical_digest(text: &str) -> String {
    let configuration = stc_runtime::ethercat::config::EngineeringConfiguration::parse(text)
        .expect("valid engineering configuration");
    stc_got::Digest32::from_bytes(stc_got::sha256::sha256(configuration.to_text().as_bytes()))
        .to_hex()
}

#[test]
fn saved_startup_survives_projection_and_build() {
    let directory = project(
        "engineering-startup",
        "backend = \"ethercat\"\nconfig = \"profiles/machine.toml\"\n\
         engineering = \"ethercat/engineering.json\"",
        None,
    );
    directory.write("ethercat/engineering.json", &ENGINEERING.replace(r#""digest": "synthetic""#,r#""digest":"synthetic","objects":[{"index":24672,"subindex":0,"type":"USINT","access":"rw"}]"#));
    let saved = directory.run(&[
        "ethercat",
        "sdo",
        "save-startup",
        "0",
        "0x6060",
        "0",
        "8",
        "--config",
        "ethercat/engineering.json",
        "--type",
        "unsigned",
        "--width",
        "8",
    ]);
    assert!(saved.status.success(), "{}", stderr(&saved));
    directory.project_profile();
    let output = directory.build();
    assert!(output.status.success(), "{}", stderr(&output));
    let profile = std::fs::read_to_string(directory.path().join("profiles/machine.toml")).unwrap();
    let draft =
        std::fs::read_to_string(directory.path().join("ethercat/engineering.json")).unwrap();
    for (field, value, reason) in [
        ("state", serde_json::json!("safeop"), "SAFEOP"),
        ("timeout_ms", serde_json::json!(350), "1000 ms"),
        (
            "verify",
            serde_json::json!("required"),
            "required ordered startup read-back",
        ),
    ] {
        let mut changed: serde_json::Value = serde_json::from_str(&draft).unwrap();
        changed["devices"][0]["modes"][0]["startup"][0][field] = value;
        directory.write("ethercat/engineering.json", &changed.to_string());
        directory.project_profile();
        let out = directory.build();
        assert!(
            !out.status.success() && stderr(&out).contains(reason),
            "{}",
            stderr(&out)
        );
    }
    directory.write("ethercat/engineering.json", &draft);
    directory.write(
        "profiles/machine.toml",
        &profile.replace("width = 8\n", "width = 16\n"),
    );
    let drift = directory.build();
    assert!(!drift.status.success(), "startup width drift must fail");
}

#[test]
fn a_valid_engineering_configuration_is_validated_and_embedded() {
    let directory = project(
        "engineering-valid",
        "backend = \"ethercat\"\nconfig = \"profiles/machine.toml\"\n\
         engineering = \"ethercat/engineering.json\"",
        None,
    );
    directory.write("ethercat/engineering.json", ENGINEERING);
    directory.project_profile();

    let output = directory.build();
    assert!(output.status.success(), "stderr:\n{}", stderr(&output));

    let metadata = directory.metadata();
    let engineering = &metadata["io"]["engineering"];
    assert_eq!(engineering["path"], "ethercat/engineering.json");
    assert_eq!(engineering["protocol"], "stc-ethercat-config/1");
    assert_eq!(engineering["digest"], canonical_digest(ENGINEERING));

    let device = &engineering["devices"][0];
    assert_eq!(device["name"], "io");
    assert_eq!(device["position"], 0);
    assert_eq!(device["vendor"], 2008);
    assert_eq!(device["product"], 12370);
    assert_eq!(device["revision"], 1114112);
    assert_eq!(device["serial"], serde_json::Value::Null);
    assert_eq!(device["alias"], serde_json::Value::Null);
    assert_eq!(
        device["esi"],
        serde_json::json!({"source": "esi/diewu_16io.xml", "digest": "synthetic"})
    );
    assert_eq!(device["selected"], "digital");

    // Compilation is a pure function of the persisted inputs.
    let first = std::fs::read(directory.path().join("target/stc/debug/app.stc-meta.json"))
        .expect("metadata");
    let output = directory.build();
    assert!(output.status.success(), "stderr:\n{}", stderr(&output));
    let second = std::fs::read(directory.path().join("target/stc/debug/app.stc-meta.json"))
        .expect("metadata");
    assert_eq!(first, second, "repeated builds are byte-identical");

    // Every persisted input reaches the embedded digest, so editing the mode
    // selection changes the artifact even though the projection is untouched.
    let reselected = ENGINEERING.replace("\"selected\": \"digital\"", "\"selected\": \"other\"");
    directory.write("ethercat/engineering.json", &reselected);
    let output = directory.build();
    assert!(
        !output.status.success(),
        "an unresolvable selection must fail"
    );
    let rescoped = ENGINEERING.replace("\"revision\": 1114112", "\"revision\": 1114113");
    directory.write("ethercat/engineering.json", &rescoped);
    directory.project_profile();
    let output = directory.build();
    assert!(output.status.success(), "stderr:\n{}", stderr(&output));
    let changed = directory.metadata();
    assert_ne!(
        changed["io"]["engineering"]["digest"], metadata["io"]["engineering"]["digest"],
        "an identity change changes the persisted digest"
    );
}

#[test]
fn engineering_requires_a_machine_profile() {
    let directory = project(
        "engineering-without-profile",
        "backend = \"ethercat\"\nengineering = \"ethercat/engineering.json\"",
        None,
    );
    directory.write("ethercat/engineering.json", ENGINEERING);

    let output = directory.build();
    assert_eq!(
        output.status.code(),
        Some(2),
        "stderr:\n{}",
        stderr(&output)
    );
    let message = stderr(&output);
    assert!(message.contains("STC-E-PROJECT-009"), "{message}");
    assert!(message.contains("[io].config"), "{message}");
}

#[test]
fn dense_positions_and_offline_constraint_facts_are_validated() {
    // A position gap is rejected without consulting the ESI or the topology.
    let gap = project(
        "engineering-position-gap",
        "backend = \"ethercat\"\nconfig = \"profiles/machine.toml\"\n\
         engineering = \"ethercat/engineering.json\"",
        None,
    );
    gap.write(
        "ethercat/engineering.json",
        &ENGINEERING.replace("\"position\": 0", "\"position\": 1"),
    );
    gap.project_profile();
    let output = gap.build();
    assert!(!output.status.success(), "a position gap must fail");
    assert!(
        stderr(&output).contains("STC-E-IO-ETH-009"),
        "{}",
        stderr(&output)
    );

    // `declared_in` is a persisted constraint fact: the build rejects an entry
    // with no originating PDO instead of deferring it to runtime.
    let facts = project(
        "engineering-constraint-facts",
        "backend = \"ethercat\"\nconfig = \"profiles/machine.toml\"\n\
         engineering = \"ethercat/engineering.json\"",
        None,
    );
    facts.write(
        "ethercat/engineering.json",
        &ENGINEERING.replace(
            "{\"index\": 24576, \"subindex\": 1, \"bit_len\": 8, \"declared_in\": 6656}",
            "{\"index\": 24576, \"subindex\": 1, \"bit_len\": 8, \"declared_in\": 0}",
        ),
    );
    facts.project_profile();
    let output = facts.build();
    assert!(!output.status.success(), "an undeclared entry must fail");
    assert!(
        stderr(&output).contains("STC-E-IO-ETH-021"),
        "{}",
        stderr(&output)
    );
}

const SPLIT_PROFILE: &str = r#"[device.io]
position = 0
vendor = 2008
product = 12370
revision = "0x110000"

[[device.io.syncs]]
index = 2
direction = "output"
watchdog = "enable"

[[device.io.syncs.pdos]]
index = "0x1600"

[[device.io.syncs.pdos.entries]]
index = "0x7000"
subindex = 1
bits = 8

[[device.io.syncs.pdos.entries]]
index = "0x7001"
subindex = 1
bits = 32

[[device.io.syncs]]
index = 3
direction = "input"
watchdog = "enable"

[[device.io.syncs.pdos]]
index = "0x1a00"

[[device.io.syncs.pdos.entries]]
index = "0x6000"
subindex = 1
bits = 8

[[device.io.pdo-channels]]
name = "OUT0"
entry = { index = "0x7000", subindex = 1 }
bit = 0
width = 8

[[device.io.pdo-channels]]
name = "AUX"
entry = { index = "0x7001", subindex = 1 }
bit = 16
width = 16

[[device.io.pdo-channels]]
name = "IN0"
entry = { index = "0x6000", subindex = 1 }
bit = 0
width = 8
"#;

/// The split project declares a third channel so a 32-bit entry can hold two.
fn split_project(name: &str, profile: &str) -> TestDir {
    let directory = project(
        name,
        "backend = \"ethercat\"\nconfig = \"profiles/machine.toml\"",
        Some(profile),
    );
    let manifest = std::fs::read_to_string(directory.path().join("stc.toml")).expect("manifest")
        + "\n[[io.devices.channels]]\nname = \"AUX\"\ndirection = \"output\"\nwidth = 16\n";
    directory.write("stc.toml", &manifest);
    directory
}

#[test]
fn wide_channels_bind_to_full_plc_words() {
    let profile = SPLIT_PROFILE
        .replace("bits = 8", "bits = 128")
        .replace("width = 8", "width = 64")
        .replace("bit = 0", "bit = 64");
    let dir = split_project("wide-words", &profile);
    let manifest = std::fs::read_to_string(dir.path().join("stc.toml")).unwrap();
    dir.write("stc.toml", &manifest.replace("width = 8", "width = 64"));
    dir.write("src/main.st","VAR_GLOBAL\n sensor AT %IL0 : LWORD;\n drive AT %QL0 : LWORD;\nEND_VAR\nPROGRAM Main\n drive := sensor;\nEND_PROGRAM\n");
    for (channel, variable) in [("io.IN0", "sensor"), ("io.OUT0", "drive")] {
        let output = dir.run(&["io", "bind", channel, variable]);
        assert!(output.status.success(), "{}", stderr(&output));
    }
    let output = dir.build();
    assert!(output.status.success(), "{}", stderr(&output));
}

#[test]
fn igh_descriptor_limit_is_checked_even_for_unexposed_entries() {
    for bits in [255, 256, 512] {
        let profile = SPLIT_PROFILE.replacen(
            "[[device.io.syncs.pdos.entries]]",
            &format!(
                "[[device.io.syncs.pdos.entries]]\nindex = 0\nsubindex = 0\nbits = {bits}\n\n[[device.io.syncs.pdos.entries]]"
            ),
            1,
        );
        let directory = split_project(&format!("pdo-gap-{bits}"), &profile);
        let output = directory.build();
        let message = stderr(&output);
        assert_eq!(output.status.success(), bits == 255, "{message}");
        if bits > 255 {
            assert!(message.contains("STC-E-PROJECT-014"), "{message}");
            assert!(
                message.contains("IgH") && message.contains("255 bits"),
                "{message}"
            );
        }
    }
    for bits in [128, 255] {
        let profile = SPLIT_PROFILE
            .replace("bits = 32", &format!("bits = {bits}"))
            .replace("bit = 16", "bit = 64")
            .replace("width = 16", "width = 64");
        let directory = split_project(&format!("wide-data-{bits}"), &profile);
        let manifest = std::fs::read_to_string(directory.path().join("stc.toml")).unwrap();
        directory.write("stc.toml", &manifest.replace("width = 16", "width = 64"));
        let output = directory.build();
        assert!(output.status.success(), "{}", stderr(&output));
    }
    let profile = SPLIT_PROFILE.replace("bits = 32", "bits = 512");
    let directory = split_project("wide-data", &profile);
    let output = directory.build();
    let message = stderr(&output);
    assert!(message.contains("0x7001:1 is 512 bits"), "{message}");
    assert!(message.contains("IgH"), "{message}");
}

#[test]
fn channel_slice_disagreements_are_stc_e_project_014() {
    // Width: `stc.toml` declares OUT0 as 8 bits, the profile maps it as 4.
    let width = split_project(
        "pdo-width",
        &SPLIT_PROFILE.replace(
            "name = \"OUT0\"\nentry = { index = \"0x7000\", subindex = 1 }\nbit = 0\nwidth = 8",
            "name = \"OUT0\"\nentry = { index = \"0x7000\", subindex = 1 }\nbit = 0\nwidth = 4",
        ),
    );
    let output = width.build();
    assert_eq!(
        output.status.code(),
        Some(2),
        "stderr:\n{}",
        stderr(&output)
    );
    let message = stderr(&output);
    assert!(message.contains("STC-E-PROJECT-014"), "{message}");
    assert!(message.contains("4-bit PDO slice"), "{message}");

    // Alignment: AUX starts at bit 4 of a 32-bit entry, so it is not
    // byte-aligned.
    let alignment = split_project(
        "pdo-alignment",
        &SPLIT_PROFILE.replace("bit = 16\nwidth = 16", "bit = 4\nwidth = 16"),
    );
    let output = alignment.build();
    assert_eq!(
        output.status.code(),
        Some(2),
        "stderr:\n{}",
        stderr(&output)
    );
    let message = stderr(&output);
    assert!(message.contains("STC-E-PROJECT-014"), "{message}");
    assert!(message.contains("not byte-aligned"), "{message}");

    // Overlap: two channels share one 16-bit entry with overlapping spans.
    let overlap_profile = r#"[device.io]
position = 0
vendor = 2008
product = 12370
revision = "0x110000"

[[device.io.syncs]]
index = 2
direction = "output"
watchdog = "enable"

[[device.io.syncs.pdos]]
index = "0x1600"

[[device.io.syncs.pdos.entries]]
index = "0x7000"
subindex = 1
bits = 16

[[device.io.pdo-channels]]
name = "OUT0"
entry = { index = "0x7000", subindex = 1 }
bit = 0
width = 8

[[device.io.pdo-channels]]
name = "AUX"
entry = { index = "0x7000", subindex = 1 }
bit = 4
width = 8
"#;
    let overlap = project(
        "pdo-overlap",
        "backend = \"ethercat\"\nconfig = \"profiles/machine.toml\"",
        Some(overlap_profile),
    );
    overlap.write(
        "stc.toml",
        r#"schema = 1

[package]
name = "app"
version = "0.1.0"
language = "stc-2013-oop-utf8-v1"

[project]
sources = ["src/**/*.st"]

[io]
backend = "ethercat"
config = "profiles/machine.toml"

[[io.devices]]
name = "io"
kind = "ethercat"

[[io.devices.channels]]
name = "OUT0"
direction = "output"
width = 8

[[io.devices.channels]]
name = "AUX"
direction = "output"
width = 8
"#,
    );
    let output = overlap.build();
    assert_eq!(
        output.status.code(),
        Some(2),
        "stderr:\n{}",
        stderr(&output)
    );
    let message = stderr(&output);
    assert!(message.contains("STC-E-PROJECT-014"), "{message}");
    assert!(message.contains("overlap"), "{message}");

    // Missing mapping: a declared channel the selected mode does not expose.
    let missing = split_project(
        "pdo-missing",
        &SPLIT_PROFILE.replace(
            "\n[[device.io.pdo-channels]]\nname = \"IN0\"\nentry = { index = \"0x6000\", subindex = 1 }\nbit = 0\nwidth = 8\n",
            "\n",
        ),
    );
    let output = missing.build();
    assert_eq!(
        output.status.code(),
        Some(2),
        "stderr:\n{}",
        stderr(&output)
    );
    let message = stderr(&output);
    assert!(message.contains("STC-E-PROJECT-014"), "{message}");
    assert!(message.contains("no `pdo-channels` mapping"), "{message}");

    // Passing fixture: same profile, declared widths, byte-aligned and
    // non-overlapping slices.
    let passing = split_project("pdo-passing", SPLIT_PROFILE);
    let output = passing.build();
    assert!(output.status.success(), "stderr:\n{}", stderr(&output));
}

#[test]
fn a_retired_startup_timeout_fails_the_build() {
    let mut profile = String::from("[device.io]\nstartup-timeout = \"5s\"\n");
    profile.push_str(SPLIT_PROFILE.trim_start_matches("[device.io]\n"));
    let directory = split_project("retired-startup-timeout", &profile);

    let output = directory.build();
    assert_eq!(
        output.status.code(),
        Some(2),
        "stderr:\n{}",
        stderr(&output)
    );
    let message = stderr(&output);
    assert!(message.contains("STC-E-PROJECT-009"), "{message}");
    assert!(message.contains("is retired (D-278)"), "{message}");
}
