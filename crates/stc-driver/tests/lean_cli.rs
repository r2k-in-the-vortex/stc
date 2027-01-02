//! The Lean backend is optional. These black-box tests require no installed Lean.
use serde_json::Value;
use std::{fs, path::PathBuf, process::Command};

const SCALE: &str = include_str!("../../../examples/verification/scaling/main.st");
const DRIVER: &str = include_str!("../../../examples/verification/scaling/driver.st");

struct Project(PathBuf);

impl Project {
    fn new(label: &str, source: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("stc-lean-{}-{label}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("main.st"), source).unwrap();
        Self(dir)
    }

    fn invoke(&self, args: &[&str], success: bool) -> String {
        let result = Command::new(env!("CARGO_BIN_EXE_stc"))
            .args(args)
            .current_dir(&self.0)
            .output()
            .unwrap();
        let output = format!(
            "{}{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(result.status.success(), success, "{args:?}: {output}");
        output
    }

    fn manifest(&self) -> Value {
        let bytes = fs::read(self.0.join("target/stc/lean/manifest.json")).unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn mixed_input_is_selective_and_coverage_is_read_only() {
    let p = Project::new("mixed", &format!("{SCALE}\n{DRIVER}"));
    let report = p.invoke(&["verify", "--coverage", "main.st"], true);
    assert!(report.contains("SCALE eligible"), "{report}");
    assert!(
        report.contains("MONITOR -> READDRIVER: nonlocal"),
        "{report}"
    );
    assert!(report.contains("MAIN excluded"), "{report}");
    assert!(report.contains("or an ordinary function block"), "{report}");
    assert!(!report.contains("CTU excluded"));
    assert!(!p.0.join("target/stc/lean").exists());
    p.invoke(&["emit-lean", "main.st"], true);
    let manifest = p.manifest();
    assert_eq!(manifest["functions"].as_array().unwrap().len(), 1);
    assert_eq!(manifest["functions"][0]["module"], "Generated.P_SCALE");
    assert_eq!(manifest["functions"][0]["span"]["file"], "main.st");
    assert_eq!(manifest["formatVersion"], 1);
    let scale = p.0.join("target/stc/lean/Generated/P_SCALE.lean");
    let source = fs::read_to_string(&scale).unwrap();
    assert!(source.contains("Stc.Application.mul"));
    assert!(source.contains("def run («raw» : Int)"));
    assert!(source.contains("let mut «bounded»"));
    assert!(source.contains("return «Scale»"));
    assert!(!source.contains("def hir"));
    assert!(!source.contains("def core"));
    assert_eq!(manifest["withHir"], false);
    p.invoke(&["emit-lean", "--with-hir", "main.st"], true);
    let reference = fs::read_to_string(&scale).unwrap();
    assert!(reference.contains("def hir"));
    assert!(reference.contains("def core"));
    assert_eq!(p.manifest()["withHir"], true);
    p.invoke(&["verify", "--coverage", "--with-hir", "main.st"], false);
    p.invoke(&["emit-lean", "--pou=scale", "main.st"], true);
    assert_eq!(p.manifest(), manifest);
    assert_eq!(fs::read_to_string(scale).unwrap(), source);
    for name in ["Monitor", "Missing", "Main"] {
        p.invoke(
            &["emit-lean", "main.st", "--pou", "Scale", "--pou", name],
            false,
        );
        assert_eq!(p.manifest(), manifest);
    }
    p.invoke(&["verify", "main.st"], false);
    p.invoke(&["check", "main.st", "--pou", "Scale"], false);
}

#[test]
fn regeneration_tracks_dependencies_and_removes_stale_modules() {
    let p = Project::new("regen", SCALE);
    let flag =
        "FUNCTION Flag : BOOL VAR_INPUT a, b : BOOL; END_VAR Flag := (NOT a) XOR b; END_FUNCTION";
    fs::write(p.0.join("flag.st"), flag).unwrap();
    let args = [
        "emit-lean",
        "main.st",
        "flag.st",
        "--pou",
        "flag",
        "--pou=scale",
    ];
    p.invoke(&args, true);
    let before = p.manifest();
    let path = p.0.join("target/stc/lean/Generated/P_FLAG.lean");
    assert!(path.exists());
    fs::write(p.0.join("flag.st"), flag.replace("XOR", "OR")).unwrap();
    p.invoke(&args, true);
    assert_ne!(p.manifest()["inputs"], before["inputs"]);
    assert_ne!(p.manifest()["hirSha256"], before["hirSha256"]);
    assert_ne!(p.manifest()["functions"], before["functions"]);
    p.invoke(&["emit-lean", "main.st", "flag.st", "--pou", "Scale"], true);
    assert!(!path.exists());
    assert_eq!(p.manifest()["functions"].as_array().unwrap().len(), 1);
}

#[test]
fn switching_to_agreement_keeps_the_open_generated_directory() {
    let p = Project::new("open-directory", SCALE);
    let dir = p.0.join("target/stc/lean/Generated");
    // An interrupted older emission can leave an empty directory without a manifest.
    fs::create_dir_all(&dir).unwrap();
    p.invoke(&["emit-lean", "main.st"], true);
    #[cfg(windows)]
    let _handle = {
        use std::os::windows::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .read(true)
            .share_mode(3) // FILE_SHARE_READ | FILE_SHARE_WRITE, no FILE_SHARE_DELETE
            .custom_flags(0x02000000) // FILE_FLAG_BACKUP_SEMANTICS for a directory
            .open(&dir)
            .unwrap()
    };
    p.invoke(&["emit-lean", "--with-hir", "main.st"], true);
    assert_eq!(p.manifest()["withHir"], true);
    assert!(
        fs::read_to_string(dir.join("P_SCALE.lean"))
            .unwrap()
            .contains("def core")
    );
}

#[test]
fn invalid_empty_and_unmanaged_outputs_fail_closed() {
    let p = Project::new("invalid", DRIVER);
    p.invoke(&["verify", "--coverage", "main.st"], false);
    fs::write(
        p.0.join("main.st"),
        "FUNCTION F : REAL F := 5.0; END_FUNCTION",
    )
    .unwrap();
    p.invoke(&["verify", "--coverage", "main.st"], true);
    let error = p.invoke(&["emit-lean", "main.st"], false);
    assert!(error.contains("no eligible functions"), "{error}");
    let dir = p.0.join("target/stc/lean/Generated");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("Proof.lean"), "preserve").unwrap();
    fs::write(p.0.join("main.st"), SCALE).unwrap();
    assert!(
        p.invoke(&["emit-lean", "main.st"], false)
            .contains("unmanaged")
    );
    assert_eq!(
        fs::read_to_string(dir.join("Proof.lean")).unwrap(),
        "preserve"
    );
}

#[test]
fn qualified_selection_disambiguates_and_escapes_module_names() {
    let p = Project::new(
        "qualified",
        "NAMESPACE LeftSide
           FUNCTION Is_On : BOOL Is_On := TRUE; END_FUNCTION
         END_NAMESPACE
         NAMESPACE RightSide
           FUNCTION Is_On : BOOL Is_On := FALSE; END_FUNCTION
         END_NAMESPACE",
    );
    let error = p.invoke(&["emit-lean", "--pou", "is_on", "main.st"], false);
    assert!(error.contains("ambiguous POU"), "{error}");
    p.invoke(&["emit-lean", "--pou", "LeftSide.Is_On", "main.st"], true);
    let manifest = p.manifest();
    assert_eq!(manifest["functions"][0]["name"], "LEFTSIDE.IS_ON");
    assert_eq!(
        manifest["functions"][0]["module"],
        "Generated.P_LEFTSIDE.P_IS_5FON"
    );
}

#[test]
fn project_mode_uses_the_same_selection() {
    let p = Project::new("project", &format!("{SCALE}\n{DRIVER}"));
    fs::write(
        p.0.join("stc.toml"),
        r#"schema = 1
[package]
name = "sensor"
version = "0.1.0"
language = "stc-2013-oop-utf8-v1"
[project]
sources = ["main.st"]
"#,
    )
    .unwrap();
    assert!(
        p.invoke(&["verify", "--coverage"], true)
            .contains("SCALE eligible")
    );
    p.invoke(
        &["emit-lean", "--manifest-path", "stc.toml", "--pou", "Scale"],
        true,
    );
    assert_eq!(p.manifest()["functions"][0]["name"], "SCALE");
    p.invoke(&["emit-lean", "--with-hir"], true);
    assert_eq!(p.manifest()["withHir"], true);
}

#[test]
fn supported_operators_and_out_of_scope_constructs_are_distinguished() {
    let probes = include_str!("../../../examples/verification/scaling/probes.st");
    let p = Project::new(
        "operators",
        &format!(
            "{probes}\n
        FUNCTION Wide : LINT Wide := LINT#7; END_FUNCTION
        FUNCTION Outer : LINT Outer := Wide(); END_FUNCTION
        FUNCTION Looping : DINT
          WHILE FALSE DO Looping := 1; END_WHILE;
        END_FUNCTION
        FUNCTION WithCall : DINT WithCall := Adjust(1); END_FUNCTION
        FUNCTION WithMod : DINT
          VAR_INPUT x : DINT; END_VAR
          WithMod := x MOD 2;
        END_FUNCTION"
        ),
    );
    let report = p.invoke(&["verify", "--coverage", "main.st"], true);
    for name in ["WIDE", "OUTER", "WITHCALL", "WITHMOD"] {
        assert!(report.contains(&format!("{name} eligible")), "{report}");
    }
    assert!(report.contains("LOOPING excluded"), "{report}");
    p.invoke(&["emit-lean", "main.st"], true);
    let manifest = p.manifest();
    let entries = manifest["functions"].as_array().unwrap();
    assert_eq!(entries.len(), 8);
    for entry in entries {
        assert!(
            p.0.join("target/stc/lean")
                .join(entry["path"].as_str().unwrap())
                .exists()
        );
    }
}

#[test]
fn composed_selection_tracks_reachable_helpers_and_transitive_exclusions() {
    let p = Project::new(
        "graph",
        "
        VAR_GLOBAL sensorInput : DINT; END_VAR
        FUNCTION Unrelated : BOOL Unrelated := TRUE; END_FUNCTION
        FUNCTION FilterA : DINT VAR_INPUT raw : DINT; END_VAR
            FilterA := Normalize(raw);
        END_FUNCTION
        FUNCTION FilterB : DINT VAR_INPUT raw : DINT; END_VAR
            FilterB := Normalize(raw);
        END_FUNCTION
        FUNCTION Sample : DINT VAR_INPUT raw : DINT; END_VAR
            Sample := FilterA(raw) + FilterB(raw);
        END_FUNCTION",
    );
    let helper = "FUNCTION Normalize : DINT VAR_INPUT raw : DINT; END_VAR
                  Normalize := raw + 1; END_FUNCTION";
    let file = p.0.join("normalize.st");
    fs::write(&file, helper).unwrap();
    let args = ["emit-lean", "main.st", "normalize.st", "--pou", "Sample"];
    p.invoke(&args, true);
    let before = p.manifest();
    let names: std::collections::BTreeSet<_> = before["functions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["FILTERA", "FILTERB", "NORMALIZE", "SAMPLE"].into());
    assert_eq!(before["functions"].as_array().unwrap().len(), 4);
    fs::write(&file, helper.replace("+ 1", "+ 2")).unwrap();
    p.invoke(&args, true);
    let after = p.manifest();
    assert_ne!(before["functions"], after["functions"]);
    fs::write(&file, helper.replace("raw + 1", "sensorInput")).unwrap();
    let report = p.invoke(&["verify", "--coverage", "main.st", "normalize.st"], true);
    assert!(report.contains("UNRELATED eligible"), "{report}");
    assert!(
        report.contains("SAMPLE -> FILTERA -> NORMALIZE")
            || report.contains("SAMPLE -> FILTERB -> NORMALIZE"),
        "{report}"
    );
    assert!(report.contains("normalize.st"), "{report}");
    p.invoke(&args, false);
    assert_eq!(p.manifest(), after);
    p.invoke(&["emit-lean", "main.st", "normalize.st"], true);
    assert_eq!(p.manifest()["functions"].as_array().unwrap().len(), 1);
    assert!(!p.0.join("target/stc/lean/Generated/P_SAMPLE.lean").exists());
}

#[test]
fn namespaced_calls_use_aliases_and_constants() {
    let p = Project::new(
        "init",
        "
        TYPE Counts : DINT; END_TYPE
        VAR_GLOBAL CONSTANT Gain : DINT := 5; END_VAR
        NAMESPACE Sensor
        FUNCTION Times : DINT VAR_INPUT v : DINT; END_VAR
            Times := v * Gain;
        END_FUNCTION
        END_NAMESPACE
        FUNCTION ReadScaled : Counts VAR_INPUT raw : Counts; END_VAR
        VAR value : DINT := INT_TO_DINT(INT#7); END_VAR
            value := Sensor.Times(raw);
            ReadScaled := value;
        END_FUNCTION",
    );
    p.invoke(&["check", "main.st"], true);
    p.invoke(&["emit-lean", "--pou", "ReadScaled", "main.st"], true);
    let source =
        fs::read_to_string(p.0.join("target/stc/lean/Generated/P_READSCALED.lean")).unwrap();
    assert!(
        source.contains("import Generated.P_SENSOR.P_TIMES"),
        "{source}"
    );
    assert_eq!(p.manifest()["functions"].as_array().unwrap().len(), 2);

    // The frontend folds conversion calls in declarations. A runtime call
    // there must receive the same diagnostic on all three driver paths.
    let path = p.0.join("main.st");
    let source = fs::read_to_string(&path).unwrap();
    fs::write(
        &path,
        source.replace("INT_TO_DINT(INT#7)", "Sensor.Times(raw)"),
    )
    .unwrap();
    for args in [
        &["check", "main.st"][..],
        &["verify", "--coverage", "main.st"],
        &["emit-lean", "main.st"],
    ] {
        let message = p.invoke(args, false);
        assert!(message.contains("STC-E-CONST-001"), "{message}");
    }
}

#[test]
fn cycles_and_deferred_operations_do_not_block_the_sensor_root() {
    let p = Project::new(
        "cycles",
        include_str!("../../../examples/verification/sensor/main.st"),
    );
    fs::write(
        p.0.join("others.st"),
        "
        FUNCTION FirstFn : DINT VAR_INPUT n : DINT; END_VAR FirstFn := SecondFn(n); END_FUNCTION
        FUNCTION SecondFn : DINT VAR_INPUT n : DINT; END_VAR SecondFn := FirstFn(n); END_FUNCTION
        FUNCTION DefaultArg : DINT VAR_INPUT n : DINT := 5; END_VAR DefaultArg := n; END_FUNCTION
        FUNCTION Shifted : WORD VAR_INPUT n : WORD; END_VAR Shifted := SHL(n, 1); END_FUNCTION
        FUNCTION AsBool : BOOL VAR_INPUT n : INT; END_VAR AsBool := INT_TO_BOOL(n); END_FUNCTION
        FUNCTION Modes : BOOL VAR_INPUT b : BOOL; END_VAR Modes := SEL(b,FALSE,TRUE); END_FUNCTION
    ",
    )
    .unwrap();
    let report = p.invoke(&["verify", "--coverage", "main.st", "others.st"], true);
    for name in ["FIRSTFN", "SECONDFN", "DEFAULTARG", "SHIFTED", "ASBOOL"] {
        assert!(report.contains(&format!("{name} excluded")), "{report}");
    }
    assert!(
        report.contains("FIRSTFN -> SECONDFN -> FIRSTFN: recursive call"),
        "{report}"
    );
    assert!(report.contains("MODES eligible"), "{report}");
    p.invoke(
        &[
            "emit-lean",
            "main.st",
            "others.st",
            "--with-hir",
            "--pou",
            "ScaleSensor",
            "--pou",
            "ClampRaw",
        ],
        true,
    );
    let manifest = p.manifest();
    let entries = manifest["functions"].as_array().unwrap();
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[2]["name"], "SCALESENSOR");
    assert_eq!(
        entries[2]["dependencies"],
        serde_json::json!(["CLAMPRAW", "CONVERTCOUNTS"])
    );
}

#[test]
fn compiler_probes_emit_forwarders_and_checked_operations() {
    let probes = include_str!("../../../examples/verification/sensor/probes.st");
    let p = Project::new("probes",&format!("{probes}
        FUNCTION Mask : WORD VAR_INPUT x : WORD; END_VAR Mask := ((NOT x) OR x) XOR (x AND x); END_FUNCTION
        FUNCTION Route : BOOL VAR_INPUT x : BOOL; END_VAR Route := SEL(x, FALSE, TRUE); END_FUNCTION
        FUNCTION OuterCall : DINT VAR_INPUT x : DINT; END_VAR OuterCall := Reordered(x); END_FUNCTION
    "));
    p.invoke(&["emit-lean", "--with-hir", "main.st"], true);
    let generated = p.0.join("target/stc/lean/Generated");
    for name in [
        "P_MASK",
        "P_ROUTE",
        "P_SELECTINDEX",
        "P_REMAINDER",
        "P_MAGNITUDE",
    ] {
        assert!(generated.join(format!("{name}.lean")).is_file(), "{name}");
    }
    let outer = fs::read_to_string(generated.join("P_OUTERCALL.lean")).unwrap();
    assert!(outer.contains("Generated.P_REORDERED.adapter0"), "{outer}");
    assert!(outer.contains("Generated.P_REORDERED.hirAt"), "{outer}");
}

#[test]
fn motion_blocks_model_calls_and_link_helpers() {
    let motion = include_str!("../../../examples/verification/motion/main.st");
    let probes = include_str!("../../../examples/verification/motion/probes.st");
    let p = Project::new("motion", &format!("{motion}\n{probes}"));
    p.invoke(&["emit-lean", "main.st"], true);
    let generated = p.0.join("target/stc/lean/Generated");
    let axis = fs::read_to_string(generated.join("P_CYLINDER.lean")).unwrap();
    for key in [
        "inductive «CylinderMode»",
        "«RetractAlarm» => 40",
        "structure Inputs",
        "structure State",
        "structure Outputs",
        "def init",
        "def step",
        "def outputs",
        "«PrevRetract»",
    ] {
        assert!(axis.contains(key), "{key}");
    }
    assert!(!axis.contains("def hir"));
    p.invoke(
        &["emit-lean", "--with-hir", "--pou", "Recorder", "main.st"],
        true,
    );
    assert_eq!(p.manifest()["functions"].as_array().unwrap().len(), 2);
    assert!(!generated.join("P_CYLINDER.lean").exists());
    let recorder = fs::read_to_string(generated.join("P_RECORDER.lean")).unwrap();
    for key in [
        "def encode",
        "def initial",
        "def helpers",
        "def hir",
        ".case ",
        "some (5)",
        "throw .range",
        "Generated.P_TWICE.run",
        "«Saved».«Code»",
        "let mut «Delta»",
    ] {
        assert!(recorder.contains(key), "{key}");
    }
}

#[test]
fn blocks_exclude_unsupported_storage_and_dependencies() {
    let p = Project::new(
        "storage",
        r#"
VAR_GLOBAL Signal : BOOL; END_VAR
FUNCTION ReadSignal : BOOL
    ReadSignal := Signal;
END_FUNCTION
FUNCTION_BLOCK Monitor
VAR_OUTPUT Flag : BOOL := TRUE; END_VAR
    Flag := ReadSignal();
END_FUNCTION_BLOCK
FUNCTION_BLOCK Nested
VAR child : Monitor; END_VAR
    child();
END_FUNCTION_BLOCK
FUNCTION_BLOCK Startup
VAR_OUTPUT counter : DINT := 17; END_VAR
    counter := counter + 1;
END_FUNCTION_BLOCK
FUNCTION_BLOCK AliasBlock
VAR_IN_OUT dst : DINT; END_VAR
    dst := 0;
END_FUNCTION_BLOCK
FUNCTION_BLOCK AliasCaller
VAR child : AliasBlock; END_VAR
VAR_OUTPUT value : DINT; END_VAR
    child(dst := value);
END_FUNCTION_BLOCK
FUNCTION_BLOCK Standalone
VAR_OUTPUT n : DINT; END_VAR
    n := n + 1;
END_FUNCTION_BLOCK
"#,
    );
    let report = p.invoke(&["verify", "--coverage", "main.st"], true);
    for key in [
        "MONITOR -> READSIGNAL: nonlocal",
        "NESTED -> MONITOR -> READSIGNAL: nonlocal",
        "STARTUP eligible",
        "ALIASBLOCK excluded",
        "ALIASCALLER -> ALIASBLOCK",
        "STANDALONE eligible",
    ] {
        assert!(report.contains(key), "{report}");
    }
    p.invoke(&["emit-lean", "main.st"], true);
    let manifest = p.manifest();
    assert_eq!(manifest["functions"].as_array().unwrap().len(), 2);
    let startup = fs::read_to_string(p.0.join("target/stc/lean/Generated/P_STARTUP.lean")).unwrap();
    assert!(startup.contains("def init : State := ⟨(17 : Int)⟩"));
    p.invoke(&["emit-lean", "--pou", "Monitor", "main.st"], false);
    assert_eq!(p.manifest(), manifest);
}

#[test]
fn record_copies_named_calls_and_invalid_defaults() {
    let p = Project::new(
        "defaults",
        r#"
TYPE
    State : (low := 0, high := 15);
    Packet : STRUCT mk : DINT; tag : BOOL; END_STRUCT;
    Seed : STRUCT n : DINT := 5; ready : BOOL := TRUE; END_STRUCT;
    Small : INT (1..20);
    Preset : DINT (0..20) := 4;
    Choice : (first, second) := second;
    Other : (red := 10, blue := 20);
END_TYPE
FUNCTION Diff : DINT
VAR_INPUT leftArg, rightArg : DINT; END_VAR
    Diff := leftArg - rightArg;
END_FUNCTION
FUNCTION_BLOCK Copier
VAR_INPUT src : Packet; setting : State; END_VAR
VAR_OUTPUT dest : Packet; END_VAR
VAR_TEMP tmp : Packet; END_VAR
    tmp := src;
    IF setting > low THEN
        tmp.mk := Diff(rightArg := 1, leftArg := tmp.mk);
    END_IF;
    dest := tmp;
END_FUNCTION_BLOCK
FUNCTION_BLOCK EmptyState
VAR_INPUT i : DINT; END_VAR
VAR_TEMP st : DINT; END_VAR
    st := i + 1;
END_FUNCTION_BLOCK
FUNCTION_BLOCK NonzeroField
VAR_OUTPUT data : Seed; END_VAR
VAR
    partialSeed : Seed := (n := 0);
    mode : Other := blue;
    level : Preset := 7;
    offset : DINT := -3;
END_VAR
    data.n := Diff(data.n, partialSeed.n);
END_FUNCTION_BLOCK
FUNCTION_BLOCK TempDefault
VAR_TEMP data : Seed; END_VAR
    data.n := 0;
END_FUNCTION_BLOCK
FUNCTION_BLOCK SmallDefault
VAR n : Small; END_VAR
    n := 2;
END_FUNCTION_BLOCK
FUNCTION_BLOCK NonzeroDefault
VAR n : Preset; END_VAR
    n := 2;
END_FUNCTION_BLOCK
FUNCTION_BLOCK ChoiceDefault
VAR m : Choice; END_VAR
    m := first;
END_FUNCTION_BLOCK
FUNCTION_BLOCK NoZero
VAR m : Other; END_VAR
    m := blue;
END_FUNCTION_BLOCK
"#,
    );
    let report = p.invoke(&["verify", "--coverage", "main.st"], true);
    for reason in [
        "nonzero enumeration default",
        "nonzero subrange default",
        "NONZEROFIELD eligible",
        "nonzero structure field default is not applied to VAR_TEMP",
        "value outside closed enumeration",
        "default outside subrange",
    ] {
        assert!(report.contains(reason), "{report}");
    }
    p.invoke(&["emit-lean", "--with-hir", "main.st"], true);
    let generated = p.0.join("target/stc/lean/Generated");
    assert!(generated.join("P_EMPTYSTATE.lean").exists());
    let seeded = fs::read_to_string(generated.join("P_NONZEROFIELD.lean")).unwrap();
    for key in [
        "def init : State := ⟨⟨(5 : Int), true⟩, ⟨(0 : Int), true⟩",
        "(7 : Int), (-3 : Int)⟩",
        "⟨.int 32 true, 5⟩, ⟨.bool, 1⟩, ⟨.int 32 true, 0⟩, ⟨.bool, 1⟩",
        "⟨.int 32 true, 7⟩, ⟨.int 32 true, -3⟩",
        "Stc.Sem.boolPayload st.«partialSeed».«ready»",
        "Generated.P_DIFF.run",
    ] {
        assert!(seeded.contains(key), "{key}: {seeded}");
    }
    let copier = fs::read_to_string(generated.join("P_COPIER.lean")).unwrap();
    for key in [
        "def adapter0",
        "«dest» := «tmp»",
        "inductive «State'»",
        "«mk'»",
        "«tag'»",
    ] {
        assert!(copier.contains(key), "{key}: {copier}");
    }
}

const WATCHDOG: &str = include_str!("../../../examples/verification/watchdog/main.st");
const DEVICE: &str = include_str!("../../../examples/verification/watchdog/driver.st");
const INSTANCES: &str = include_str!("../../../examples/verification/watchdog/probes.st");

#[test]
fn nested_instances_follow_the_selected_dependency_closure() {
    let p = Project::new("channels", &format!("{WATCHDOG}\n{DEVICE}\n{INSTANCES}"));
    let report = p.invoke(&["verify", "--coverage", "main.st"], true);
    for key in [
        "SUPERVISORY -> DRIVERMONITOR -> COMMUNICATIONHANDLER",
        "COMMUNICATIONMONITOR eligible",
        "WATCHDOG eligible",
        "STATION eligible",
        "TRAPORDER eligible",
        "SAMPLERECEIVER eligible",
    ] {
        assert!(report.contains(key), "{report}");
    }
    let root = "CommunicationMonitor";
    p.invoke(&["emit-lean", "--pou", root, "main.st"], true);
    let generated = p.0.join("target/stc/lean/Generated");
    let monitor = generated.join("P_COMMUNICATIONMONITOR.lean");
    assert_eq!(p.manifest()["functions"].as_array().unwrap().len(), 2);
    assert!(generated.join("P_WATCHDOG.lean").exists());
    let direct = fs::read_to_string(&monitor).unwrap();
    assert!(!direct.contains("def hir"));
    for instance in ["ChannelA", "ChannelB"] {
        assert!(direct.contains(instance));
    }
    p.invoke(
        &["emit-lean", "--with-hir", "--pou", "Station", "main.st"],
        true,
    );
    assert!(!monitor.exists());
    assert_eq!(p.manifest()["functions"].as_array().unwrap().len(), 3);
    for name in ["STATION", "BATCH", "ACCUMULATE"] {
        let text = fs::read_to_string(generated.join(format!("P_{name}.lean"))).unwrap();
        assert!(text.contains("def hir") && text.contains("def initial"));
    }
    p.invoke(&["emit-lean", "--pou", "Supervisory", "main.st"], false);
    assert_eq!(p.manifest()["functions"].as_array().unwrap().len(), 3);
}

#[test]
fn child_output_transfers_use_the_destination_layout_in_both_modes() {
    let p = Project::new("fb-output-transfer", INSTANCES);
    for with_hir in [false, true] {
        let mut args = vec!["emit-lean", "--pou", "SampleReceiver", "main.st"];
        if with_hir {
            args.push("--with-hir");
        }
        p.invoke(&args, true);
        let module =
            fs::read_to_string(p.0.join("target/stc/lean/Generated/P_SAMPLERECEIVER.lean"))
                .unwrap();
        let (direct, hir) = module.split_once("def hir").unwrap_or((&module, ""));
        assert_eq!(!hir.is_empty(), with_hir);
        for conversion in [
            "(.int 16 true) (.int 32 true)",
            "(.int 16 false) (.int 32 true)",
            "(.bits 8) (.bits 16)",
        ] {
            assert!(direct.contains(&format!("Stc.Application.cast {conversion}")));
        }
        assert_eq!(
            hir.matches(".implicit s").count(),
            if with_hir { 4 } else { 0 }
        );
    }
}

#[test]
fn reject_aliased_outputs_temporary_instances_and_standard_blocks() {
    let p = Project::new(
        "fb-boundary",
        &format!(
            r#"{WATCHDOG}
FUNCTION_BLOCK Aliased
VAR x : CommunicationMonitor; y : BOOL; END_VAR
    x(AlarmA => y, AlarmB => y);
END_FUNCTION_BLOCK
FUNCTION_BLOCK Ephemeral
VAR_TEMP x : Watchdog; END_VAR
    x();
END_FUNCTION_BLOCK
FUNCTION_BLOCK Timed
VAR t : TON; END_VAR
    t();
END_FUNCTION_BLOCK
"#
        ),
    );
    let report = p.invoke(&["verify", "--coverage", "main.st"], true);
    for key in ["ALIASED excluded", "EPHEMERAL excluded", "TIMED excluded"] {
        assert!(report.contains(key), "{report}");
    }
}

#[test]
fn child_records_and_enums_link_their_scalar_helper() {
    let p = Project::new(
        "fb-records",
        r#"
TYPE
    Shade : (low := 0, high := 1);
    Packet : STRUCT
        Colour : Shade := high;
        Code : DINT := -4;
    END_STRUCT;
END_TYPE

FUNCTION AddOffset : DINT
VAR_INPUT n : DINT; m : DINT; END_VAR
    AddOffset := n + m;
END_FUNCTION

FUNCTION_BLOCK Collector
VAR_INPUT Data : Packet; Mode : Shade := high; END_VAR
VAR_OUTPUT Copy : Packet; Level : Shade; END_VAR
    Copy := Data;
    Copy.Code := AddOffset(m := 1, n := Data.Code);
    Level := Mode;
END_FUNCTION_BLOCK

FUNCTION_BLOCK Top
VAR_INPUT Input : Packet; Mode : Shade; END_VAR
VAR_OUTPUT Output : Packet; Colour : Shade; Code : DINT; END_VAR
VAR Box : Collector; END_VAR
    Box(Data := Input, Mode := Mode, Level => Colour);
    Output := Box.Copy;
    Code := Box.Copy.Code;
    Output.Colour := Box.Copy.Colour;
END_FUNCTION_BLOCK

FUNCTION_BLOCK BadWrite
VAR box : Collector; END_VAR
    box.Mode := high;
END_FUNCTION_BLOCK
FUNCTION_BLOCK BadRead
VAR box : Collector; END_VAR
VAR_OUTPUT Last : Shade; END_VAR
    Last := box.Mode;
END_FUNCTION_BLOCK
"#,
    );
    let report = p.invoke(&["verify", "--coverage", "main.st"], true);
    for key in [
        "TOP eligible",
        "direct child field write",
        "only child outputs are readable",
    ] {
        assert!(report.contains(key), "{report}");
    }
    p.invoke(
        &["emit-lean", "--with-hir", "--pou", "Top", "main.st"],
        true,
    );
    let generated = p.0.join("target/stc/lean/Generated");
    assert!(generated.join("P_ADDOFFSET.lean").exists());
    let top = fs::read_to_string(generated.join("P_TOP.lean")).unwrap();
    assert!(top.contains("Generated.P_COLLECTOR.step"));
    assert!(top.contains("Generated.P_ADDOFFSET.hir"));
    assert!(top.contains("adapter0"));
}

#[test]
fn child_subrange_boundaries_and_compound_output_targets() {
    let p = Project::new(
        "fb-ranges",
        r#"
TYPE
    Band : DINT (0..10);
    Box : STRUCT n : DINT; END_STRUCT;
END_TYPE
FUNCTION_BLOCK Reader
VAR_INPUT Level : Band; END_VAR
VAR_OUTPUT Reading : DINT; END_VAR
    Reading := Level;
END_FUNCTION_BLOCK
FUNCTION_BLOCK Bound
VAR_INPUT Raw : DINT; END_VAR
VAR_OUTPUT Display : Band; END_VAR
VAR r : Reader; END_VAR
    r(Level := Raw, Reading => Display);
END_FUNCTION_BLOCK
FUNCTION_BLOCK Compound
VAR_OUTPUT Display : Box; END_VAR
VAR r : Reader; END_VAR
    r(Reading => Display.n);
END_FUNCTION_BLOCK
"#,
    );
    let report = p.invoke(&["verify", "--coverage", "main.st"], true);
    assert!(report.contains("BOUND eligible"), "{report}");
    assert!(report.contains("COMPOUND excluded"), "{report}");
    assert!(
        report.contains("simple scalar output target required"),
        "{report}"
    );
    p.invoke(
        &["emit-lean", "--with-hir", "--pou", "Bound", "main.st"],
        true,
    );
    let bound = fs::read_to_string(p.0.join("target/stc/lean/Generated/P_BOUND.lean")).unwrap();
    let (before, after) = bound.split_once("Generated.P_READER.step").unwrap();
    assert!(before.contains("if «R'inputs».«Level» < (0 : Int)"));
    assert!(after.contains("if «Display» < (0 : Int)"));
}
