use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_stc")
}

#[test]
fn closed_stdout_is_not_an_internal_error() {
    let config = TempFile::new("pipe", b"");
    std::fs::remove_file(config.path()).unwrap();
    let path = config.path().to_str().unwrap();
    let init = run(&["ethercat", "config", "init", "--config", path]);
    assert!(init.status.success(), "{init:?}");
    for extra in [&[][..], &["--message-format", "json"]] {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let output = Command::new(binary())
            .args(["ethercat", "config", "show", "--config", path])
            .args(extra)
            .stdout(writer)
            .env("RUST_BACKTRACE", "1")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
    }
}

struct TempFile {
    path: PathBuf,
}

impl TempFile {
    fn new(name: &str, contents: &[u8]) -> Self {
        let directory = std::env::temp_dir().join(format!("stc-cli-{}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("create temp directory");
        let path = directory.join(format!("{name}.st"));
        std::fs::write(&path, contents).expect("write temp file");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn run(args: &[&str]) -> Output {
    Command::new(binary())
        .args(args)
        .output()
        .expect("run the stc binary")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

const VALID: &str = "PROGRAM P\nVAR\n  x : DINT;\nEND_VAR\n  x := 1;\nEND_PROGRAM\n";
const INVALID: &str = "PROGRAM P\n  x := ;\nEND_PROGRAM\n";
const RELAXED: &str =
    "PROGRAM P\nVAR\n  x : DINT;\nEND_VAR\nIF TRUE THEN x := 1; END_IF\nEND_PROGRAM\n";

#[test]
fn parse_prints_a_cst_and_succeeds() {
    let file = TempFile::new("parse_ok", VALID.as_bytes());
    let output = run(&["parse", file.path().to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(0));
    let text = stdout(&output);
    assert!(text.contains("SourceFile"));
    assert!(text.contains("ProgramDecl"));
    assert!(text.contains("AssignStmt"));
    assert!(stderr(&output).is_empty(), "{}", stderr(&output));
}

#[test]
fn parse_ast_adds_the_typed_dump() {
    let file = TempFile::new("parse_ast", VALID.as_bytes());
    let output = run(&["parse", file.path().to_str().unwrap(), "--ast"]);
    assert_eq!(output.status.code(), Some(0));
    let text = stdout(&output);
    assert!(text.contains("# ast"), "{text}");
    assert!(text.contains("ProgramDecl@"), "{text}");
}

#[test]
fn check_reports_errors_on_stderr_and_exits_one() {
    let file = TempFile::new("check_bad", INVALID.as_bytes());
    let output = run(&["check", file.path().to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stdout(&output).is_empty());
    assert!(
        stderr(&output).contains("STC-E-GRAM-105"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn check_json_emits_one_object_per_line_on_stdout() {
    let file = TempFile::new("check_json", INVALID.as_bytes());
    let output = run(&[
        "check",
        file.path().to_str().unwrap(),
        "--message-format=json",
    ]);
    assert_eq!(output.status.code(), Some(1));
    let text = stdout(&output);
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines.len(), 1, "{text}");
    assert!(
        lines[0].starts_with('{') && lines[0].ends_with('}'),
        "{text}"
    );
    assert!(lines[0].contains("\"code\":\"STC-E-GRAM-105\""), "{text}");
    assert!(stderr(&output).is_empty(), "{}", stderr(&output));
}

#[test]
fn relaxed_mode_accepts_the_superset() {
    let file = TempFile::new("relaxed", RELAXED.as_bytes());
    let strict = run(&["check", file.path().to_str().unwrap()]);
    assert_eq!(strict.status.code(), Some(1));
    assert!(stderr(&strict).contains("STC-E-GRAM-107"));

    let relaxed = run(&["check", file.path().to_str().unwrap(), "--relaxed"]);
    assert_eq!(relaxed.status.code(), Some(0), "{}", stderr(&relaxed));
}

#[test]
fn invalid_utf8_is_reported_through_tokenize_bytes() {
    let file = TempFile::new("invalid_utf8", b"PROGRAM P\n  x := \xFF;\nEND_PROGRAM\n");
    let output = run(&["check", file.path().to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("STC-E-LEX-001"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn missing_file_and_usage_errors_exit_two() {
    let output = run(&["check", "definitely-not-a-file.st"]);
    assert_eq!(output.status.code(), Some(2));

    let output = run(&[]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), stdout(&run(&["--help"])));

    let output = run(&["parse"]);
    assert_eq!(output.status.code(), Some(2));

    let output = run(&["frobnicate", "x.st"]);
    assert_eq!(output.status.code(), Some(2));

    let file = TempFile::new("usage", VALID.as_bytes());
    let output = run(&[
        "check",
        file.path().to_str().unwrap(),
        "--message-format=xml",
    ]);
    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn check_reports_semantic_errors() {
    let file = TempFile::new(
        "check_semantic",
        b"PROGRAM P
VAR
  x : DINT;
END_VAR
  x := missing;
END_PROGRAM
",
    );
    let output = run(&["check", file.path().to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("STC-E-NAME-001"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn check_semantic_json_has_a_stable_code() {
    let file = TempFile::new(
        "check_semantic_json",
        b"PROGRAM P
VAR
  x : DINT;
END_VAR
  x := missing;
END_PROGRAM
",
    );
    let output = run(&[
        "check",
        file.path().to_str().unwrap(),
        "--message-format=json",
    ]);
    assert_eq!(output.status.code(), Some(1));
    let text = stdout(&output);
    assert!(text.contains("\"code\":\"STC-E-NAME-001\""), "{text}");
    assert!(stderr(&output).is_empty(), "{}", stderr(&output));
}

#[test]
fn check_accepts_multiple_files_in_one_session() {
    let namespace = TempFile::new(
        "multi_ns",
        b"NAMESPACE ProjectDep
FUNCTION F : DINT
VAR_INPUT a : DINT; END_VAR
  F := a + 1;
END_FUNCTION
END_NAMESPACE
",
    );
    let program = TempFile::new(
        "multi_main",
        b"PROGRAM P
USING ProjectDep;
VAR
  x : DINT;
END_VAR
  x := F(1);
END_PROGRAM
",
    );
    let output = run(&[
        "check",
        program.path().to_str().unwrap(),
        namespace.path().to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
}

#[test]
fn parse_errors_suppress_semantic_cascades() {
    let file = TempFile::new(
        "check_parse_cascade",
        b"PROGRAM P
VAR
  x : DINT;
END_VAR
  x := ;
  y := missing;
END_PROGRAM
",
    );
    let output = run(&["check", file.path().to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    let text = stderr(&output);
    assert!(text.contains("STC-E-GRAM-105"), "{text}");
    assert!(!text.contains("STC-E-NAME-001"), "{text}");
}

#[test]
fn help_and_version_succeed() {
    let help = run(&["--help"]);
    assert_eq!(help.status.code(), Some(0));
    assert!(stdout(&help).contains("Usage:"));

    let version = run(&["--version"]);
    assert_eq!(version.status.code(), Some(0));
    assert!(stdout(&version).starts_with("stc "));
}

#[test]
fn run_help_names_the_host_rt_facility() {
    let help = run(&["run", "--help"]);
    assert_eq!(help.status.code(), Some(0));
    let text = stdout(&help)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    #[cfg(target_os = "linux")]
    {
        assert!(
            text.contains("`--rt` sets the cycle thread to `SCHED_FIFO` (default priority 90)"),
            "{text}"
        );
        assert!(
            text.contains("uses absolute monotonic sleeps; `--rt-cpu` pins it to one CPU"),
            "{text}"
        );
    }
    #[cfg(windows)]
    {
        assert!(
            text.contains("`--rt` raises the cycle thread to `THREAD_PRIORITY_TIME_CRITICAL`"),
            "{text}"
        );
        assert!(
            text.contains("registers it with MMCSS when available"),
            "{text}"
        );
        assert!(
            text.contains("`--rt-cpu`/`--rt-priority` are Linux-only"),
            "{text}"
        );
    }
    #[cfg(target_os = "macos")]
    {
        assert!(
            text.contains("`--rt` applies a Mach `THREAD_TIME_CONSTRAINT_POLICY`"),
            "{text}"
        );
        assert!(
            text.contains("falling back to an interactive QoS class"),
            "{text}"
        );
        assert!(
            text.contains("`--rt-cpu`/`--rt-priority` are Linux-only"),
            "{text}"
        );
    }
}

#[test]
fn ast_with_check_is_a_usage_error() {
    let file = TempFile::new("ast_check", VALID.as_bytes());
    let output = run(&["check", file.path().to_str().unwrap(), "--ast"]);
    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn check_does_not_print_a_dump() {
    let file = TempFile::new("check_quiet", VALID.as_bytes());
    let output = run(&["check", file.path().to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(0));
    assert!(stdout(&output).is_empty());
}

#[test]
fn check_reports_lexical_and_syntax_errors_together() {
    let file = TempFile::new(
        "check_both",
        b"PROGRAM P\n  x := \xFF;\n  y := ;\nEND_PROGRAM\n",
    );
    let output = run(&["check", file.path().to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    let text = stderr(&output);
    assert!(text.contains("STC-E-LEX-001"), "{text}");
    assert!(text.contains("STC-E-GRAM-105"), "{text}");
}

#[test]
fn parse_json_suppresses_the_dump() {
    let file = TempFile::new("parse_json", VALID.as_bytes());
    let output = run(&[
        "parse",
        file.path().to_str().unwrap(),
        "--message-format",
        "json",
    ]);
    assert_eq!(output.status.code(), Some(0));
    assert!(stdout(&output).is_empty());
}

#[test]
fn parse_with_errors_still_prints_the_dump_and_exits_one() {
    let file = TempFile::new("parse_bad", INVALID.as_bytes());
    let output = run(&["parse", file.path().to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stdout(&output).contains("SourceFile"));
    assert!(stderr(&output).contains("STC-E-GRAM-105"));
}

#[test]
fn every_documented_path_has_contextual_help() {
    let markdown = include_str!("../../../CLI.md");
    for name in markdown
        .lines()
        .filter_map(|line| line.strip_prefix("## `stc ")?.strip_suffix('`'))
    {
        let words = name.split_whitespace().collect::<Vec<_>>();
        let mut trailing = words.clone();
        trailing.push("--help");
        let mut leading = vec!["help"];
        leading.extend(words);
        let long = run(&trailing);
        assert!(long.status.success(), "{name}: {}", stderr(&long));
        let text = stdout(&long);
        assert_eq!(text.lines().next(), Some(format!("stc {name}").as_str()));
        assert!(!text.contains('\x1b'), "{name}");
        assert_eq!(text, stdout(&run(&leading)), "{name}");
        *trailing.last_mut().unwrap() = "-h";
        assert_eq!(text, stdout(&run(&trailing)), "{name}");
    }
}

#[test]
fn help_layout_color_and_error_context() {
    let overview = stdout(&run(&["help"]));
    assert_eq!(overview, stdout(&run(&["-h"])));
    assert!(overview.lines().count() <= 40);
    for group in ["PROJECT", "ENGINEERING", "TOOLS", "OPTIONS"] {
        assert!(overview.lines().any(|line| line == group));
    }
    assert!(!overview.contains("--manifest-path"));
    let narrow = Command::new(binary())
        .args(["ethercat", "sdo", "read", "--help"])
        .env("COLUMNS", "48")
        .env("NO_COLOR", "1")
        .output()
        .unwrap();
    let text = stdout(&narrow);
    assert!(
        text.lines()
            .filter(|line| !line.starts_with("https://"))
            .all(|line| line.chars().count() <= 48),
        "{text}"
    );
    let example = text
        .split_once("EXAMPLE\n")
        .unwrap()
        .1
        .split_once("\n\n")
        .unwrap()
        .0;
    let joined = example.replace(" `\n", " ").replace(" \\\n", " ");
    assert_eq!(
        joined.split_whitespace().collect::<Vec<_>>().join(" "),
        "stc ethercat sdo read 0 0x1000 0 --config engineering.json --esi-dir ./esi"
    );
    assert!(!text.contains('\x1b'));
    assert!(stdout(&run(&["--color", "always", "--help"])).contains("\x1b["));
    assert!(!stdout(&run(&["build", "--color=never", "--help"])).contains('\x1b'));
    assert!(stderr(&run(&["ethrcat"])).contains("Did you mean `stc ethercat`?"));
    let missing = run(&["ethercat", "sdo", "read"]);
    assert_eq!(missing.status.code(), Some(2));
    assert!(stderr(&missing).contains("stc ethercat sdo read --help"));
    assert_eq!(run(&["help", "ethercat", "phantom"]).status.code(), Some(2));
}
