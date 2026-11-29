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

fn canonical_digest(text: &str) -> String {
    let configuration = stc_runtime::ethercat::config::EngineeringConfiguration::parse(text)
        .expect("valid engineering configuration");
    stc_got::Digest32::from_bytes(stc_got::sha256::sha256(configuration.to_text().as_bytes()))
        .to_hex()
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
