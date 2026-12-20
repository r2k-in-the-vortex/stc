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
        "FUNCTION F : INT F := INT#5; END_FUNCTION",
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
    for name in ["WIDE", "OUTER", "LOOPING", "WITHCALL", "WITHMOD"] {
        assert!(report.contains(&format!("{name} excluded")), "{report}");
    }
    p.invoke(&["emit-lean", "main.st"], true);
    let manifest = p.manifest();
    let entries = manifest["functions"].as_array().unwrap();
    assert_eq!(entries.len(), 4);
    for (entry, name) in entries
        .iter()
        .zip(["ADJUST", "FAULTY", "GUARDED", "TOGGLE"])
    {
        assert_eq!(entry["name"], name);
        assert!(
            p.0.join("target/stc/lean")
                .join(entry["path"].as_str().unwrap())
                .exists()
        );
    }
}
