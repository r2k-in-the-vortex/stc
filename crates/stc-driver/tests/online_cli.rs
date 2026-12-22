//! Online-change driver tests (M6 phase 8): `stc rename`,
//! `stc online download/diff`, and `stc run --watch`.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use stc_got::{Manifest, PlanVerdict};
use stc_runtime::store::{Download, ManifestStore, StoredManifest};

fn stc() -> &'static str {
    env!("CARGO_BIN_EXE_stc")
}

fn clang() -> Option<&'static str> {
    static CLANG: OnceLock<Option<&'static str>> = OnceLock::new();
    CLANG
        .get_or_init(|| {
            let candidate = std::env::var("STC_CLANG").unwrap_or_else(|_| "clang".into());
            match Command::new(&candidate).arg("--version").output() {
                Ok(output) if output.status.success() => {
                    Some(Box::leak(candidate.into_boxed_str()))
                }
                _ => {
                    if std::env::var_os("STC_REQUIRE_CLANG").is_some() {
                        panic!("clang is required (STC_REQUIRE_CLANG=1) but was not found");
                    }
                    None
                }
            }
        })
        .as_ref()
        .copied()
}

fn runtime_artifact() -> PathBuf {
    common::runtime_static()
}

struct TestDir {
    path: PathBuf,
}

impl TestDir {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("stc-online-{}-{name}-{unique}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create test directory");
        Self { path }
    }

    fn path(&self, relative: &str) -> PathBuf {
        relative
            .split('/')
            .fold(self.path.clone(), |path, part| path.join(part))
    }

    fn write(&self, relative: &str, contents: &str) -> PathBuf {
        let path = self.path(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create source directory");
        }
        std::fs::write(&path, contents).expect("write test file");
        path
    }

    fn read(&self, relative: &str) -> String {
        std::fs::read_to_string(self.path(relative)).expect("read test file")
    }

    fn run(&self, directory: &str, args: &[&str]) -> Output {
        Command::new(stc())
            .args(args)
            .current_dir(self.path(directory))
            .output()
            .expect("run stc")
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn project_manifest(name: &str, extra: &str) -> String {
    format!(
        r#"schema = 1

[package]
name = "{name}"
version = "0.1.0"
language = "stc-2013-oop-utf8-v1"

[project]
sources = ["src/**/*.st"]
{extra}
"#
    )
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn build_module(project: &TestDir, clang: &str, baseline: Option<&Path>) -> Output {
    let mut args = vec![
        "build",
        "--manifest-path",
        "stc.toml",
        "--emit",
        "module",
        "--clang",
        clang,
        "--out-dir",
        "out",
    ];
    let baseline_text;
    if let Some(baseline) = baseline {
        baseline_text = baseline.to_string_lossy().into_owned();
        args.push("--got-manifest");
        args.push(&baseline_text);
    }
    project.run(".", &args)
}

fn read_manifest(path: &Path) -> Manifest {
    let text = std::fs::read_to_string(path).expect("manifest text");
    Manifest::decode_json(&text).expect("decode manifest")
}

fn root_id(manifest: &Manifest, suffix: &str) -> stc_got::GotId {
    manifest
        .roots
        .iter()
        .find(|root| {
            let path = root.key.split('#').next().unwrap_or(&root.key);
            path.eq_ignore_ascii_case(suffix) || path.ends_with(suffix)
        })
        .unwrap_or_else(|| panic!("no root ending in `{suffix}`: {:?}", keys(manifest)))
        .got_id
}

fn keys(manifest: &Manifest) -> Vec<&str> {
    manifest
        .roots
        .iter()
        .map(|root| root.key.as_str())
        .collect()
}

const RENAME_SOURCE: &str = "\
PROGRAM Main
VAR
  Speed : DINT; // Speed keeps its comment
  text : STRING[32];
END_VAR
  Speed := Speed + 1;
  text := 'Speed';
  // Speed stays in comments
END_PROGRAM
";

#[test]
fn rename_rewrites_identifiers_and_preserves_identity() {
    let Some(clang) = clang() else {
        eprintln!("note: clang not found; skipping rename test");
        return;
    };
    let project = TestDir::new("rename");
    project.write("stc.toml", &project_manifest("app", ""));
    project.write("src/main.st", RENAME_SOURCE);

    let first = build_module(&project, clang, None);
    assert_eq!(first.status.code(), Some(0), "{}", stderr(&first));
    let baseline = project.path("out/app.stc-got.json");
    let baseline_copy = project.path("baseline.json");
    std::fs::copy(&baseline, &baseline_copy).expect("copy baseline");
    let first_manifest = read_manifest(&baseline);
    let old_id = root_id(&first_manifest, "MAIN.SPEED");

    let dry = project.run(".", &["rename", "Main.Speed", "Main.Rate", "--dry-run"]);
    assert_eq!(dry.status.code(), Some(0), "{}", stderr(&dry));
    assert!(
        stdout(&dry).contains("Main.Speed -> Main.Rate"),
        "{}",
        stdout(&dry)
    );
    assert_eq!(project.read("src/main.st"), RENAME_SOURCE);
    assert!(!project.path("stc.renames.toml").exists());

    let rename = project.run(".", &["rename", "Main.Speed", "Main.Rate"]);
    assert_eq!(rename.status.code(), Some(0), "{}", stderr(&rename));
    let source = project.read("src/main.st");
    assert!(source.contains("Rate : DINT;"), "{source}");
    assert!(source.contains("Rate := Rate + 1;"), "{source}");
    assert!(source.contains("// Speed keeps its comment"), "{source}");
    assert!(source.contains("// Speed stays in comments"), "{source}");
    assert!(source.contains("text := 'Speed';"), "{source}");
    assert_eq!(source.matches("Speed").count(), 3, "{source}");
    let history = project.read("stc.renames.toml");
    assert!(history.contains("old = \"Main.Speed\""), "{history}");
    assert!(history.contains("new = \"Main.Rate\""), "{history}");

    let cold = project.run(".", &["build", "--emit", "ir", "--out-dir", "out-cold"]);
    assert_eq!(cold.status.code(), Some(0), "{}", stderr(&cold));
    assert!(
        stderr(&cold).contains("STC-W-PROJECT-002"),
        "{}",
        stderr(&cold)
    );

    let second = build_module(&project, clang, Some(&baseline_copy));
    assert_eq!(second.status.code(), Some(0), "{}", stderr(&second));
    let second_manifest = read_manifest(&project.path("out/app.stc-got.json"));
    assert_eq!(second_manifest.plan.verdict, PlanVerdict::OnlineCandidate);
    let new_id = root_id(&second_manifest, "MAIN.RATE");
    assert_eq!(old_id, new_id, "the rename must preserve the GotId");
}

const FB_FIELD_SOURCE: &str = "\
FUNCTION_BLOCK Counter
VAR RETAIN PUBLIC
  Retained : DINT;
END_VAR
  Retained := Retained + 1;
END_FUNCTION_BLOCK

PROGRAM Main
VAR
  counter : Counter;
END_VAR
  counter();
END_PROGRAM

CONFIGURATION Demo
RESOURCE Cpu ON Cpu
  TASK MainTask(INTERVAL := T#10ms, PRIORITY := 1);
  PROGRAM main WITH MainTask : Main;
END_RESOURCE
END_CONFIGURATION
";

#[test]
fn a_function_block_field_rename_is_rejected_before_prepare() {
    let Some(clang) = clang() else {
        eprintln!("note: clang not found; skipping FB field rename test");
        return;
    };

    let project = TestDir::new("fb-field-rename");
    project.write(
        "stc.toml",
        &project_manifest("app", "\nconfiguration = \"Demo\""),
    );
    project.write("src/main.st", FB_FIELD_SOURCE);

    let first = build_module(&project, clang, None);
    assert_eq!(first.status.code(), Some(0), "{}", stderr(&first));
    let baseline = project.path("out/app.stc-got.json");
    let baseline_copy = project.path("baseline.json");
    std::fs::copy(&baseline, &baseline_copy).expect("copy baseline");

    let rename = project.run(".", &["rename", "Counter.Retained", "Counter.Persistent"]);
    assert_eq!(rename.status.code(), Some(0), "{}", stderr(&rename));
    assert!(project.read("src/main.st").contains("Persistent : DINT;"));

    // The history preserves the field's identity, but the owner type's TYPEINFO
    // descriptor layout hash still covers the field block. The runtime refuses
    // to patch a changed descriptor shape while a live object depends on it
    // (D-151), so the plan rejects the candidate here instead of accepting a
    // swap that prepare would reject with STC-E-ONLINE-003.
    let second = build_module(&project, clang, Some(&baseline_copy));
    assert_eq!(second.status.code(), Some(1), "{}", stderr(&second));
    let text = format!("{}{}", stdout(&second), stderr(&second));
    assert!(text.contains("STC-E-ONLINE-001"), "{text}");
    assert!(
        text.contains("descriptor layout changed for `") && text.contains("#DESC:TYPEINFO"),
        "{text}"
    );
    assert!(
        !text.contains("STC-E-ONLINE-003"),
        "the rejection must happen at build time: {text}"
    );
}

#[test]
fn rename_dry_run_accepts_an_unmatched_test_source_glob() {
    let project = TestDir::new("rename-unmatched-tests");
    project.write(
        "stc.toml",
        &project_manifest("app", "\n[test]\nsources = [\"tests/**/*.st\"]\n"),
    );
    project.write("src/main.st", RENAME_SOURCE);

    let dry = project.run(".", &["rename", "Main.Speed", "Main.Rate", "--dry-run"]);
    assert_eq!(dry.status.code(), Some(0), "{}", stderr(&dry));
    assert!(
        stdout(&dry).contains("Main.Speed -> Main.Rate"),
        "{}",
        stdout(&dry)
    );
}

const THIS_SOURCE: &str = "\
FUNCTION_BLOCK Counter
VAR
  Speed : DINT;
END_VAR
  Speed := Speed + 1;
  THIS.Speed := THIS.Speed + 1;
END_FUNCTION_BLOCK

PROGRAM Main
VAR
  counter : Counter;
END_VAR
  counter();
END_PROGRAM
";

#[test]
fn rename_rewrites_this_and_implicit_members() {
    let Some(clang) = clang() else {
        eprintln!("note: clang not found; skipping THIS rename test");
        return;
    };
    let project = TestDir::new("rename-this");
    project.write("stc.toml", &project_manifest("app", ""));
    project.write("src/main.st", THIS_SOURCE);
    let first = build_module(&project, clang, None);
    assert_eq!(first.status.code(), Some(0), "{}", stderr(&first));
    let baseline = project.path("out/app.stc-got.json");
    let baseline_copy = project.path("baseline.json");
    std::fs::copy(&baseline, &baseline_copy).expect("copy baseline");

    let rename = project.run(".", &["rename", "Counter.Speed", "Counter.Rate"]);
    assert_eq!(rename.status.code(), Some(0), "{}", stderr(&rename));
    let source = project.read("src/main.st");
    assert!(source.contains("Rate := Rate + 1;"), "{source}");
    assert!(source.contains("THIS.Rate := THIS.Rate + 1;"), "{source}");
    assert!(!source.contains("Speed"), "{source}");

    let history = project.read("stc.renames.toml");
    assert!(history.contains("old = \"Counter.Speed\""), "{history}");
    assert!(history.contains("new = \"Counter.Rate\""), "{history}");

    // A field rename of an FB type keeps its history and its `GotId`, but the
    // owner type's TYPEINFO descriptor shape covers the field block, so the
    // candidate is rejected before prepare (D-151). A control with the same
    // shape whose owner is not a class/FB still deploys online; see
    // `rename_rewrites_identifiers_and_preserves_identity`.
    let second = build_module(&project, clang, Some(&baseline_copy));
    assert_eq!(second.status.code(), Some(1), "{}", stderr(&second));
    let text = format!("{}{}", stdout(&second), stderr(&second));
    assert!(text.contains("STC-E-ONLINE-001"), "{text}");
    assert!(text.contains("#DESC:TYPEINFO"), "{text}");
}

#[test]
fn rename_preserves_bom_and_line_endings() {
    let project = TestDir::new("rename-encoding");
    project.write("stc.toml", &project_manifest("app", ""));
    let source = "\u{feff}PROGRAM Main\r\nVAR\r\n  Speed : DINT;\r\nEND_VAR\r\n  Speed := Speed + 1;\r\nEND_PROGRAM\r\n";
    let path = project.path("src/main.st");
    std::fs::create_dir_all(path.parent().expect("parent")).expect("create src");
    std::fs::write(&path, source).expect("write source");

    let rename = project.run(".", &["rename", "Main.Speed", "Main.Rate"]);
    assert_eq!(rename.status.code(), Some(0), "{}", stderr(&rename));
    let bytes = std::fs::read(&path).expect("read source");
    assert!(bytes.starts_with(&[0xEF, 0xBB, 0xBF]), "BOM was lost");
    let text = String::from_utf8(bytes).expect("utf8");
    assert!(text.contains("Rate : DINT;"), "{text}");
    assert!(text.contains("Rate := Rate + 1;"), "{text}");
    assert_eq!(text.matches("\r\n").count(), source.matches("\r\n").count());
    assert!(!text.replace("\r\n", "").contains('\n'), "{text}");
}

#[test]
fn rename_history_composes_chains_oldest_first() {
    let Some(clang) = clang() else {
        eprintln!("note: clang not found; skipping rename chain test");
        return;
    };
    let project = TestDir::new("rename-chain");
    project.write("stc.toml", &project_manifest("app", ""));
    project.write(
        "src/main.st",
        "VAR_GLOBAL\n  counter : DINT;\nEND_VAR\nPROGRAM Main\n  counter := counter + 1;\nEND_PROGRAM\n",
    );
    let first = build_module(&project, clang, None);
    assert_eq!(first.status.code(), Some(0), "{}", stderr(&first));
    let baseline = project.path("out/app.stc-got.json");
    let baseline_copy = project.path("baseline.json");
    std::fs::copy(&baseline, &baseline_copy).expect("copy baseline");
    let old_id = root_id(&read_manifest(&baseline), "COUNTER");

    project.write(
        "src/main.st",
        "VAR_GLOBAL\n  total : DINT;\nEND_VAR\nPROGRAM Main\n  total := total + 1;\nEND_PROGRAM\n",
    );
    project.write(
        "stc.renames.toml",
        "schema = 1\n\n[[rename]]\nold = \"counter\"\nnew = \"counts\"\n\n\
         [[rename]]\nold = \"counts\"\nnew = \"total\"\n",
    );
    let second = build_module(&project, clang, Some(&baseline_copy));
    assert_eq!(second.status.code(), Some(0), "{}", stderr(&second));
    let updated = read_manifest(&project.path("out/app.stc-got.json"));
    assert_eq!(updated.plan.verdict, PlanVerdict::OnlineCandidate);
    assert_eq!(root_id(&updated, "TOTAL"), old_id);
}

#[test]
fn rename_preserves_values_across_an_online_swap() {
    let Some(clang) = clang() else {
        eprintln!("note: clang not found; skipping rename swap test");
        return;
    };
    let project = TestDir::new("rename-swap");
    project.write("stc.toml", &project_manifest("app", ""));
    project.write(
        "src/main.st",
        "VAR_GLOBAL\n  counter : DINT;\nEND_VAR\nPROGRAM Main\n  counter := counter + 1;\nEND_PROGRAM\n",
    );
    let first = project.run(
        ".",
        &[
            "build",
            "--manifest-path",
            "stc.toml",
            "--emit",
            "module",
            "--clang",
            clang,
            "--out-dir",
            "out1",
        ],
    );
    assert_eq!(first.status.code(), Some(0), "{}", stderr(&first));
    let baseline = project.path("out1/app.stc-got.json");
    let baseline_copy = project.path("baseline.json");
    std::fs::copy(&baseline, &baseline_copy).expect("copy baseline");
    let v1_manifest = read_manifest(&baseline);
    let counter_id = root_id(&v1_manifest, "COUNTER");

    let v1_module = project
        .path("out1")
        .join(module_name(&project.path("out1/app.stc-meta.json")));
    let v1_candidate = stc_runtime::Candidate::open(
        &stc_runtime::host_platform(),
        &v1_module,
        &project.path("out1/app.stc-got.bin"),
    )
    .expect("v1 candidate");
    let mut host = stc_runtime::Host::new(
        stc_runtime::host_platform(),
        stc_runtime::ManifestStore::memory(),
    );
    match host
        .load(v1_candidate, stc_runtime::LoadMode::Cold)
        .expect("cold load")
    {
        stc_runtime::LoadOutcome::ColdInstalled { .. } => {}
        other => panic!("expected a cold install, got {other:?}"),
    }
    host.root_storage_mut(counter_id).expect("counter storage")[..4]
        .copy_from_slice(&42_i32.to_le_bytes());

    let rename = project.run(".", &["rename", "counter", "total"]);
    assert_eq!(rename.status.code(), Some(0), "{}", stderr(&rename));
    let second = project.run(
        ".",
        &[
            "build",
            "--manifest-path",
            "stc.toml",
            "--emit",
            "module",
            "--clang",
            clang,
            "--out-dir",
            "out2",
            "--got-manifest",
            baseline_copy.to_str().unwrap(),
        ],
    );
    assert_eq!(second.status.code(), Some(0), "{}", stderr(&second));
    let v2_manifest = read_manifest(&project.path("out2/app.stc-got.json"));
    let total_id = root_id(&v2_manifest, "TOTAL");
    assert_eq!(total_id, counter_id);

    let v2_module = project
        .path("out2")
        .join(module_name(&project.path("out2/app.stc-meta.json")));
    let v2_candidate = stc_runtime::Candidate::open(
        &stc_runtime::host_platform(),
        &v2_module,
        &project.path("out2/app.stc-got.bin"),
    )
    .expect("v2 candidate");
    match host
        .load(v2_candidate, stc_runtime::LoadMode::Online)
        .expect("online load")
    {
        stc_runtime::LoadOutcome::Prepared { .. } => {}
        other => panic!("expected a prepared change, got {other:?}"),
    }
    host.activate().expect("activate");
    let value = host.root_storage(total_id).expect("renamed storage");
    assert_eq!(
        i32::from_le_bytes(value[..4].try_into().expect("four bytes")),
        42,
        "the renamed root must keep its value"
    );
    host.cycle().expect("cycle");
    host.shutdown().expect("shutdown");
}

#[test]
fn fb_defaults_apply_only_to_fresh_roots_across_rollback_and_commit() {
    use stc_runtime::{Candidate, CycleOutcome, Host, LoadMode, LoadOutcome};

    let Some(clang) = clang() else { return };
    // Adding another instance keeps the FB layout compatible while introducing
    // new roots with exactly the same field declarations as the preserved ones.
    let first = TestDir::new("fb-first");
    let second = TestDir::new("fb-second");
    let build =
        |dir: &TestDir, initial: i32, declarations: &str, body: &str, baseline: Option<&Path>| {
            dir.write("stc.toml", &project_manifest("app", ""));
            dir.write(
                "src/main.st",
                &format!(
                    r#"
FUNCTION_BLOCK Counter
VAR_OUTPUT Y : DINT := {initial}; END_VAR
VAR N : DINT := 2; END_VAR
    Y := Y + N;
    N := N + 1;
END_FUNCTION_BLOCK
VAR_GLOBAL
    Existing : Counter;
    {declarations}
END_VAR
PROGRAM Main
    {body}
    Existing();
END_PROGRAM
"#
                ),
            );
            let output = build_module(dir, clang, baseline);
            assert!(output.status.success(), "{}", stderr(&output));
            read_manifest(&dir.path("out/app.stc-got.json"))
        };
    let open = |dir: &TestDir| {
        let module = dir
            .path("out")
            .join(module_name(&dir.path("out/app.stc-meta.json")));
        Candidate::open(
            &stc_runtime::host_platform(),
            &module,
            &dir.path("out/app.stc-got.bin"),
        )
        .expect("open compiled module")
    };
    let v1 = build(&first, 17, "", "", None);
    let v2 = build(
        &second,
        90,
        "Fresh : Counter; Divisor : DINT := 1; Sink : DINT;",
        "Fresh(); Sink := 1 / Divisor;",
        Some(&first.path("out/app.stc-got.json")),
    );
    let existing = [root_id(&v1, "EXISTING.Y"), root_id(&v1, "EXISTING.N")];
    let fresh = [root_id(&v2, "FRESH.Y"), root_id(&v2, "FRESH.N")];
    let digest = |manifest: &Manifest, id| {
        manifest
            .roots
            .iter()
            .find(|root| root.got_id == id)
            .unwrap()
            .initializer_digest
            .expect("explicit field default")
    };
    assert_ne!(digest(&v1, existing[0]), digest(&v2, existing[0]));
    assert_eq!(digest(&v1, existing[1]), digest(&v2, existing[1]));
    for (old, new) in existing.into_iter().zip(fresh) {
        assert_eq!(digest(&v2, old), digest(&v2, new));
    }
    let divisor = root_id(&v2, "DIVISOR");
    let values = |host: &Host, fields: [stc_got::GotId; 2]| {
        fields.map(|id| i32::from_le_bytes(host.root_storage(id).unwrap()[..4].try_into().unwrap()))
    };
    let mut host = Host::new(stc_runtime::host_platform(), ManifestStore::memory());
    host.load(open(&first), LoadMode::Cold).unwrap();
    let original = host.active_generation().unwrap();
    assert_eq!(values(&host, existing), [17, 2]);
    host.cycle().unwrap();
    host.cycle().unwrap();
    assert_eq!(values(&host, existing), [22, 4]);

    let candidate = open(&second);
    let diff = host.diff(&candidate).unwrap();
    assert_eq!(
        diff.decision,
        Some(stc_runtime::PlanDecision::Online),
        "{diff:?}"
    );
    let ignored: Vec<_> = diff
        .diagnostics
        .iter()
        .filter(|d| d.code == stc_got::codes::W_ONLINE_INITIALIZER)
        .map(|d| d.got_id)
        .collect();
    assert_eq!(ignored, [Some(existing[0])]);

    // Only the candidate's fresh state is written before the deliberate trap.
    // Shared roots are not a transaction log for arbitrary ST writes.
    let activate = |host: &mut Host, candidate: Candidate| {
        let before = values(host, existing);
        assert!(matches!(
            host.load(candidate, LoadMode::Online).unwrap(),
            LoadOutcome::Prepared { .. }
        ));
        assert_eq!(values(host, existing), before);
        host.activate().unwrap();
        assert_eq!(values(host, fresh), [90, 2]);
    };
    activate(&mut host, candidate);
    assert_eq!(values(&host, existing), [22, 4]);
    host.root_storage_mut(divisor).unwrap()[..4].copy_from_slice(&0_i32.to_le_bytes());
    let outcome = host.cycle().unwrap();
    let CycleOutcome::RolledBack { restored, reason } = outcome else {
        panic!("expected rollback, got {outcome:?}");
    };
    assert_eq!(restored, original);
    let trap = stc_codegen::abi::trap::DIV_ZERO;
    assert!(reason.contains(&format!("code {trap} at span")), "{reason}");
    assert!(!host.rollback_pending());
    assert_eq!(
        host.export_manifest().unwrap().header.build_id,
        v1.header.build_id
    );
    assert!(fresh.iter().all(|&id| host.root_storage(id).is_none()));
    assert_eq!(values(&host, existing), [22, 4]);
    host.cycle().unwrap();
    assert_eq!(values(&host, existing), [26, 5]);

    // Retry the same candidate. Its previously modified fresh roots must
    // start from their own defaults, while the old instance keeps advancing.
    activate(&mut host, open(&second));
    assert_eq!(values(&host, existing), [26, 5]);
    assert!(matches!(
        host.cycle().unwrap(),
        CycleOutcome::Committed { .. }
    ));
    assert_eq!(
        host.export_manifest().unwrap().header.build_id,
        v2.header.build_id
    );
    assert_eq!(values(&host, existing), [31, 6]);
    assert_eq!(values(&host, fresh), [92, 3]);
    host.cycle().unwrap();
    assert_eq!(values(&host, existing), [37, 7]);
    assert_eq!(values(&host, fresh), [95, 4]);
    host.shutdown().unwrap();
}

fn module_name(metadata: &Path) -> String {
    let text = std::fs::read_to_string(metadata).expect("metadata");
    let value = stc_got::json::parse(&text).expect("metadata json");
    value
        .as_object()
        .and_then(|object| object.get("module"))
        .and_then(|module| module.as_object())
        .and_then(|module| module.get("file"))
        .and_then(stc_got::Json::as_str)
        .expect("module file")
        .to_owned()
}

#[test]
fn rename_reports_unknown_targets_and_conflicts() {
    let project = TestDir::new("rename-errors");
    project.write("stc.toml", &project_manifest("app", ""));
    project.write("src/main.st", RENAME_SOURCE);

    let unknown = project.run(".", &["rename", "Main.Missing", "Main.Other"]);
    assert_eq!(unknown.status.code(), Some(2), "{}", stderr(&unknown));
    assert!(
        stderr(&unknown).contains("STC-E-PROJECT-013"),
        "{}",
        stderr(&unknown)
    );

    let move_key = project.run(".", &["rename", "Main.Speed", "Other.Rate"]);
    assert_eq!(move_key.status.code(), Some(2), "{}", stderr(&move_key));

    let existing = project.run(".", &["rename", "Main.Speed", "Main.text"]);
    assert_eq!(existing.status.code(), Some(2), "{}", stderr(&existing));

    project.write(
        "stc.renames.toml",
        "schema = 1\n\n[[rename]]\nold = \"Main.Speed\"\nnew = \"Main.Rate\"\n\n\
         [[rename]]\nold = \"Main.Speed\"\nnew = \"Main.Pace\"\n",
    );
    let conflict = project.run(".", &["build", "--emit", "ir"]);
    assert_eq!(conflict.status.code(), Some(2), "{}", stderr(&conflict));
    assert!(
        stderr(&conflict).contains("STC-E-PROJECT-013"),
        "{}",
        stderr(&conflict)
    );
}

const DOWNLOAD_SOURCE_V1: &str = "\
VAR_GLOBAL
  counter : DINT;
END_VAR
PROGRAM Main
VAR
  ticks : DINT;
END_VAR
  ticks := ticks + 1;
  counter := ticks;
END_PROGRAM
";

const DOWNLOAD_SOURCE_V2: &str = "\
VAR_GLOBAL
  counter : DINT;
END_VAR
PROGRAM Main
VAR
  ticks : DINT;
END_VAR
  ticks := ticks + 2;
  counter := ticks;
END_PROGRAM
";

const DOWNLOAD_SOURCE_TICKCOUNT: &str = "\
VAR_GLOBAL
  counter : DINT;
END_VAR
PROGRAM Main
VAR
  tickCount : DINT;
END_VAR
  tickCount := tickCount + 2;
  counter := tickCount;
END_PROGRAM
";

#[test]
fn online_download_exports_a_valid_envelope() {
    let Some(clang) = clang() else {
        eprintln!("note: clang not found; skipping download test");
        return;
    };
    let project = TestDir::new("download");
    project.write("stc.toml", &project_manifest("app", ""));
    project.write("src/main.st", DOWNLOAD_SOURCE_V1);
    let build = build_module(&project, clang, None);
    assert_eq!(build.status.code(), Some(0), "{}", stderr(&build));

    let store_dir = project.path("store");
    let manifest = read_manifest(&project.path("out/app.stc-got.json"));
    let stored = StoredManifest::new(manifest).expect("stored manifest");
    let build_id = stored.build_id;
    let mut store = ManifestStore::open(&store_dir);
    store.install(stored).expect("install store");

    let out = project.path("download.json");
    let binary = project.path("download.bin");
    let download = project.run(
        ".",
        &[
            "online",
            "download",
            "--store",
            store_dir.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
            "--binary",
            binary.to_str().unwrap(),
        ],
    );
    assert_eq!(download.status.code(), Some(0), "{}", stderr(&download));
    let text = std::fs::read_to_string(&out).expect("envelope");
    let parsed = Download::from_json_text(&text).expect("valid envelope");
    assert_eq!(parsed.deployment.build_id, build_id);
    assert_eq!(
        parsed.manifest_json(),
        std::fs::read_to_string(project.path("out/app.stc-got.json")).expect("baseline json")
    );
    assert!(!parsed.layout.entries.is_empty());
    let binary_bytes = std::fs::read(&binary).expect("binary projection");
    assert_eq!(binary_bytes, parsed.manifest_binary());

    let stdout_download = project.run(
        ".",
        &["online", "download", "--store", store_dir.to_str().unwrap()],
    );
    assert_eq!(
        stdout_download.status.code(),
        Some(0),
        "{}",
        stderr(&stdout_download)
    );
    assert!(stdout(&stdout_download).contains("stc-host-download"));
    Download::from_json_text(&stdout(&stdout_download)).expect("stdout envelope");

    let missing = project.run(
        ".",
        &[
            "online",
            "download",
            "--store",
            project.path("missing").to_str().unwrap(),
        ],
    );
    assert_eq!(missing.status.code(), Some(1), "{}", stderr(&missing));
    assert!(
        stderr(&missing).contains("STC-E-ONLINE-009"),
        "{}",
        stderr(&missing)
    );

    let corrupt = project.path("corrupt");
    std::fs::create_dir_all(&corrupt).expect("corrupt store");
    std::fs::write(corrupt.join("current"), "not-a-build-id\n").expect("pointer");
    let corrupt = project.run(
        ".",
        &["online", "download", "--store", corrupt.to_str().unwrap()],
    );
    assert_eq!(corrupt.status.code(), Some(1), "{}", stderr(&corrupt));
    assert!(
        stderr(&corrupt).contains("STC-E-ONLINE-009"),
        "{}",
        stderr(&corrupt)
    );
}

#[test]
fn online_diff_compares_against_a_baseline_or_store() {
    let Some(clang) = clang() else {
        eprintln!("note: clang not found; skipping diff test");
        return;
    };
    let project = TestDir::new("diff");
    project.write("stc.toml", &project_manifest("app", ""));
    project.write("src/main.st", DOWNLOAD_SOURCE_V1);
    let first = build_module(&project, clang, None);
    assert_eq!(first.status.code(), Some(0), "{}", stderr(&first));
    let baseline = project.path("out/app.stc-got.json");
    let baseline_copy = project.path("baseline.json");
    std::fs::copy(&baseline, &baseline_copy).expect("copy baseline");

    let store_dir = project.path("store");
    let stored = StoredManifest::new(read_manifest(&baseline)).expect("stored");
    let mut store = ManifestStore::open(&store_dir);
    store.install(stored).expect("install");

    project.write("src/main.st", DOWNLOAD_SOURCE_V2);
    let second = build_module(&project, clang, Some(&baseline_copy));
    assert_eq!(second.status.code(), Some(0), "{}", stderr(&second));
    let candidate = project.path("out/app.stc-got.json");

    let compatible = project.run(
        ".",
        &[
            "online",
            "diff",
            candidate.to_str().unwrap(),
            "--baseline",
            baseline_copy.to_str().unwrap(),
        ],
    );
    assert_eq!(
        compatible.status.code(),
        Some(0),
        "stdout:\n{}\nstderr:\n{}",
        stdout(&compatible),
        stderr(&compatible)
    );
    assert!(
        stderr(&compatible).contains("compatibility compatible"),
        "{}",
        stderr(&compatible)
    );

    let via_store = project.run(
        ".",
        &[
            "online",
            "diff",
            candidate.to_str().unwrap(),
            "--store",
            store_dir.to_str().unwrap(),
            "--message-format",
            "json",
        ],
    );
    assert_eq!(via_store.status.code(), Some(0), "{}", stderr(&via_store));
    assert!(
        stdout(&via_store).contains("\"verdict\":\"compatible\""),
        "{}",
        stdout(&via_store)
    );

    // A cold candidate has no online plan; it is not compatible.
    let cold = project.run(
        ".",
        &[
            "build",
            "--manifest-path",
            "stc.toml",
            "--emit",
            "module",
            "--clang",
            clang,
            "--out-dir",
            "out-cold",
        ],
    );
    assert_eq!(cold.status.code(), Some(0), "{}", stderr(&cold));
    let cold_diff = project.run(
        ".",
        &[
            "online",
            "diff",
            project.path("out-cold/app.stc-got.json").to_str().unwrap(),
            "--baseline",
            baseline_copy.to_str().unwrap(),
        ],
    );
    assert_eq!(
        cold_diff.status.code(),
        Some(1),
        "stdout:\n{}\nstderr:\n{}",
        stdout(&cold_diff),
        stderr(&cold_diff)
    );
    assert!(
        stderr(&cold_diff).contains("compatibility cold"),
        "{}",
        stderr(&cold_diff)
    );

    project.write("bad.json", "{not a manifest");
    let malformed = project.run(
        ".",
        &[
            "online",
            "diff",
            "bad.json",
            "--baseline",
            baseline_copy.to_str().unwrap(),
        ],
    );
    assert_eq!(malformed.status.code(), Some(2), "{}", stderr(&malformed));

    let missing_baseline = project.run(".", &["online", "diff", candidate.to_str().unwrap()]);
    assert_eq!(
        missing_baseline.status.code(),
        Some(2),
        "{}",
        stderr(&missing_baseline)
    );
}

#[test]
fn project_build_uses_the_active_runtime_store_baseline() {
    let Some(clang) = clang() else {
        eprintln!("note: clang not found; skipping active-baseline test");
        return;
    };
    let project = TestDir::new("active-baseline");
    project.write(
        "stc.toml",
        &project_manifest("app", "\n[runtime]\nmanifest-dir = \"store\"\n"),
    );
    project.write("src/main.st", DOWNLOAD_SOURCE_V1);
    let first = build_module(&project, clang, None);
    assert_eq!(first.status.code(), Some(0), "{}", stderr(&first));
    let baseline = read_manifest(&project.path("out/app.stc-got.json"));
    let first_id = root_id(&baseline, "MAIN.TICKS");
    let mut store = ManifestStore::open(project.path("store"));
    store
        .install(StoredManifest::new(baseline).expect("stored"))
        .expect("install");

    project.write("src/main.st", DOWNLOAD_SOURCE_V2);
    let second = project.run(
        ".",
        &[
            "build",
            "--emit",
            "module",
            "--clang",
            clang,
            "--out-dir",
            "out",
        ],
    );
    assert_eq!(second.status.code(), Some(0), "{}", stderr(&second));
    assert!(
        stderr(&second).contains("compatibility compatible"),
        "{}",
        stderr(&second)
    );
    let updated = read_manifest(&project.path("out/app.stc-got.json"));
    assert_eq!(updated.plan.verdict, PlanVerdict::OnlineCandidate);
    assert_eq!(root_id(&updated, "MAIN.TICKS"), first_id);

    // The active store is also the default download source.
    let download = project.run(".", &["online", "download"]);
    assert_eq!(download.status.code(), Some(0), "{}", stderr(&download));
    Download::from_json_text(&stdout(&download)).expect("envelope");
}

/// Watch tests each spawn a full build-and-watch process tree. Running several
/// at once starves the shared build on a small runner and makes their timing
/// deadlines flaky, so they take this lock and run one at a time.
fn watch_test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[test]
fn watch_rebuilds_and_deploys_a_code_change() {
    let Some(clang) = clang() else {
        eprintln!("note: clang not found; skipping watch test");
        return;
    };
    let _serial = watch_test_lock();
    let runtime = runtime_artifact();
    let project = TestDir::new("watch");
    project.write(
        "stc.toml",
        &project_manifest("app", "\n[runtime]\nmanifest-dir = \"runtime\"\n"),
    );
    project.write("src/main.st", DOWNLOAD_SOURCE_V1);
    let store_dir = project.path("runtime");

    let mut child = Command::new(stc())
        .args([
            "run",
            "--watch",
            "--watch-timeout",
            "20s",
            "--clang",
            clang,
            "--runtime",
            runtime.to_str().unwrap(),
            "--store",
            store_dir.to_str().unwrap(),
        ])
        .current_dir(&project.path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn watch");

    // Wait for the initial launch and store install, then change the source.
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline && !store_dir.join("current").is_file() {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(
        store_dir.join("current").is_file(),
        "watch did not install the initial baseline"
    );
    std::thread::sleep(Duration::from_millis(500));
    let old_manifest = ManifestStore::open(&store_dir)
        .active()
        .expect("initial baseline")
        .manifest
        .clone();
    let old_id = root_id(&old_manifest, "MAIN.TICKS");

    // A source rename is recorded in the history; both files change and the
    // watcher must deploy a preserved identity.
    let rename = project.run(".", &["rename", "Main.ticks", "Main.tickCount"]);
    assert_eq!(rename.status.code(), Some(0), "{}", stderr(&rename));
    let deadline = Instant::now() + Duration::from_secs(12);
    let mut renamed = None;
    while Instant::now() < deadline {
        if let Some(active) = ManifestStore::open(&store_dir).active()
            && active
                .manifest
                .roots
                .iter()
                .any(|root| root.key.contains("MAIN.TICKCOUNT"))
        {
            renamed = Some(active.manifest.clone());
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let renamed = renamed.expect("watch did not deploy the rename");
    assert_eq!(root_id(&renamed, "MAIN.TICKCOUNT"), old_id);

    // A new source file discovered by the glob must trigger another build.
    project.write("src/extra.st", "VAR_GLOBAL\n  extra : DINT;\nEND_VAR\n");
    project.write("src/main.st", DOWNLOAD_SOURCE_TICKCOUNT);

    let output = wait_with_timeout(&mut child, Duration::from_secs(40));
    let output = output.expect("watch exited");
    let text = format!("{}\n{}", stdout(&output), stderr(&output));
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.matches("deployed build").count() >= 2, "{text}");
    assert!(text.contains("watch timeout reached"), "{text}");

    let download = project.run(
        ".",
        &["online", "download", "--store", store_dir.to_str().unwrap()],
    );
    assert_eq!(download.status.code(), Some(0), "{}", stderr(&download));
    let envelope = Download::from_json_text(&stdout(&download)).expect("download envelope");
    assert_ne!(
        envelope.deployment.build_id,
        stc_got::GotId::from_bytes([0; 16])
    );
    assert_eq!(root_id(envelope.manifest(), "MAIN.TICKCOUNT"), old_id);
    assert!(
        envelope
            .manifest()
            .roots
            .iter()
            .any(|root| root.key.contains("EXTRA")),
        "the new source file was not deployed"
    );
}

#[test]
fn watch_rebuilds_when_the_selected_profile_changes() {
    let Some(clang) = clang() else {
        eprintln!("note: clang not found; skipping watch profile test");
        return;
    };
    let _serial = watch_test_lock();
    let runtime = runtime_artifact();
    let project = TestDir::new("watch-profile");
    project.write(
        "stc.toml",
        &project_manifest(
            "app",
            "\n[build]\nout-dir = \"out\"\n\n[io]\nconfig = \"io/bench.toml\"\n\n\
             [runtime]\nmanifest-dir = \"runtime\"\n",
        ),
    );
    project.write("src/main.st", DOWNLOAD_SOURCE_V1);
    project.write("io/bench.toml", "# initial profile\n");
    let store_dir = project.path("runtime");
    let metadata = project.path("out/app.stc-meta.json");

    let mut child = Command::new(stc())
        .args([
            "run",
            "--watch",
            "--watch-timeout",
            "40s",
            "--clang",
            clang,
            "--runtime",
            runtime.to_str().unwrap(),
            "--store",
            store_dir.to_str().unwrap(),
        ])
        .current_dir(&project.path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn watch");

    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline && !store_dir.join("current").is_file() {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(store_dir.join("current").is_file(), "no initial baseline");
    // Let the watch connect to the host and deploy the initial build before the
    // profile edit, so the rebuild under test cannot be the initial one.
    std::thread::sleep(Duration::from_millis(500));

    // The initial build embeds the selected profile text in the metadata.
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut initial = String::new();
    while Instant::now() < deadline {
        initial = std::fs::read_to_string(&metadata).unwrap_or_default();
        if initial.contains("initial profile") {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(initial.contains("initial profile"), "{initial}");

    // A profile edit is not a manifest or source edit, so only the snapshot's
    // selected-profile path can trigger the rebuild.
    project.write("io/bench.toml", "# updated profile\n");
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut rebuilt = false;
    while Instant::now() < deadline {
        if let Ok(text) = std::fs::read_to_string(&metadata)
            && text.contains("updated profile")
        {
            rebuilt = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(
        rebuilt,
        "the watch did not rebuild after the selected profile changed"
    );

    drop(child.stdin.take().expect("watch stdin"));
    let output = wait_with_timeout(&mut child, Duration::from_secs(40)).expect("watch exited");
    let text = format!("{}\n{}", stdout(&output), stderr(&output));
    assert_eq!(output.status.code(), Some(0), "{text}");
    // The profile is part of the runtime configuration hash, so the rebuilt
    // candidate cannot be deployed online; the watch must still rebuild and
    // keep the active generation.
    assert!(
        text.contains("stale baseline; rebuilding against the active manifest"),
        "{text}"
    );
    assert!(text.contains("keeping generation"), "{text}");
    assert!(text.contains("watch stopped"), "{text}");
}

#[test]
fn watch_stops_on_an_interrupt_with_exit_code_130() {
    let Some(clang) = clang() else {
        eprintln!("note: clang not found; skipping watch interrupt test");
        return;
    };
    let _serial = watch_test_lock();
    let runtime = runtime_artifact();
    let project = TestDir::new("watch-interrupt");
    project.write(
        "stc.toml",
        &project_manifest("app", "\n[runtime]\nmanifest-dir = \"runtime\"\n"),
    );
    project.write("src/main.st", DOWNLOAD_SOURCE_V1);
    let store_dir = project.path("runtime");
    let mut command = Command::new(stc());
    command
        .args([
            "run",
            "--watch",
            "--watch-timeout",
            "30s",
            "--clang",
            clang,
            "--runtime",
            runtime.to_str().unwrap(),
            "--store",
            store_dir.to_str().unwrap(),
        ])
        .current_dir(&project.path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        command.creation_flags(CREATE_NEW_PROCESS_GROUP);
    }
    let mut child = command.spawn().expect("spawn watch");
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline && !store_dir.join("current").is_file() {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(store_dir.join("current").is_file(), "no initial baseline");
    std::thread::sleep(Duration::from_millis(500));
    interrupt(child.id());
    let output = wait_with_timeout(&mut child, Duration::from_secs(30)).expect("watch exited");
    let text = format!("{}\n{}", stdout(&output), stderr(&output));
    assert_eq!(output.status.code(), Some(130), "{text}");
    assert!(text.contains("watch interrupted"), "{text}");
}

/// Sends a console interrupt to one child process.
fn interrupt(pid: u32) {
    assert!(
        stc_runtime::signal::interrupt_process(pid),
        "the platform rejected the interrupt request"
    );
}

#[test]
fn watch_stops_when_stdin_closes() {
    let Some(clang) = clang() else {
        eprintln!("note: clang not found; skipping watch stdin test");
        return;
    };
    let _serial = watch_test_lock();
    let runtime = runtime_artifact();
    let project = TestDir::new("watch-stdin");
    project.write(
        "stc.toml",
        &project_manifest("app", "\n[runtime]\nmanifest-dir = \"runtime\"\n"),
    );
    project.write("src/main.st", DOWNLOAD_SOURCE_V1);
    let store_dir = project.path("runtime");
    let mut child = Command::new(stc())
        .args([
            "run",
            "--watch",
            "--watch-timeout",
            "30s",
            "--clang",
            clang,
            "--runtime",
            runtime.to_str().unwrap(),
            "--store",
            store_dir.to_str().unwrap(),
        ])
        .current_dir(&project.path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn watch");

    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline && !store_dir.join("current").is_file() {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(store_dir.join("current").is_file(), "no initial baseline");
    std::thread::sleep(Duration::from_millis(500));

    // Closing the pipe is the IDE's graceful stop signal: the watch stops the
    // host through its control channel and exits 0, not 130.
    drop(child.stdin.take().expect("watch stdin"));
    let output = wait_with_timeout(&mut child, Duration::from_secs(20)).expect("watch exited");
    let text = format!("{}\n{}", stdout(&output), stderr(&output));
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("watching for changes"), "{text}");
    assert!(text.contains("watch stopped"), "{text}");
    assert!(!text.contains("watch interrupted"), "{text}");
}

#[test]
fn watch_keeps_the_old_generation_on_a_build_error() {
    let Some(clang) = clang() else {
        eprintln!("note: clang not found; skipping watch failure test");
        return;
    };
    let _serial = watch_test_lock();
    let runtime = runtime_artifact();
    let project = TestDir::new("watch-failure");
    project.write(
        "stc.toml",
        &project_manifest("app", "\n[runtime]\nmanifest-dir = \"runtime\"\n"),
    );
    project.write("src/main.st", DOWNLOAD_SOURCE_V1);
    let store_dir = project.path("runtime");
    let mut child = Command::new(stc())
        .args([
            "run",
            "--watch",
            "--watch-timeout",
            "18s",
            "--clang",
            clang,
            "--runtime",
            runtime.to_str().unwrap(),
            "--store",
            store_dir.to_str().unwrap(),
        ])
        .current_dir(&project.path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn watch");
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline && !store_dir.join("current").is_file() {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(store_dir.join("current").is_file(), "no initial baseline");
    let initial = std::fs::read_to_string(store_dir.join("current")).expect("current");
    std::thread::sleep(Duration::from_millis(400));

    project.write(
        "src/main.st",
        "PROGRAM Main\n  THIS IS NOT VALID\nEND_PROGRAM\n",
    );
    std::thread::sleep(Duration::from_secs(3));
    let still_initial = std::fs::read_to_string(store_dir.join("current")).expect("current");
    assert_eq!(
        initial, still_initial,
        "a failed build must keep the old generation"
    );

    project.write("src/main.st", DOWNLOAD_SOURCE_V2);
    let output = wait_with_timeout(&mut child, Duration::from_secs(40)).expect("watch exited");
    let text = format!("{}\n{}", stdout(&output), stderr(&output));
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("build failed; keeping generation"), "{text}");
    assert!(text.contains("deployed build"), "{text}");
    let final_current = std::fs::read_to_string(store_dir.join("current")).expect("current");
    assert_ne!(
        final_current, initial,
        "the recovery build must be deployed"
    );

    let download = project.run(
        ".",
        &["online", "download", "--store", store_dir.to_str().unwrap()],
    );
    assert_eq!(download.status.code(), Some(0), "{}", stderr(&download));
    let envelope = Download::from_json_text(&stdout(&download)).expect("envelope");
    assert!(
        final_current.contains(&envelope.deployment.build_id.to_hex_plain()),
        "{final_current}"
    );
}

#[test]
fn online_download_can_request_a_live_host() {
    let Some(clang) = clang() else {
        eprintln!("note: clang not found; skipping live download test");
        return;
    };
    let project = TestDir::new("live-download");
    project.write("stc.toml", &project_manifest("app", ""));
    project.write("src/main.st", DOWNLOAD_SOURCE_V1);
    let build = build_module(&project, clang, None);
    assert_eq!(build.status.code(), Some(0), "{}", stderr(&build));
    let stored =
        StoredManifest::new(read_manifest(&project.path("out/app.stc-got.json"))).expect("stored");
    let build_id = stored.build_id;

    project.write("src/main.st", DOWNLOAD_SOURCE_V2);
    let candidate = project.run(
        ".",
        &[
            "build",
            "--manifest-path",
            "stc.toml",
            "--emit",
            "module",
            "--clang",
            clang,
            "--out-dir",
            "out2",
            "--got-manifest",
            project.path("out/app.stc-got.json").to_str().unwrap(),
        ],
    );
    assert_eq!(candidate.status.code(), Some(0), "{}", stderr(&candidate));
    let candidate_path = project.path("out2/app.stc-got.json");

    let endpoint = {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let token = format!("{}-{id}", std::process::id());
        if cfg!(windows) {
            format!(r"\\.\pipe\stc-online-test-{token}")
        } else {
            std::env::temp_dir()
                .join(format!("stc-online-test-{token}.sock"))
                .to_string_lossy()
                .into_owned()
        }
    };
    let server = stc_runtime::control::ControlServer::bind(&endpoint, "nonce").expect("bind");
    let mut store = ManifestStore::memory();
    store.install(stored).expect("install");
    let mut host = stc_runtime::Host::new(stc_runtime::host_platform(), store);
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));

    let output = std::thread::scope(|scope| {
        let stop_worker = std::sync::Arc::clone(&stop);
        let worker = scope.spawn(move || {
            while !stop_worker.load(Ordering::Relaxed) {
                server.process(&mut host);
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        let output = project.run(
            ".",
            &[
                "online", "download", "--host", &endpoint, "--nonce", "nonce",
            ],
        );
        let diff = project.run(
            ".",
            &[
                "online",
                "diff",
                candidate_path.to_str().unwrap(),
                "--host",
                &endpoint,
                "--nonce",
                "nonce",
            ],
        );
        let wrong = project.run(
            ".",
            &[
                "online", "download", "--host", &endpoint, "--nonce", "wrong",
            ],
        );
        stop.store(true, Ordering::Relaxed);
        worker.join().expect("worker");
        (output, diff, wrong)
    });
    let (output, diff, wrong) = output;
    assert_eq!(
        diff.status.code(),
        Some(0),
        "stdout:\n{}\nstderr:\n{}",
        stdout(&diff),
        stderr(&diff)
    );
    assert!(
        stderr(&diff).contains("compatibility compatible"),
        "{}",
        stderr(&diff)
    );
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let envelope = Download::from_json_text(&stdout(&output)).expect("live envelope");
    assert_eq!(envelope.deployment.build_id, build_id);
    assert_eq!(wrong.status.code(), Some(1), "{}", stderr(&wrong));
    assert!(
        stderr(&wrong).contains("STC-E-ONLINE-007"),
        "{}",
        stderr(&wrong)
    );
}

fn wait_with_timeout(child: &mut Child, timeout: Duration) -> Option<Output> {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => {
                let mut stdout_pipe = child.stdout.take().expect("stdout");
                let mut stderr_pipe = child.stderr.take().expect("stderr");
                use std::io::Read;
                let mut out = String::new();
                let mut err = String::new();
                let _ = stdout_pipe.read_to_string(&mut out);
                let _ = stderr_pipe.read_to_string(&mut err);
                let status = child.wait().ok()?;
                return Some(Output {
                    status,
                    stdout: out.into_bytes(),
                    stderr: err.into_bytes(),
                });
            }
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(100));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}
