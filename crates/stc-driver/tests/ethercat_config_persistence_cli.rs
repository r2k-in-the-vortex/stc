//! `stc ethercat config save|project|diff|capture`, `config validate --profile`
//! and `sdo save-startup` CLI tests (WL-7 phase 5).
//!
//! The tests drive the built binary with an engineering configuration and a
//! recorded observation; no EtherCAT hardware or shim is needed.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn stc() -> Command {
    Command::new(env!("CARGO_BIN_EXE_stc"))
}

fn workdir(name: &str) -> PathBuf {
    let directory = std::env::temp_dir().join(format!(
        "stc-ethercat-persistence-cli-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).expect("work directory");
    directory
}

const CONFIG: &str = r#"{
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
      "serial": 123456,
      "alias": 7,
      "esi": {"source": "esi/diewu_16io.xml", "digest": "synthetic"},
      "mailbox": {"pdo_assign": true, "pdo_config": true},
      "selected": "outputs-inputs",
      "modes": [
        {
          "name": "outputs-inputs",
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
                {"index": 28672, "subindex": 1, "bit_len": 16, "declared_in": 5632}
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
                {"index": 24576, "subindex": 1, "bit_len": 16, "declared_in": 6656}
              ]
            }
          ],
          "channels": [
            {
              "name": "outputs",
              "pdo": 5632,
              "entry": {"index": 28672, "subindex": 1},
              "direction": "rx",
              "bit": 0,
              "width": 16
            },
            {
              "name": "inputs",
              "pdo": 6656,
              "entry": {"index": 24576, "subindex": 1},
              "direction": "tx",
              "bit": 0,
              "width": 16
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

const OBSERVED: &str = r#"{
  "format": 1,
  "protocol": "stc-ethercat-observed/1",
  "master": 0,
  "devices": [
    {
      "position": 0,
      "vendor_id": 2008,
      "product_code": 12370,
      "revision": 1114112,
      "serial": 123456,
      "alias": 7,
      "pdos": {
        "position": 0,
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
}
"#;

fn write(directory: &Path, name: &str, text: &str) -> PathBuf {
    let path = directory.join(name);
    std::fs::write(&path, text).expect("write fixture");
    path
}

fn run(args: &[&str]) -> Output {
    stc().args(args).output().expect("run stc")
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn path_string(path: &Path) -> &str {
    path.to_str().expect("path")
}

#[test]
fn config_save_is_canonical_and_idempotent() {
    let directory = workdir("save");
    let config = write(&directory, "config.json", CONFIG);
    let output = run(&[
        "ethercat",
        "config",
        "save",
        "--config",
        path_string(&config),
    ]);
    assert!(output.status.success(), "{}", text(&output));
    assert!(text(&output).contains("saved"), "{}", text(&output));
    let first = std::fs::read_to_string(&config).expect("saved text");
    assert!(first.contains("\"serial\": 123456"), "{first}");
    assert!(first.contains("\"alias\": 7"), "{first}");

    let output = run(&[
        "ethercat",
        "config",
        "save",
        "--config",
        path_string(&config),
    ]);
    assert!(output.status.success(), "{}", text(&output));
    assert_eq!(
        std::fs::read_to_string(&config).expect("saved text"),
        first,
        "an unedited configuration saves the same bytes"
    );
}

#[test]
fn config_project_emits_the_compiler_facing_projection() {
    let directory = workdir("project");
    let config = write(&directory, "config.json", CONFIG);
    let output = run(&[
        "ethercat",
        "config",
        "project",
        "--config",
        path_string(&config),
    ]);
    assert!(output.status.success(), "{}", text(&output));
    let printed = text(&output);
    assert!(printed.contains("[device.io]"), "{printed}");
    assert!(printed.contains("mode = \"outputs-inputs\""), "{printed}");
    assert!(printed.contains("serial = 123456"), "{printed}");
    assert!(printed.contains("[[device.io.syncs]]"), "{printed}");
    assert!(printed.contains("watchdog = \"enable\""), "{printed}");
    assert!(!printed.contains("startup-timeout"), "{printed}");

    let projected = directory.join("machine.toml");
    let output = run(&[
        "ethercat",
        "config",
        "project",
        "--config",
        path_string(&config),
        "--out",
        path_string(&projected),
    ]);
    assert!(output.status.success(), "{}", text(&output));
    let written = std::fs::read_to_string(&projected).expect("projection");
    assert_eq!(written, printed, "the file and stdout carry the same text");
}

#[test]
fn config_diff_reports_matches_and_differences() {
    let directory = workdir("diff");
    let config = write(&directory, "config.json", CONFIG);
    let observed = write(&directory, "observed.json", OBSERVED);
    let output = run(&[
        "ethercat",
        "config",
        "diff",
        "--config",
        path_string(&config),
        "--observed-config",
        path_string(&observed),
    ]);
    assert!(output.status.success(), "{}", text(&output));
    assert!(
        text(&output).contains("configuration matches"),
        "{}",
        text(&output)
    );

    let changed = OBSERVED.replace("\"serial\": 123456", "\"serial\": 1");
    write(&directory, "observed.json", &changed);
    let output = run(&[
        "ethercat",
        "config",
        "diff",
        "--config",
        path_string(&config),
        "--observed-config",
        path_string(&observed),
    ]);
    assert!(!output.status.success());
    let printed = text(&output);
    assert!(printed.contains("configuration differs"), "{printed}");
    assert!(printed.contains("different"), "{printed}");
    assert!(printed.contains("serial"), "{printed}");
}

#[test]
fn config_capture_saves_observed_values_to_an_explicit_output() {
    let directory = workdir("capture");
    let config = write(&directory, "config.json", CONFIG);
    let observed = write(&directory, "observed.json", OBSERVED);
    let captured = directory.join("captured.json");
    let output = run(&[
        "ethercat",
        "config",
        "capture",
        path_string(&captured),
        "--config",
        path_string(&config),
        "--observed-config",
        path_string(&observed),
        "--object",
        "0:0x6060:0",
    ]);
    assert!(output.status.success(), "{}", text(&output));
    let printed = text(&output);
    assert!(
        printed.contains("captured_0_0x6060_0"),
        "the capture id names the observed object: {printed}"
    );

    let saved = std::fs::read_to_string(&captured).expect("captured configuration");
    assert!(saved.contains("\"captured_0_0x6060_0\""), "{saved}");
    assert!(saved.contains("\"type\": \"unsigned\""), "{saved}");
    assert_eq!(
        std::fs::read_to_string(&config).expect("original"),
        CONFIG,
        "capture writes the requested output and never edits the source"
    );
}

#[test]
fn config_validate_cross_checks_the_engineering_projection() {
    let directory = workdir("profile");
    let config = write(&directory, "config.json", CONFIG);
    let projected = directory.join("machine.toml");
    let output = run(&[
        "ethercat",
        "config",
        "project",
        "--config",
        path_string(&config),
        "--out",
        path_string(&projected),
    ]);
    assert!(output.status.success(), "{}", text(&output));

    let output = run(&[
        "ethercat",
        "config",
        "validate",
        "--config",
        path_string(&config),
        "--profile",
        path_string(&projected),
    ]);
    assert!(output.status.success(), "{}", text(&output));
    assert!(
        text(&output).contains("projection: matches"),
        "{}",
        text(&output)
    );

    let drifted = std::fs::read_to_string(&projected)
        .expect("projection")
        .replace("serial = 123456", "serial = 654321");
    write(&directory, "drifted.toml", &drifted);
    let output = run(&[
        "ethercat",
        "config",
        "validate",
        "--config",
        path_string(&config),
        "--profile",
        path_string(&directory.join("drifted.toml")),
    ]);
    assert!(!output.status.success());
    let printed = text(&output);
    assert!(printed.contains("projection: differs"), "{printed}");
    assert!(printed.contains("serial"), "{printed}");

    let output = run(&[
        "ethercat",
        "config",
        "validate",
        "--config",
        path_string(&config),
        "--profile",
        path_string(&directory.join("drifted.toml")),
        "--message-format",
        "json",
    ]);
    assert!(!output.status.success());
    let printed = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(printed.contains("\"match\": false"), "{printed}");
    assert!(printed.contains("\"differences\""), "{printed}");
}

#[test]
fn save_startup_appends_to_the_selected_mode_and_rejects_pdo_objects() {
    let directory = workdir("startup");
    let config = write(&directory, "config.json", CONFIG);

    // The startup SDO width is explicit, never inferred (D-274): without
    // `--width` the operation is rejected and the source stays untouched.
    let output = run(&[
        "ethercat",
        "sdo",
        "save-startup",
        "0",
        "0x6060",
        "0",
        "8",
        "--config",
        path_string(&config),
        "--type",
        "unsigned",
    ]);
    assert!(!output.status.success(), "{}", text(&output));
    assert!(
        text(&output).contains("STC-E-IO-ETH-025"),
        "{}",
        text(&output)
    );
    let rejected = std::fs::read_to_string(&config).expect("configuration");
    assert!(
        !rejected.contains("startup_0_0x6060_0"),
        "an operation without an explicit width is never persisted: {rejected}"
    );

    let output = run(&[
        "ethercat",
        "sdo",
        "save-startup",
        "0",
        "0x6060",
        "0",
        "8",
        "--config",
        path_string(&config),
        "--type",
        "unsigned",
        "--width",
        "8",
        "--state",
        "safeop",
        "--verify",
        "required",
        "--timeout-ms",
        "2500",
    ]);
    assert!(output.status.success(), "{}", text(&output));
    let saved = std::fs::read_to_string(&config).expect("saved configuration");
    assert!(
        saved.contains("\"id\": \"startup_0_0x6060_0\""),
        "the operation is persisted: {saved}"
    );
    assert!(saved.contains("\"state\": \"safeop\""), "{saved}");
    assert!(saved.contains("\"verify\": \"required\""), "{saved}");
    assert!(saved.contains("\"timeout_ms\": 2500"), "{saved}");
    assert!(saved.contains("\"width\": 8"), "{saved}");

    let output = run(&[
        "ethercat",
        "sdo",
        "save-startup",
        "0",
        "0x6060",
        "0",
        "9",
        "--config",
        path_string(&config),
        "--type",
        "unsigned",
        "--width",
        "8",
    ]);
    assert!(!output.status.success(), "{}", text(&output));
    assert!(
        text(&output).contains("STC-E-IO-ETH-020"),
        "{}",
        text(&output)
    );

    let output = run(&[
        "ethercat",
        "sdo",
        "save-startup",
        "0",
        "0x1600",
        "0",
        "1",
        "--config",
        path_string(&config),
        "--type",
        "unsigned",
        "--width",
        "8",
    ]);
    assert!(!output.status.success(), "{}", text(&output));
    assert!(
        text(&output).contains("STC-E-IO-ETH-020"),
        "{}",
        text(&output)
    );
    let unchanged = std::fs::read_to_string(&config).expect("saved configuration");
    assert!(
        !unchanged.contains("\"startup_0_0x1600_0\""),
        "a rejected operation is never persisted: {unchanged}"
    );
}
