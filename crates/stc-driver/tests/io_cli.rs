use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

struct Project(PathBuf);
impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn fixture(label: &str, n: usize) -> Project {
    let root = std::env::temp_dir().join(format!("stc-io-{label}-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let mut text = String::from(
        r#"schema=1
[package]
name="example"
version="0.1.0"
language="stc-2013-oop-utf8-v1"
[project]
sources=["src/**/*.st"]
[io]
# keep this comment
[[io.devices]]
name="rack"
kind="ethercat"
config={master=0}
"#,
    );
    for i in 0..n {
        text.push_str(&format!(
            "[[io.devices.channels]]\nname='IN{i}'\ndirection='input'\nwidth=1\n"
        ))
    }
    text.push_str(
        r#"
[[io.devices]]
name="pump"
kind="modbus-tcp"
config={bind=["127.0.0.1:1502"]}
channels=[{name="Speed",direction="output",width=16}]
[[io.devices]]
name="broker"
kind="mqtt"
config={host="localhost",port=1883}
channels=[{name="Temp",direction="input",width=32}]
[[io.bindings]]
variable="Main.Start"
device="rack"
channel=0
direction="input"
"#,
    );
    fs::write(root.join("stc.toml"), text).unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("src/main.st"),
        "PROGRAM Control
VAR
    Start AT %IX0.0 : BOOL;
    Drive AT %QW0 : WORD;
    Air AT %ID4 : REAL;
END_VAR
    Drive := WORD#0;
END_PROGRAM
CONFIGURATION RackConfiguration
RESOURCE Cpu ON Cpu
  TASK MainTask(INTERVAL := T#1ms, PRIORITY := 1);
  PROGRAM Main WITH MainTask : Control;
END_RESOURCE
END_CONFIGURATION",
    )
    .unwrap();
    Project(root)
}
fn call(dir: &Path, args: &str, ok: bool) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_stc"))
        .current_dir(dir)
        .arg("io")
        .args(args.split_whitespace())
        .output()
        .unwrap();
    assert_eq!(
        out.status.success(),
        ok,
        "{args}: {} {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}
fn data(dir: &Path, args: &str) -> Value {
    serde_json::from_str(&call(dir, &format!("{args} --message-format json"), true)).unwrap()
}
#[test]
fn groups_are_recursive_and_independent_of_bindings() {
    let p = fixture("groups", 3);
    let dir = &p.0;
    let manifest = dir.join("stc.toml");
    let original = fs::read(&manifest).unwrap();
    let ok = |s: &str| call(dir, s, true);
    assert_eq!(data(dir, "list")["rows"].as_array().unwrap().len(), 5);
    ok("group create Cell/A/Sensors");
    ok("group add Cell/A/Sensors rack.IN? broker.Temp");
    assert_eq!(data(dir, "list")["rows"][0]["counts"]["total"], 4);
    assert_eq!(
        data(dir, "list Cell --depth 2")["rows"][1]["path"][1],
        "Sensors"
    );
    assert_eq!(
        data(dir, "list Cell/A/Sensors --bound")["rows"][0]["bindings"][0],
        "Main.Start"
    );
    assert_eq!(
        data(dir, "list --ungrouped")["rows"][0]["channel"],
        "pump.Speed"
    );
    assert!(ok("list --tree").contains("broker.Temp"));
    ok("group create Other");
    ok("group add Other rack.IN1");
    assert_eq!(data(dir, "list Cell --flat")["counts"]["total"], 3);
    let file = dir.join("io-groups.json");
    let before = fs::read(&file).unwrap();
    for bad in [
        "group move Cell Cell/A/new",
        "group move Cell Other",
        "group create Bad//Name",
        "group add Other rack.IN0 missing",
        "group remove Other rack.IN2",
        "list --flat --tree",
        "list --bound --unbound",
        "list --depth 0",
        "list missing",
    ] {
        call(dir, bad, false);
        assert_eq!(fs::read(&file).unwrap(), before);
    }
    ok("group move Cell/A Line/B");
    assert_eq!(
        data(dir, "list Line/B --flat --device rack --unbound")["rows"][0]["group"],
        "Line/B/Sensors"
    );
    ok("group remove Other rack.IN1");
    ok("group delete Line");
    assert_eq!(data(dir, "list --ungrouped")["counts"]["total"], 5);
    assert_eq!(fs::read(manifest).unwrap(), original);
    ok("validate");
}
#[test]
fn physical_and_binding_commands_span_device_kinds() {
    let p = fixture("bind", 2);
    let dir = &p.0;
    let physical = call(dir, "list --physical", true);
    for label in [
        "Master 0",
        "localhost:1883",
        "127.0.0.1:1502",
        "rack/",
        "pump/",
        "broker/",
    ] {
        assert!(physical.contains(label), "{physical}")
    }
    assert_eq!(
        data(dir, "list --physical --tree --backend mqtt")["rows"][3]["channel"],
        "broker.Temp"
    );
    call(dir, "bind pump.Speed Main.Drive", true);
    call(dir, "bind broker.Temp Main.Air", true);
    assert_eq!(data(dir, "bindings").as_array().unwrap().len(), 3);
    assert_eq!(
        data(dir, "list --direction output --search drive --bound")["counts"]["total"],
        1
    );
    let before = fs::read(dir.join("stc.toml")).unwrap();
    for bad in [
        "bind rack.IN0 Other",
        "bind rack.IN1 Main.Air",
        "unbind rack.IN1",
        "bind unknown X",
    ] {
        call(dir, bad, false);
    }
    assert_eq!(fs::read(dir.join("stc.toml")).unwrap(), before);
    for id in ["rack.IN0", "broker.Temp", "pump.Speed"] {
        call(dir, &format!("unbind {id}"), true);
    }
    assert!(
        fs::read_to_string(dir.join("stc.toml"))
            .unwrap()
            .contains("# keep this comment")
    );
    assert_eq!(data(dir, "list --bound")["counts"]["total"], 0);
}
#[test]
fn collapsed_inventory_scales() {
    let p = fixture("large", 2048);
    let dir = &p.0;
    call(dir, "group create Cell/Sensors", true);
    call(dir, "group add Cell/Sensors rack.*", true);
    let view = data(dir, "list");
    assert_eq!(view["counts"]["total"], 2050);
    assert_eq!(view["rows"].as_array().unwrap().len(), 3);
    assert_eq!(
        data(dir, "list --backend ethercat --unbound --flat")["counts"]["total"],
        2047
    );
}
#[test]
fn repair_stale_group_member_without_losing_others() {
    let p = fixture("repair", 2);
    fs::write(
        p.0.join("io-groups.json"),
        r#"{"Cell":["rack.IN0","rack.removed"]}"#,
    )
    .unwrap();
    call(&p.0, "validate", false);
    call(&p.0, "group remove Cell rack.removed", true);
    assert_eq!(data(&p.0, "list Cell")["counts"]["total"], 1);
}

#[test]
fn variable_views_use_current_sources_and_channel_membership() {
    let p = fixture("variables", 2);
    let dir = &p.0;
    let manifest = dir.join("stc.toml");
    fs::write(
        &manifest,
        fs::read_to_string(&manifest)
            .unwrap()
            .replace("Main.Start", "Start"),
    )
    .unwrap();
    fs::create_dir_all(dir.join("src")).unwrap();
    let source = dir.join("src/main.st");
    let program = "VAR_GLOBAL
 Start AT %IX0.0 : BOOL;
 Drive AT %QW0 : WORD;
 Temp AT %ID4 : REAL;
 Spare AT %IX1.0 : BOOL;
 Marker AT %MX0.0 : BOOL;
END_VAR
PROGRAM Main
VAR
   local AT %QX4.0 : BOOL;
   plain : BOOL;
END_VAR
  plain := Start;
END_PROGRAM
";
    fs::write(&source, program).unwrap();
    let first = data(dir, "variables");
    assert_eq!(first["counts"]["total"], 5);
    assert_eq!(first["counts"]["bound"], 1);
    assert!(!dir.join("stc.lock").exists());
    assert!(!dir.join("target").exists());
    let out = call(dir, "variables", true);
    for label in [
        "VARIABLE",
        "ADDRESS",
        "TYPE",
        "DIR",
        "BINDING",
        "_default.local",
        "%QX4.0",
        "%IX0.0",
        "rack.IN0",
    ] {
        assert!(out.contains(label), "{out}")
    }
    assert!(!out.contains("Marker") && !out.contains("plain"));
    for cmd in [
        "bind pump.Speed Drive",
        "bind broker.Temp Temp",
        "group create Line/Sensors",
        "group add Line/Sensors rack.IN0 broker.Temp",
    ] {
        call(dir, cmd, true);
    }
    let view = data(dir, "variables Line --tree --backend mqtt --bound");
    assert_eq!(view["rows"][1]["variable"], "Temp");
    assert_eq!(view["rows"][1]["type"], "REAL");
    assert_eq!(view["rows"][1]["group"], "Line/Sensors");
    assert_eq!(
        data(dir, "variables --device rack --flat --direction input")["rows"][0]["channel"],
        "rack.IN0"
    );
    assert_eq!(
        data(dir, "variables --direction output --bound --search speed")["rows"][0]["variable"],
        "Drive"
    );
    assert_eq!(
        data(dir, "variables --physical --tree --backend modbus-tcp")["rows"][3]["channel"],
        "pump.Speed"
    );
    assert_eq!(
        data(dir, "variables --depth 2 --bound")["counts"]["total"],
        3
    );
    assert_eq!(
        data(dir, "variables --ungrouped --unbound")["counts"]["total"],
        2
    );
    assert_eq!(
        data(dir, "variables --search %ix1")["rows"][0]["address"],
        "%IX1.0"
    );
    assert_eq!(
        data(dir, "variables --flat --search bool")["counts"]["total"],
        3
    );
    assert_eq!(
        data(dir, "variables --physical --unbound")["rows"][0]["path"][0],
        "Unbound"
    );
    fs::write(&source, program.replace("Spare", "NewSignal")).unwrap();
    assert_eq!(
        data(dir, "variables --unbound --search newsig")["rows"][0]["variable"],
        "NewSignal"
    );
    for invalid in [
        "variables --bound --unbound",
        "variables --flat --tree",
        "variables Line --physical",
        "variables --depth 0",
        "variables --direction bad",
        "variables Missing",
    ] {
        call(dir, invalid, false);
    }
    fs::write(&source, "PROGRAM").unwrap();
    call(dir, "variables", false);
}

#[test]
fn empty_binding_guidance_is_human_only() {
    let p = fixture("empty-bindings", 1);
    call(&p.0, "unbind rack.IN0", true);
    let text = call(&p.0, "bindings", true);
    for hint in [
        "No project I/O bindings",
        "stc io variables",
        "stc io list",
        "stc io bind <device.channel> <variable>",
    ] {
        assert!(text.contains(hint), "{text}")
    }
    assert_eq!(data(&p.0, "bindings"), serde_json::json!([]));
}

#[test]
fn binding_order_requires_one_known_channel() {
    let p = fixture("order", 2);
    let manifest = p.0.join("stc.toml");
    let before = fs::read(&manifest).unwrap();
    for args in ["bind rack.IN1 broker.Temp", "bind Missing Main.Temp"] {
        call(&p.0, args, false);
        assert_eq!(fs::read(&manifest).unwrap(), before);
    }
    call(&p.0, "bind Main.Air broker.Temp", true);
    call(&p.0, "bind Main.Drive pump.Speed", true);
    assert_eq!(
        data(&p.0, "list --device broker")["rows"][0]["bindings"][0],
        "Main.Air"
    );
    assert_eq!(
        data(&p.0, "list --device pump")["rows"][0]["bindings"][0],
        "Main.Drive"
    );
}

#[test]
fn natural_order_is_shared_by_human_and_json_views() {
    let p = fixture("natural", 13);
    let dir = &p.0;
    let file = dir.join("stc.toml");
    let manifest = fs::read_to_string(&file)
        .unwrap()
        .replace("Main.Start", "In0");
    fs::write(&file, manifest).unwrap();
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("src/main.st"),
        "VAR_GLOBAL
 In10 AT %IX1.2 : BOOL;
 In2 AT %IX0.2 : BOOL;
 In0 AT %IX0.0 : BOOL;
END_VAR
PROGRAM Main
VAR temp : BOOL; END_VAR
 temp := In2;
END_PROGRAM",
    )
    .unwrap();
    for cmd in ["bind rack.IN10 In10", "bind rack.IN2 In2"] {
        call(dir, cmd, true);
    }
    let original = fs::read(&file).unwrap();
    for (cmd, column, expected) in [
        (
            "list --device rack --bound",
            "channel",
            vec!["rack.IN0", "rack.IN2", "rack.IN10"],
        ),
        (
            "bindings",
            "channel",
            vec!["rack.IN0", "rack.IN2", "rack.IN10"],
        ),
        ("variables --flat", "variable", vec!["In0", "In2", "In10"]),
    ] {
        let json = data(dir, cmd);
        let rows = json.as_array().or_else(|| json["rows"].as_array()).unwrap();
        assert_eq!(
            rows.iter()
                .map(|r| r[column].as_str().unwrap())
                .collect::<Vec<_>>(),
            expected
        );
        let text = call(dir, cmd, true);
        assert!(
            text.find(expected[1]).unwrap() < text.find(expected[2]).unwrap(),
            "{text}"
        );
    }
    for cmd in [
        "group create Rack10/Slot2",
        "group create Rack2/Slot10",
        "group create Rack2/Slot2",
        "group add Rack2/Slot10 rack.IN10",
        "group add Rack2/Slot2 rack.IN2",
        "group add Rack10/Slot2 rack.IN0",
    ] {
        call(dir, cmd, true);
    }
    for cmd in ["list --tree --bound", "variables --tree --bound"] {
        let view = data(dir, cmd);
        assert_eq!(view["rows"][0]["path"][0], "Rack2");
        assert_eq!(view["rows"][1]["path"][1], "Slot2");
        assert_eq!(view["rows"][3]["path"][1], "Slot10");
        assert_eq!(view["rows"][5]["path"][0], "Rack10");
    }
    assert_eq!(fs::read(file).unwrap(), original);
}

#[test]
fn natural_order_handles_padding_and_long_digit_runs() {
    let p = fixture("natural-padding", 1);
    for group in [
        "A02",
        "A10",
        "A2",
        "A100000000000000000000000000000",
        "A99999999999999999999999999999",
    ] {
        call(&p.0, &format!("group create {group}"), true);
    }
    let view = data(&p.0, "list");
    let names = view["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["path"][0].as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        names,
        [
            "A2",
            "A02",
            "A10",
            "A99999999999999999999999999999",
            "A100000000000000000000000000000"
        ]
    );
}

#[test]
fn all_routes_fan_out_and_unbind_by_pair() {
    let p = fixture("graph", 3);
    let dir = &p.0;
    fs::write(
        dir.join("src/main.st"),
        r#"VAR_GLOBAL
 Start AT %IX0.0 : BOOL;
 Other AT %IX0.1 : BOOL;
 Feedback AT %IX0.2 : BOOL;
 Drive AT %QX0.0 : BOOL;
 Extra AT %QX0.1 : BOOL;
END_VAR
PROGRAM Main
 Drive := Start;
END_PROGRAM"#,
    )
    .unwrap();
    let manifest = dir.join("stc.toml");
    let mut text = fs::read_to_string(&manifest)
        .unwrap()
        .replace("Main.Start", "Start");
    for (name, kind) in [
        ("valve", "modbus-tcp"),
        ("bus", "mqtt"),
        ("line", "ethercat"),
    ] {
        text.push_str(&format!("\n[[io.devices]]\nname='{name}'\nkind='{kind}'\nchannels=[{{name='Run',direction='output',width=1}}]\n"));
    }
    fs::write(&manifest, text).unwrap();
    let ok = |s: &str| call(dir, s, true);
    for cmd in [
        "bind Other rack.IN0",
        "bind Drive valve.Run",
        "bind bus.Run Drive",
        "bind Drive Feedback",
        "bind rack.IN1 line.Run",
        "group create Zone2",
        "group create Zone1",
        "group add Zone1 bus.Run",
        "group add Zone2 valve.Run",
        "validate",
    ] {
        ok(cmd);
    }
    let profile = dir.join("profiles/machine.toml");
    let original = fs::read(&manifest).unwrap();
    let routes = fs::read(&profile).unwrap();
    for bad in [
        "bind rack.IN2 Other",
        "bind Extra bus.Run",
        "bind rack.IN0 line.Run",
        "bind Drive Feedback",
        "bind Drive pump.Speed",
        "bind rack.IN1 rack.IN2",
        "bind Start Feedback",
        "bind Drive Extra",
        "bind Missing Drive",
        "unbind Drive",
        "unbind rack.IN0",
        "unbind Drive line.Run",
    ] {
        call(dir, bad, false);
        assert_eq!(fs::read(&manifest).unwrap(), original);
        assert_eq!(fs::read(&profile).unwrap(), routes);
    }
    assert_eq!(
        data(dir, "bindings Zone1 --backend mqtt --search Drive")[0]["sink"],
        "bus.Run"
    );
    assert_eq!(
        data(dir, "bindings --direction output --device line")[0]["source"],
        "rack.IN1"
    );
    assert_eq!(
        data(dir, "bindings --search Feedback")[0]["source_kind"],
        "plc-output"
    );
    assert_eq!(
        data(dir, "bindings --ungrouped").as_array().unwrap().len(),
        4
    );
    let connections = data(dir, "bindings");
    assert_eq!(connections.as_array().unwrap().len(), 6);
    assert!(
        connections
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["source"] == "Drive" && e["sink"] == "Feedback" && e["origin"] == "route")
    );
    assert_eq!(data(dir, "list --flat --bound")["counts"]["total"], 5);
    assert_eq!(
        data(dir, "list --search Other")["rows"][0]["bindings"],
        serde_json::json!(["Other", "Start"])
    );
    assert_eq!(
        data(dir, "list --bound --search line.Run --direction input")["rows"][0]["channel"],
        "rack.IN1"
    );
    assert_eq!(data(dir, "variables --flat --bound")["counts"]["total"], 4);
    assert_eq!(data(dir, "variables --tree --bound")["counts"]["total"], 4);
    assert_eq!(
        data(dir, "variables Zone1 --bound")["rows"][0]["variable"],
        "Drive"
    );
    assert_eq!(
        data(dir, "variables Zone2 --bound")["rows"][0]["variable"],
        "Drive"
    );
    assert_eq!(
        data(dir, "variables --backend mqtt --flat")["rows"][0]["bindings"],
        serde_json::json!(["Feedback", "bus.Run", "valve.Run"])
    );
    assert_eq!(
        data(
            dir,
            "variables --physical --bound --direction input --search Feedback"
        )["rows"][0]["path"][0],
        "PLC"
    );
    assert_eq!(
        data(dir, "variables --unbound")["rows"][0]["variable"],
        "Extra"
    );
    for cmd in [
        "unbind valve.Run Drive",
        "unbind rack.IN0 Other",
        "unbind line.Run",
        "unbind Feedback Drive",
        "unbind Drive",
        "unbind Start",
    ] {
        ok(cmd);
    }
    assert_eq!(data(dir, "bindings"), serde_json::json!([]));
    assert_eq!(data(dir, "variables --bound")["counts"]["total"], 0);
    assert_eq!(data(dir, "list --bound")["counts"]["total"], 0);
}

#[test]
fn selective_unbind_preserves_hand_authored_siblings_and_comments() {
    let p = fixture("hand-route", 2);
    let dir = &p.0;
    let file = dir.join("stc.toml");
    let text = fs::read_to_string(&file)
        .unwrap()
        .replace("[io]", "[io]\nconfig='machine.toml'")
        .replace("Main.Start", "Start");
    fs::write(file, text).unwrap();
    fs::write(dir.join("src/main.st"),"VAR_GLOBAL\n Start AT %IX0.0 : BOOL;\n Foo AT %IX0.1 : BOOL;\n Bar AT %IX0.2 : BOOL;\nEND_VAR\nPROGRAM Main\nVAR x:BOOL; END_VAR\nx:=Foo;\nEND_PROGRAM").unwrap();
    let profile = dir.join("machine.toml");
    fs::write(
        &profile,
        r#"# manual header
[[routes]]
source = { kind = "physical-input", device = "rack", channel = "IN1" }
sinks = [
  { kind = "plc-input", variable = "Foo" },
  { kind = "plc-input", variable = "Bar" },
]
# preserve footer
"#,
    )
    .unwrap();
    call(dir, "unbind Foo rack.IN1", true);
    assert_eq!(
        data(dir, "list --search Bar")["rows"][0]["bindings"],
        serde_json::json!(["Bar"])
    );
    call(dir, "unbind rack.IN1", true);
    let saved = fs::read_to_string(profile).unwrap();
    assert!(
        saved.contains("# manual header") && saved.contains("# preserve footer"),
        "{saved}"
    );
    assert_eq!(data(dir, "bindings").as_array().unwrap().len(), 1);
}

#[test]
fn source_hints_are_effective_but_not_silently_removed() {
    let p = fixture("hint", 3);
    let dir = &p.0;
    let file = dir.join("stc.toml");
    fs::write(
        &file,
        fs::read_to_string(&file)
            .unwrap()
            .replace("Main.Start", "Start"),
    )
    .unwrap();
    fs::write(
        dir.join("src/main.st"),
        r#"VAR_GLOBAL
 Start AT %IX0.0 : BOOL {stc:io {"device":"rack","channel":2,"direction":"input"}};
 Foo AT %IX0.1 : BOOL {stc:io {"device":"rack","channel":1,"direction":"input"}};
END_VAR
PROGRAM Main
VAR x:BOOL; END_VAR
 x := Foo;
END_PROGRAM"#,
    )
    .unwrap();
    let view = data(dir, "list --bound");
    assert_eq!(view["counts"]["total"], 2);
    assert_eq!(view["rows"][1]["bindings"], serde_json::json!(["Foo"]));
    call(dir, "unbind Foo", false);
    call(dir, "unbind Start", true);
    assert_eq!(
        data(dir, "variables --search Start")["rows"][0]["channel"],
        "rack.IN2"
    );
}

#[test]
fn real_profiles() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for (manifest, kind) in [
        ("examples/mqtt", "mqtt"),
        ("tests/modbus/mixed", "modbus-tcp"),
        ("tests/modbus/mixed", "ethercat"),
    ] {
        let result = data(
            &workspace,
            &format!("list --physical --tree --manifest-path {manifest}/stc.toml --backend {kind}"),
        );
        assert!(result["counts"]["total"].as_u64().unwrap() > 0);
    }
}
