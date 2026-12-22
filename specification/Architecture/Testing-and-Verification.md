# Testing and Verification

Status: M4.5, M5, and M6 implementation and test plans complete (2026-10-27); M6 conformance/UI corpus, Lean vectors, traceability, fuzz smoke, and CI matrix active; M6.5 phase 0 fixed the debug suite contracts (protocol, access, checkpoints, builds, diagnostics) and the debug tests are implemented and active (2026-10-28); M7 adds the cross-target, packaging, examples, manifest-hardening, and performance evidence (2026-10-28); WL-10 adds ST statement coverage to `stc test` (2026-10-31)  
Profile: `stc-2013-oop-utf8-v1`  
Related: [Runtime](Runtime-and-Execution.md), [Online Change and GOT](Online-Change-and-GOT.md), [Debug and Monitoring](Debug-and-Monitoring.md), [CLI/Manifest](CLI-and-Manifest.md)

> **M4/M4.5 status:** IR snapshots, clang verification (`STC_REQUIRE_CLANG=1` in CI), execution
> tests, C-harness library tests, process-image tests, scalar retained-state tests, determinism
> checks, the 20k-term deep chain, and the six fuzz targets are implemented. The execution tests
> build `stc-runtime` once per test process and link harnesses with the driver toolchain
> discovery. M4.5 phases 6–9 add the host lifecycle, preservation/remap, artifact/metadata
> fuzzing, byte-identical end-to-end double builds across output directories, combined
> launcher/embedding artifact loading, malformed-baseline/metadata negatives, concurrent
> generation pinning, and a recorded switch-latency measurement. CI runs an explicit `online`
> job on Windows x64 and Ubuntu x64 and caps fuzz inputs at one MiB. Phase 10 applies the
> documentation and handover pass. The M5 suites below are implemented, including phase 4b
> interface/attempt/reference C harnesses, module-level warm swaps that preserve interface
> values and class handles with stable descriptors, fresh-record and rollback coverage, and OOP
> fuzz seeds.
>
> **M6 phase 6 status (2026-10-26):** `stc test` and `crates/stc-test` are implemented. Discovery
> is syntax-level; each test builds one cold ABI 2 module under `target/stc/test/<artifact>` with
> the synthetic `STC_TEST` configuration; the test host is a generated launcher over the runtime's
> `stc_rt_test_main`. `STC_ASSERT` lowers to the existing assert service (the host records and
> continues; a driver sidecar maps span IDs to messages/locations), `STC_CLOCK_ADVANCE(T#…)`
> advances the mock clock through host ABI 2.2 service 12, and `STC_IO_SET_INPUT(offset, value)` /
> `STC_IO_GET_OUTPUT(offset)` access the process image. The runner enforces per-test timeouts,
> kills on expiry, parses the one-line result, and supports filters, `--list`, `--no-run`,
> expected traps, `-- --nocapture`, and human/JSON reports. Production builds exclude test units
> and assert calls.
>
> **M6 phase 10 status (2026-10-27):** the conformance corpus, UI snapshots, `xtask`, rule
> traceability, fuzz smoke, and the CI matrix are active. `tests/conformance` has 29 cases in 17
> areas with `.meta.toml` rule annotations; `tests/ui` has 25 diagnostic snapshots with
> `//~ ERROR`/`//~ WARNING` line annotations and committed `.stderr` renders;
> `crates/xtask` implements `cargo xtask test --suite ui|conformance|execution|projects` and
> `cargo xtask traceability --check`; `fuzz_manifest` and the six artifact/compiler targets are
> seeded; and the `ui`, `conformance`, `execution`, `projects`, `traceability`, `lean`, and
> `fuzz-smoke` jobs run on the documented matrix. The phase also exposed and fixed a UTF-8
> dynamic-index codegen defect (`STC-E-CODEGEN-002`).
>
> **M6.5 status (2026-10-28):** the debug/monitoring surface is implemented and the debug suite is
> active. `cargo xtask test --suite debug` runs twelve targets (115 tests) on Windows and Linux;
> the `debug` CI job preflights `llvm-readobj`/`readelf` and runs the suite with
> `STC_REQUIRE_CLANG=1`; the ignored `debug_overhead` test and the opt-in `Debug overhead`
> workflow record the informational measurement. Phase 9 passed the full workspace, clippy,
> formatting, and traceability checks, and phase 10 closed the documentation and M7 handover
> (D-183).
>
> **M7 status (2026-10-28):** the release candidate adds the `cross-target` suite (nine triples
> plus exe/lib rejection), the `examples` project smoke (hello, motor/motorlib, online-change),
> `manifest_hardening` (format-1, cross-mode, truncated, and tampered manifests), package
> verification in `cargo xtask package`, archive/PDB cleanliness tests, and the ignored
> `performance` measurement. `projects` now runs `projects`, `online_cli`, `manifest_hardening`,
> and `examples`. CI adds the `cross-target` and `package` jobs on Windows and Linux; the package
> job builds, checksums, and exercises the unpacked layout in a fresh project. Release evidence is
> recorded in `RELEASE-CHECKLIST.md`; timing remains informational (D-193).
>
> **WL-10 status (2026-10-31):** `stc test --coverage` reports statement coverage for ST production
> code compiled into test artifacts. Codegen instruments test builds only through a module-owned
> counter array; the test host writes one raw sidecar per test; the driver aggregates by canonical
> source span and writes deterministic `coverage.json` (`stc-coverage/1`), `lcov.info` (LCOV),
> and a human summary. The model, exclusions, formats, and limits are in §2.6. The executable
> example is `examples/coverage/`; committed golden reports are under
> `crates/stc-driver/tests/coverage/expected/` and are checked by
> `crates/stc-driver/tests/coverage_evidence.rs`. No host ABI, GOT/manifest, metadata, production
> module, or test-result shape changed.

## 1. Layers of testing

| Layer | What it proves | Location |
| --- | --- | --- |
| Lexer unit/snapshot | Tokenization, spans, trivia, errors | `crates/stc-lexer/tests` |
| Parser/CST | Grammar coverage, round-trip, recovery | `crates/stc-parser/tests`, `tests/ui` |
| Analyzer | Names, types, conversions, OOP rules, diagnostics | `crates/stc-sema/tests`, `tests/ui` |
| HIR lowering | Resolution, explicit casts, call targets | `crates/stc-sema/tests` |
| IR generation | Deterministic IR, ABI, structure, clang verification, snapshots | `crates/stc-codegen/tests` |
| Execution | Generated executables, library harnesses, traps, process image | `crates/stc-driver/tests` |
| Conformance | Profile feature matrix and edge cases | `tests/conformance` |
| Standard library | Functions and FBs | `crates/stc-codegen/tests`, `crates/stc-driver/tests/execution.rs`, `tests/conformance/stdlib` |
| Pragmas | JSON payload parsing, balanced braces, non-nesting, validation, precedence | `crates/stc-parser/tests`, `tests/ui` |
| I/O metadata | Process-image layout, `AT` type checks, binding hints/overrides, unbound defaults | `crates/stc-codegen/tests`, `crates/stc-driver/tests/state_io_cli.rs`, `tests/conformance/io` |
| State/retain | Warm/cold restart, layout hash, CRC/corruption, atomic write, mismatch policy | `crates/stc-runtime/tests`, `crates/stc-driver/tests/state_io_cli.rs`, `tests/conformance/state` |
| Online change | Load/prepare/activate/commit/rollback/unload, preservation, cold download, O(1) switch, jitter | `crates/stc-runtime/tests`, `crates/stc-driver/tests/online_cli.rs`, `manifest_hardening.rs` |
| GOT/manifest | `GotId` identity/rename/move, exact-parent, download/consume, byte-identical double builds, format-1/cross-mode/tamper rejection, corrupt/manifest fuzzing | `crates/stc-got/tests`, `crates/stc-codegen/tests`, `crates/stc-driver/tests` |
| Descriptors/OOP | Runtime descriptors, vtable cells, handle preservation, interface nullability, place descriptors | `crates/stc-runtime/tests/descriptor_lifecycle.rs`, `crates/stc-codegen/tests`, `tests/conformance/oop` |
| Debug/monitoring | Typed read/write/force/watch, breakpoints/step/call stack, DWARF/CodeView, swap teardown | `cargo xtask test --suite debug` (twelve targets) |
| Real-time boundary | Switch latency, maintenance jitter, service-thread contention, generation pinning | `crates/stc-runtime/tests` |
| Cross-target | IR/object emission for nine triples, header architecture/endianness, exe/lib rejection | `crates/stc-driver/tests/cross_target.rs` |
| Packaging | Layout, checksums, version, formats/ABI, debug-free archive/shared library, stripped archive still links | `cargo xtask package`, `crates/stc-driver/tests/package.rs`, `debug_release.rs` |
| Examples | Every committed example checks, builds both modes, runs, tests, and formats | `crates/stc-driver/tests/examples.rs` |
| Performance | Build/cycle/switch/debug timings, recorded host/regime, non-gating | `crates/stc-driver/tests/performance.rs`, `debug_overhead.rs`, `crates/stc-runtime/tests/switch_latency.rs`, `specification/Verification/Performance.md` |
| Formatter | Idempotence, comment/trivia preservation, strict output, `--check` | `crates/stc-fmt/tests`, `crates/stc-driver/tests/fmt_cli.rs` |
| Syntax API | `SyntaxKind` discriminants/names stable and append-only; semver surface | `crates/stc-syntax/tests` |
| Lean | Exact-function models and proofs | `lean/`, `tests/vectors` |
| CLI/manifest | Verbs, exit codes, JSON, configuration, dependency graph, `stc.lock`/`--locked` | `crates/stc-manifest/tests`, `crates/stc-driver/tests/cli_project.rs`, `project_cli.rs` |
| Project workflow | `new/check/build/run/test/fmt/clean` end-to-end, rename/download/diff/watch | `crates/stc-driver/tests/projects.rs`, `online_cli.rs` |
| Fuzzing | Robustness of lexer/parser/analyzer/codegen | `fuzz/` |
| Cross-target | IR/object emission for targets other than host | CI |
| Host portability | Full workspace tests and end-to-end CLI on Windows x86-64, Linux x86-64, Linux AArch64, macOS ARM64, and macOS x86-64 | CI |

## 2. Built-in test suite

### 2.1 Test discovery

Tests are POUs marked with `{stc:test}`:

```st
{stc:test}
FUNCTION AddWorks : BOOL
VAR
  r : DINT;
END_VAR
  r := Add(2, 3);
  STC_ASSERT(r = 5, "2 + 3 should be 5");
  AddWorks := TRUE;
END_FUNCTION
```

```st
{stc:test {"cycles": 25}}
PROGRAM TimerRuns
VAR
  t : TON;
  done : BOOL;
END_VAR
  t(IN := NOT done, PT := T#10ms);
  done := t.Q;
  STC_ASSERT(done, "timer should complete");
END_PROGRAM
```

Rules:

- `{stc:test}` is valid on `FUNCTION`, `FUNCTION_BLOCK`, and `PROGRAM`.
- A test `FUNCTION` must have no inputs and return `BOOL`. It is called once with a fresh runtime.
  It passes if it returns `TRUE` and no assertion failed.
- A test `FUNCTION_BLOCK` is instantiated once, its body is run for `cycles` scans (default 1),
  and it passes if the body does not trap, no assertion failed, and the optional output
  `PASSED : BOOL` is `TRUE` (if declared).
- A test `PROGRAM` is configured as the selected program, run for `cycles` scans, and checked for
  traps/assertions. Program tests are integration tests; they may inspect globals through
  assertions.
- `{stc:test {"cycles": N}}` overrides the default cycle count; `[[test.case]]` in `stc.toml` can
  also override by POU name. The JSON payload may also carry `timeout` and `expect-trap`.
  A conflict between the pragma and the manifest is `STC-E-PROJECT-008`.
- Test POU names must be unique within the package being tested; a duplicate is
  `STC-E-TEST-002`. A malformed test signature (function inputs/return, FB/program shape, or a
  `PASSED` output that is not `BOOL`) is `STC-E-TEST-003`. A source that is both a project source
  and a test source, or a test source outside the project, is `STC-E-TEST-004`.
- Tests may live in the current package or in a separate test project that lists the code under
  test in `[dependencies]`. `stc test` compiles the dependencies but discovers and runs only test
  POUs in the current package.
- Tests are compiled into test-only artifacts; v1 builds one artifact per test (§2.5). Project
  `main`/executable code is not linked into a test artifact unless the test body needs it.
- `stc build` (debug or release) does not load `[test].sources` and excludes `{stc:test}` POUs
  from semantic analysis/codegen. Normal source files are still parsed; syntax errors in a normal
  file are reported even if the file also contains test units. `stc test` includes test sources
  and units and enables the assert prelude. Release builds additionally guarantee no assert calls
  are emitted.

### 2.2 Assertions

```st
FUNCTION STC_ASSERT : BOOL
VAR_INPUT
  condition : BOOL;
  message : STRING;   (* optional in a future overload *)
END_VAR
END_FUNCTION
```

- `STC_ASSERT(condition, message)` records a failure with the call site's source span and message.
  The ABI `assert` service carries only the condition, code, and span ID, so the driver records
  each call site's message in a span-keyed sidecar next to the test artifact; a string literal
  supplies its value and any other string expression contributes its source text.
- Assertions do not abort the test by default; the runner collects all failures.
- `STC_ASSERT` is **test-only**. It resolves only in test-only units: POUs marked `{stc:test}` and
  sources listed in `[test].sources`.
- Production builds (debug and release) exclude test-only units and their asserts before
  semantic analysis/codegen. A production POU using `STC_ASSERT` is `STC-E-ASSERT-001`; a
  production POU referencing a test-only POU is `STC-E-TEST-001`. `STC_ASSERT` in a context that
  is neither a test-only unit nor a production POU body, or with an invalid argument form, is
  `STC-E-ASSERT-002`.
- Release artifacts contain no test POUs and no `stc_rt_assert` calls.
- Equality helpers (`STC_ASSERT_EQ`) are future conveniences; comparison expressions are enough
  for v1.
- A test that traps (overflow, bounds, null) fails with the trap code and span.

### 2.3 Runner behavior

- Each test runs in a separate process with its own test artifact. The runner does not select a
  test inside a shared binary; the artifact is built for one test (§2.5).
- A fresh host and module are initialized per test; globals/persistent roots do not leak between
  tests. Tests that exercise online change explicitly opt into a shared long-lived host.
- Default timeout: 5 s; per-test override via `[[test.case]] timeout`.
- Mock clock starts at `[test].mock-clock` (`0ns` by default). Time is latched once at the start
  of each `stc_module_cycle`; two timers in the same scan see the same value. Tests schedule the
  next cycle's time through the test prelude:

  ```st
  STC_CLOCK_ADVANCE(T#10ms);
  ```

  It lowers to host ABI 2.2 service ID 12, `set_cycle_time_ns(int64_t)`, as
  `set(cycle_now_ns() + duration)`; it sets the next cycle's latched time and does not change the
  time already latched in the current scan (D-157).
- Default I/O backend is memory; tests set input bytes with `STC_IO_SET_INPUT(offset, value)`
  and read outputs with `STC_IO_GET_OUTPUT(offset)`, both lowered through the existing I/O
  services. Offsets are byte offsets into the input/output image; values are `DINT` low bytes.
- A test may declare expected traps via `[[test.case]] expect-trap = "STC_TRAP_DIV_ZERO"` (or the
  `{stc:test}` payload); the runner passes if the test host reports that trap code and fails on
  any other trap or on a timeout.
- Assertions use the existing ABI 2 `assert` service; the test host records the failure and
  continues instead of trapping.
- Output: human-readable by default, with one line per test and failure details;
  `--message-format json` emits the stable shape in
  [CLI and Manifest](CLI-and-Manifest.md) §1.6 (`name`, `status`, `duration_ms`, `failures`,
  `trap`).

### 2.4 Filters and options

```sh
stc test                     # all tests
stc test Timer               # substring filter on POU name
stc test --exact TimerBlink  # complete-name match (case-insensitive)
stc test --list              # list discovered tests
stc test --list --message-format json  # name, package, file, line, column
stc test --no-run            # build the test artifacts only
stc test -- --nocapture      # pass through runtime output
# tests run sequentially in v1; no --test-threads
stc test --timeout 2s        # override the default
```

Without `--exact`, each positional filter selects every test whose name contains it
(ASCII case-insensitive). With `--exact`, a filter selects only a test whose complete name
matches (ASCII case-insensitive), so an editor can run one `{stc:test}` POU without also running
another test whose name merely contains it. The JSON list shape is the stable additive shape in
[CLI and Manifest](CLI-and-Manifest.md) §1.6; `line` and `column` are the 1-based start of the test
declaration.

### 2.5 Test build mode

M6 phase 0 fixes the per-test build interface (D-157). `stc test` builds one test artifact per
test case; the artifact is a normal ABI 2 module/manifest pair plus a test host, not the product
`exe` and not a shared test registry.

- **Body.** A function test gets a synthetic wrapper program that calls the function once and
  asserts its `BOOL` result. An FB test gets a wrapper that instantiates the FB and calls it once
  per scan; the test host reads the optional `PASSED : BOOL` output through its GOT leaf root
  instead of source access. A program test uses the program itself.
- **Synthetic configuration.** Each artifact has one synthetic configuration `STC_TEST`, resource
  `STC_TEST_RES`, task `STC_TEST_TASK`, processor `STC_TEST_CPU`, instance `STC_TEST_INSTANCE`,
  and wrapper `STC_TEST_WRAPPER`. The lexer rejects leading/trailing double underscores, so these
  lexable single-underscore spellings replace the phase-0 `__STC_TEST__` sketch. The task has no
  interval, priority, or `SINGLE`; the test host sets its guard before each cycle, exactly as the
  scheduler would. The synthetic names are reserved and are not visible to user code.
- **Build policy.** Test builds are always cold-layout: they do not read or write the runtime's
  active manifest store, do not use online change, do not load or save retained state, and are
  excluded from `[build].emit`. Dependencies compile as production packages; only the current package's
  test POUs are discovered and run.
- **Runtime settings.** The I/O backend is `memory` unless `[test].io` overrides it; the mock
  clock starts at `[test].mock-clock`; the host uses the existing I/O services, the existing
  assert service (ID 11) with a recording sink, and the appended test-clock service (ID 12).
- **Result protocol.** The test host prints exactly one result line to stdout:

  ```json
  {"kind":"stc-test-result","name":"TimerBlink","status":"pass","assertions":[],"trap":null,"cycles":25}
  ```

  `status` is `pass`, `fail`, or `trap`; `assertions` carries failures with
  `message`/`file`/`line`/`column`; `trap` names the trap when the module trapped. The runner
  adds `duration_ms`, maps a killed process to `timeout`, and emits the public JSON shape in
  [CLI and Manifest](CLI-and-Manifest.md) §1.6. Test-body output is captured unless
  `-- --nocapture`, so the result line stays parseable; a missing or malformed result line fails
  the test as an internal test-host error.
- **Isolation and ordering.** Each test runs in its own process, sequentially in v1. Discovery
  order is package order then test name; artifact file names derive deterministically from the
  package and test name.
- **Exclusion and diagnostics.** Production builds parse `[test].sources` only for syntax errors
  and exclude `{stc:test}` POUs before analysis/codegen. `STC_ASSERT` in production is
  `STC-E-ASSERT-001`; a reference to a test-only POU is `STC-E-TEST-001`; invalid test
  signatures, duplicates, and source conflicts use `STC-E-TEST-002/003/004`.
- **Per-test debugging.** A discovered test can be launched under the debug adapter by name
  through the DAP `test` launch field (IDE Integration §4.1). This is the one test build that is
  not hook-free: it is compiled with `test_debug=true` and therefore imports checkpoint service
  13 at host minor 2.3, carries `debug.hooks=true` with a non-empty checkpoint table and the
  stopped-frame sidecar, while retaining the ABI 2.2 test-clock service 12. The artifact is
  written under `<artifact root>/debug/<artifact>` (default
  `target/stc/test/debug/<artifact>`), so the ordinary `stc test` artifact at
  `target/stc/test/<artifact>` is neither reused nor overwritten. The test host publishes its
  debug endpoint and then waits for a start gate that the adapter writes after applying
  breakpoints and receiving `configurationDone`; this makes a single-cycle test stop at its
  breakpoint instead of racing the adapter. While gated, the host still services the debug
  command queue, so breakpoint binding and function-name resolution complete before the first
  cycle. The adapter includes the root package's `[test].sources` in the source table, hides the
  synthetic `STC_TEST_WRAPPER` frames, and the test host still prints its one result line and
  exits, ending the session. A plain `stc test` build remains hook-free at ABI 2.2 and unchanged.
- **Contract boundary.** No manifest/descriptor/state format changes; the only ABI addition for
  ordinary test builds is service ID 12. Test artifacts never participate in a baseline or a swap,
  so they cannot affect production identity or retained state. Per-test debugging adds no
  debug-protocol operation or artifact format: it reuses service 13, the existing frame sidecar,
  and a start-gate file.

### 2.6 Coverage

`stc test` can report statement coverage for the ST code under test (WL-10; D-214 records the two
warning codes). Coverage records which executable statements the test suite executed, attributed
to ST source file, line, and column, aggregated across the suite and available per test. It is
test tooling: coverage is not a correctness claim and does not gate a build. Coverage of the ST
program under test is separate from the Rust line coverage reported by the CI `coverage` job for
the compiler itself (WL-2) and from the rule-level traceability check in §7.

**Sites.**

- A site is one distinct executable statement span lowered into a test artifact from a non-test
  definition in a production source file of any package in the test build (root and dependencies).
  Executable kinds are `StmtKindHir` other than `Empty` with a non-empty span. The lowerer keys
  sites by span, so a repeated span reuses one counter.
- A site is covered when its counter is nonzero; hit counts accumulate per test and across tests.
  The canonical site universe is the union of every selected test artifact's site table, including
  tests whose coverage data is missing or that timed out.
- The reported location is the span start: a 1-based line and a 1-based column counted in Unicode
  scalar values (STC-LEX-005).

**Instrumentation.**

- Test builds emit one module-owned, zero-initialized, 8-byte-aligned `[N x i64]` global named
  `stc_coverage_counters`, exported as `dso_local dllexport`, when at least one site exists. Each
  site increments its cell before the statement executes. The increment cannot trap, allocate, or
  change an ST-visible value; a statement that traps still records entry.
- The test host reads the array through the existing module export lookup after the scan loop and
  before shutdown. The counter symbol is an internal, test-build-only export and is not part of
  the deployable module ABI.
- Codegen rejects coverage outside a test build. Production builds emit no counter global, site
  table, or report, and no host ABI service, ABI version, GOT cell, descriptor field, metadata
  key, or manifest field changes.

**Collection.**

- Each test runs in its own process. The test host writes one raw sidecar, `<artifact>.coverage`,
  in the internal `stc-coverage-raw/1` format: a first line `stc-coverage-raw/1 <site-count>`, then
  one `id count` line per nonzero counter in ascending ID order. The driver reads it after the
  process exits.
- The host validates the declared site count (cap 1,000,000). A missing export, invalid count, or
  sidecar write failure writes no usable data and changes only the coverage aggregate. The raw
  sidecar is an internal protocol between the generated host and the driver; only
  `coverage.json`, `lcov.info`, and the human summary are stable interfaces.
- Missing, malformed, or site-table-inconsistent data is `STC-W-COVERAGE-001`; the test is
  excluded from the aggregate and the test result is unchanged. A timed-out test is killed before
  the sidecar is written and is reported as having no data. Failed and trapped tests contribute
  what they executed; an expected-trap test that passes contributes up to the trap.
- Collection never changes the result line, stdout shape, recorded failures, test status, or exit
  code.

**Aggregation.**

- Artifact-local counters map to canonical sites by `(report path, start byte, end byte, kind)`;
  identical keys across artifacts merge. Canonical sites are sorted by `(report path, start byte,
  end byte)`. Aggregate hit counts are saturating sums; a site is covered when its aggregate count
  is greater than zero.
- Per-test detail is the ascending set of canonical site indices the test covered; per-test hit
  counts are not published. A site whose report path cannot be resolved is omitted with
  `STC-W-COVERAGE-002`, and the rest of the report is still produced.

**Exclusions.**

| Source region | Measured | Reason |
| --- | --- | --- |
| Production sources in the root and dependency packages | Yes | Code under test |
| `[test].sources` | No | Test code |
| `{stc:test}` POUs and members of test-only definitions | No | Test code |
| Synthetic test wrapper (`STC_TEST_WRAPPER`, virtual file) | No | Generated harness |
| Prelude, synthetic, and compiler-generated definitions | No | Not user code |
| Synthesized standard function-block bodies | No | No ST source; emitted directly |
| Declarations and initializer expressions | No | Not executable statements |
| `Empty` statements and zero-length spans | No | No source location |
| Unlinked production `PROGRAM` bodies | No | Not in the test artifact |
| Shutdown-time execution | No | Collection ends before `host.shutdown()` |

Statements in a production file that belong to a `{stc:test}` definition are excluded through the
definition's test-only flag, not by file; methods of test-only POUs and types are excluded through
the owner chain.

**Reports.**

- Coverage writes `coverage.json` (`stc-coverage/1`) and `lcov.info` (LCOV) under
  `target/stc/coverage/` by default, or `--coverage-out <dir>`, and prints a human summary after
  the test summary in human mode. In JSON mode the summary is suppressed on stdout and the two
  file paths are logged to stderr; `-q` suppresses the human summary. The files are still written
  in both cases.
- Statement coverage is primary: covered sites / total sites. Line coverage is the documented
  projection for LCOV and editors: a line is covered when any site starting on it executed, and
  LCOV `DA` sums the hit counts of sites starting on that line. Both metrics appear in the JSON
  report and the human summary.
- `percent` and `line_percent` are `null` in the JSON report when the denominator is zero;
  otherwise they are half-up rounded to one decimal using integer arithmetic. The human summary
  renders a zero-site run as `coverage: no sites`.
- The report is produced regardless of test outcomes. If any test artifact fails to build, the
  command returns the build error and writes no report. If no test is discovered or the filters
  select none, no report is written. The report directory is created if missing, and the two
  files are overwritten. The report directory is independent of `--out-dir`.

**Enablement.**

- `[test] coverage = true` enables coverage as the project default; absent or false leaves it off.
  `--coverage` forces it on and `--no-coverage` forces it off; the CLI overrides the manifest in
  either direction, and the two flags together are a usage error.
- `--list` ignores the manifest default and never collects coverage; an explicit `--coverage` or
  `--coverage-out` with `--list` is a usage error. `--coverage-out` also requires effective
  coverage. `--no-run` builds instrumented artifacts but writes no report.
- `stc clean` and `stc clean --test` remove the default coverage directory as part of the test
  tree. A custom `--coverage-out` directory, like a custom `--out-dir`, is outside the default tree
  and is not removed.

**Determinism.**

- Identical sources, tests, filters, and options produce byte-identical reports on every supported
  host. Reports contain no timings, durations, build IDs, absolute paths, host names, or other
  host data.
- Files and sites are canonically ordered; tests stay in run order. Paths are package-relative
  with forward slashes. Root files use the package-relative path, and dependency files use
  `<package>/<relative>`. Site attribution is span-based, so line endings and host path spelling do
  not affect it. Site IDs are artifact-local and never appear in reports.

**Limitations.**

- Statement coverage only; there is no branch, condition, or MC/DC coverage.
- Test timeouts are wall-clock and include instrumentation overhead. A test near its timeout may
  need a larger `--timeout` under coverage; outcomes otherwise do not change.
- A timed-out, crashed, or failed-to-load test contributes no coverage data. Failed tests do
  contribute coverage for what they executed, and expected-trap tests that pass contribute up to
  the trap.
- Production `PROGRAM` bodies that the test artifact does not link are outside the measured
  universe. A statement after an unconditional transfer, or one removed by the optimizer, stays in
  the universe with a zero count.
- There is no fail-under threshold, coverage gate, or HTML report. Coverage is not correctness
  evidence and is not the rule-level traceability check in §7.

**Evidence.** `examples/coverage/` is the executable example: two contributing tests cover 3 of 5
statements and lines (60.0%), one production function is never called, and a `{stc:test}` helper in
a production file runs but contributes no sites. Committed golden reports are in
`crates/stc-driver/tests/coverage/expected/` (`coverage.json`, `lcov.info`, and
`coverage.stdout`) and are regenerated with `STC_UPDATE_SNAPSHOTS=1`;
`crates/stc-driver/tests/coverage_evidence.rs` covers determinism and host-data absence, result
equivalence, production isolation, test-code exclusions, dependency labels, and optimized builds.
The warning codes are `STC-W-COVERAGE-001/002` ([Conformance Profile](../01-Conformance-Profile.md)
§10; D-214).

## 3. Compiler tests

### 3.1 Snapshot tests

- Lexer: token/trivia stream for each corpus file.
- Parser: compact CST dump and typed AST dump.
- HIR: resolved names, types, and explicit casts.
- Diagnostics: code, message, primary span, labels, notes, suggestions.
- IR: normalized `.ll` files.

Use `insta` (or an equivalent snapshot tool) with `cargo insta review`. Snapshots are committed.
Normalization removes absolute paths, temporary names beyond the documented numbering, and
target-specific datalayout lines.

M1 and M2 use an equivalent hand-rolled harness: `STC_UPDATE_SNAPSHOTS=1` regenerates committed
snapshots, matching the lexer's workflow. The parser corpus is `crates/stc-parser/tests/corpus`
and its snapshots are `crates/stc-parser/tests/snapshots`; a traceability test maps every
Grammar §2–§10 production and every `STC-GRAM-*`/`STC-E-GRAM-*` code to named positive and
negative tests. `tests/ui` and `xtask` are implemented (M6), and the UI harness uses the same
annotation/`STC_UPDATE_SNAPSHOTS=1` workflow.

### 3.2 UI tests

`tests/ui/*.st` with expected `.stderr` files:

- one file per diagnostic scenario, or multiple errors in one file,
- expected output uses the human diagnostic format,
- `//~ ERROR STC-E-...` annotations mark the expected line and code (rustc-style),
- the harness fails on unexpected diagnostics, missing diagnostics, or changed spans.

### 3.3 Property tests

- Lexer/parser: arbitrary source text never panics; token/trivia spans cover the input exactly;
  CST round-trip holds.
- Numeric parsing: decimal/real/based/underscore forms round-trip to values and back where
  defined.
- Name normalization: `ABC`, `abc`, `aBc` resolve identically.
- Constant folding: the folded value equals the runtime value for a sampled domain.
- IR: emitting the same HIR twice yields identical bytes.

### 3.4 Fuzzing

Targets:

- `fuzz_lexer`: arbitrary bytes -> token stream; no panic/hang.
- `fuzz_parser`: arbitrary bytes -> CST; no panic/hang; depth limit respected.
- `fuzz_analyzer`: valid-ish token streams -> diagnostics; no panic.
- `fuzz_codegen`: clean parse/analysis -> IR/metadata/GOT model; deterministic, bounded, no panic.
- `fuzz_manifest`: arbitrary TOML -> manifest errors, no panic.
- `fuzz_got_manifest`: arbitrary JSON/binary manifest bytes -> validated records or errors, no
  panic, bounded allocation; no module execution.
- `fuzz_module_descriptor`: arbitrary descriptor/metadata bytes -> accepted/rejected cleanly, no
  panic; no native loading in the fuzz target.

`fuzz_manifest` targets the M6 `stc.toml`/lockfile parser. The other six targets are
implemented. `fuzz_got_manifest` and `fuzz_module_descriptor` validate artifact bytes only; they
never map, load, or execute native module code. Committed seeds under `fuzz/seeds/` provide a
compiler-produced class/interface manifest and descriptor blob plus decodable malformed
TYPEINFO, VTABLE, and interface-map variants, and CI copies them into both artifact corpora.
Use `cargo-fuzz` with a bounded input size and a
time limit. CI runs each target for 60 s with `-max_len=1048576`; run a longer campaign
locally/nightly.

## 4. Conformance corpus

`tests/conformance/<area>/<case>.st` plus a small expectation file:

```toml
# case.meta.toml
profile = "stc-2013-oop-utf8-v1"
kind = "compile-pass"        # compile-pass | compile-fail | run-pass | run-fail | trap
expected_exit = 0
expected_stdout = "..."
expected_trap = "STC_TRAP_OVERFLOW"
cycles = 1
rules = ["STC-GRAM-003"]
```

Areas:

- lexical (comments, literals, escapes, UTF-8),
- types (all elementary types, subranges, enums, static arrays, conformant `ARRAY [*]` parameters,
  structs, references),
- conversions and overloads,
- statements/control flow,
- expression precedence (Annex A comparison split, `**`, unary, short-circuit),
- syntax modes (strict semicolons by default; `--relaxed` accepted/rejected cases),
- functions/FBs/programs,
- OOP (inheritance, interfaces, override, access, THIS/SUPER, assignment attempt),
- namespaces/USING,
- configuration/tasks,
- I/O (`AT`, process image, pragma hints, project bindings, unbound defaults),
- retained state (warm/cold restart, layout changes, corruption, atomic save),
- strings (STRING/WSTRING/USTRING),
- the UTF-8 extension (lexing, length, indexing, conversions, supplementary scalars),
- standard functions/FBs,
- project (manifest, lockfile, local dependencies, project CLI),
- traps and diagnostics.

Every implemented rule ID must map to at least one case. A generated traceability report lists
missing mappings and fails CI if a rule is marked implemented without a test.

### 4.1 Online-change and manifest suite

`crates/stc-runtime/tests` and `crates/stc-driver/tests` exercise the host/module lifecycle on
all five native hosts:

- cold install, code-only online change, field add/remove/reorder, tracked rename/move;
- untracked rename/removal diagnosis and explicit allow/cold paths;
- incompatible type/layout/string/array/`OVERLAP` changes: reject or explicit reset;
- missing, invalid, unpaired, and stale manifests: cold download, no merge/rebase;
- prepare failure, trap in the rollback window, and unload after grace;
- preserved FB/class/interface state and descriptor shape checks;
- preserved interface values and class handles across a real module warm swap: stable TYPEINFO,
  VTABLE, record, handle, and per-pair vtable addresses, activation-patched pair entries, and
  dispatch to the new method cells;
- fresh object records, handles, leaf roots, and TYPEINFO descriptors initialized once at
  prepare and released on rollback while preserved records keep their address and state;
- vtable-shape changes rejected against an active baseline, with the runtime registry as the
  load-time defense;
- direct-variable preservation/remap and I/O reconfiguration;
- O(1) switch latency (measured by the ignored `switch_latency` test), bounded maintenance
  jitter, service-reader pinning, and unload safety;
- double-build byte equality for module, metadata, and manifest;
- canonical JSON/binary round-trip, digest pairing, slot/table ordering, and descriptor/manifest
  equality per [GOT Artifacts and Schemas](GOT-Artifacts.md) §7–§12;
- manifest export/download and a second build consuming the active baseline;
- cold start, warm restart, online attach, and cold download state behavior.

The suite treats a corrupt or hostile manifest as a parser test, not as a reason to execute
arbitrary module code.

### 4.2 Debug and monitoring suite

`cargo xtask test --suite debug` runs the debug suite: the twelve integration targets that
cover typed reads/writes/forces/watches, removed-field rejection across a swap, breakpoint
binding/unbinding, step/continue, call-stack and optimized-out reporting, DWARF/CodeView
inspection, the opt-in stop/idle session bound (pause expiry, state clearing, and resume with a
fresh deadline), force teardown, session authentication/audit, and the rule that every online swap
ends the debug session. Debug/release tests assert that release artifacts contain no debug hooks and
have distinct build IDs/manifests. The target mapping is:

| Package | Test targets |
| --- | --- |
| `stc-runtime` | `debug_access`, `debug_write`, `debug_stop`, `debug_view`, `debug_protocol` |
| `stc-driver` | `debug_cli`, `debug_release`, `frames` |
| `stc-codegen` | `debug_info`, `checkpoints`, `frames` |
| `stc-got` | `metadata_v2` |

The `debug` CI job runs that suite on `windows-2025`, `ubuntu-24.04`, and `ubuntu-24.04-arm`
with `STC_REQUIRE_CLANG=1`; it preflights the platform inspection tools (`llvm-readobj` on
Windows, `readelf` on Linux) so a missing tool fails the job instead of skipping an assertion.
The macOS workspace jobs run the same debug and frame targets and preflight `llvm-dwarfdump`,
so a missing Mach-O reader also fails the job instead of silently omitting the sidecar.
Debug-disabled overhead is measured by the ignored
`crates/stc-driver/tests/debug_overhead.rs` test (`cargo test -p stc-driver --test debug_overhead
-- --ignored --nocapture`), which compares release, hook-free debug, and hook-bearing debug builds
through the real build pipeline and records ns/cycle; the opt-in `Debug overhead` workflow runs
the same measurement on `windows-2025`, `ubuntu-24.04`, and `ubuntu-24.04-arm`. The measured
numbers are recorded in
[Performance](../Verification/Performance.md) and the M7 record, and are not a CI timing gate.

The debug suite also covers the externally fixed contracts of D-173–D-179:

- protocol framing, version negotiation, request IDs, error objects, size limits, timeouts, rate
  limits, and unknown-key rejection against `stc-debug/1`;
- token authentication, the four scopes (`observe`, `control`, `write`, `force`), protected-data
  auditing, fail-closed behavior when the audit log is unavailable, and the absence of any raw
  memory operation;
- one-session enforcement, stop output hold, disconnect/timeout/reconnect behavior, and
  teardown on swap;
- checkpoint-table encoding, dense IDs, source-span binding, service ID 13 at ABI minor 3, the
  entry-flag/required-feature agreement, release/test hook-free builds, and
  `STC-E-MODULE-002` on mismatch;
- default debug vs `--release` out-dirs, build-ID/manifest distinctness, deterministic
  DWARF/CodeView paths/order (no timestamps), sidecar naming, and `STC-E-PROJECT-010` for
  conflicting debug settings;
- traceability status for the `STC-*-DEBUG-*` family: every implemented debug rule has test
  evidence, and the allowlist no longer carries any debug ID.

## 5. Lean verification

### 5.1 Scope

"Proofs for exact functions" means:

- integer arithmetic (add/sub/mul/div/mod, checked overflow),
- bitwise and/or/xor/not, shifts, rotates,
- conversions between integer/bit types,
- comparisons, selection (`SEL`, `MIN`, `MAX`, `LIMIT`, `MUX`),
- boolean operations,
- exact string character-count and UTF-8 byte-length operations where the semantics are discrete.

Floating-point transcendentals, platform libm behavior, and NaN/infinity edge cases are **not**
proved; they are tested against high-precision reference vectors with documented tolerances.

Application proofs use the [selective emitter](CLI-and-Manifest.md#selective-lean-emission-d-294-d-295-d-297).
The Lean CI job checks the [scaler](../../examples/verification/scaling/README.md)
and the [sensor library](../../examples/verification/sensor/README.md) first
against their mathematical specifications, then with optional reference HIR.
The sensor checks change a helper, verify that its caller observes the edit,
inspect the width of checked LLVM products and compare concrete results and
traps against compiled scans. Agreement covers the generated definitions and
reference interpreter. The compiled comparisons cover the tested inputs.

The [motion checks](../../examples/verification/motion/README.md) prove
bounded return, exact timeout, command exclusion and reversal properties
over repeated calls. Optional agreement relates the generated step to a
scalar HIR program on valid states. The interpreter sees an explicit list
of slots for a single instance. [Trace induction](../../lean/Stc/Trace.lean)
lifts this relation through successive calls. CI also exercises compiled
instances, including a delayed alarm and a missing interlock. It checks the
dispenser before its first call and through depletion, and verifies that a
partial record initializer overrides only the named member.

The [watchdog checks](../../examples/verification/watchdog/README.md)
relate independent sequence and streak histories to two instances. The
optional HIR representation expands each body at its call site and assigns
disjoint slots to each instance. The proof checks startup, ordered input
writes, both transitions and both output copies for arbitrary finite
histories of representable samples. The native witnesses include a
duplicate-message mutation and two competing argument traps.

### 5.2 Lean project

```text
lean/
  lakefile.lean
  lean-toolchain          # pinned to Lean 4.35.0
  Stc/
    Exact/
      Int.lean            # signed/unsigned widths, overflow, div/mod
      Bits.lean           # bitwise, shifts, rotates
      Conv.lean           # conversions
      Select.lean         # SEL/MIN/MAX/LIMIT/MUX
      Bool.lean
      Strings.lean        # exact character-count/UTF-8-byte-length operations
    Vectors/
      Gen.lean            # executable vector generator
  VectorCli.lean          # lake exe vectors
```

- No Mathlib dependency in v1; core Lean + `BitVec`/`bv_decide`/`omega` as available in 4.35.
- Each exact function has:
  1. a Lean model with a named predicate/function,
  2. theorems for the properties that matter (range, sign, overflow, round-trip),
  3. a `#eval`-generated vector set for implementation tests.
- CI runs `lake build` and fails on sorry/admit (configurable; v1 requires no `sorry` in the
  exact modules).
- `lake exe vectors` writes `tests/vectors/exact/*.json`, which is committed and consumed by Rust
  tests. The generator is deterministic and versioned.
- The proof/implementation boundary is explicit and resolved by A-006: proofs are about the Lean
  model; Rust tests validate the implementation against the model's vectors. A future refinement
  proof (Rust->Lean via Aeneas/Charon, or Lean->C extraction) is out of v1 scope.

### 5.3 Vector format

```json
{
  "function": "ADD",
  "version": 1,
  "model_version": 1,
  "generator": "0x75d79f07d61818dc",
  "cases": [
    { "a": 127, "b": 1, "result": "overflow", "type": "SINT" },
    { "a": -7, "b": 3, "result": -4, "type": "SINT" }
  ]
}
```

- One file per operation groups the operation across its IEC type instantiations; every case
  carries a `type` field. The conversion file carries the full 16-by-16 ordered `X_TO_Y` matrix
  over BOOL, the integer types, the bit strings, and CHAR/WCHAR/UCHAR, with `from`/`to`/`value`
  case fields.
- Values are decimal strings for widths > 64 bits, integers otherwise.
- Every vector file records the format version, the Lean model version, and an FNV-1a 64 digest
  of the canonical case text (`generator`); the 30 committed files under `tests/vectors/exact/`
  are regenerated by `lake exe vectors`.
- Rust tests fail if a vector is missing for an implemented exact function or type pairing.

## 6. CI

### 6.1 Jobs

| Job | Runs |
| --- | --- |
| `fmt` | `cargo fmt --all --check` |
| `clippy` | `cargo clippy --workspace --all-targets --locked -- -D warnings` |
| `test` | `cargo test --workspace --locked` on Windows x64, Ubuntu 24.04 x64, Ubuntu 24.04 ARM64, macOS 15 ARM64, and macOS 15 x86-64, all native hosts |
| `coverage` | `cargo llvm-cov --workspace --locked` on Ubuntu x64; job summary, LCOV/JSON/HTML artifacts, and the `badges`-branch badge on `main` |
| `ui` | diagnostic snapshots on Windows x64, Ubuntu x64, and Ubuntu ARM64 |
| `conformance` | conformance corpus on Windows x64, Ubuntu x64, and Ubuntu ARM64 |
| `execution` | compile/run tests on Windows x64, Ubuntu x64, and Ubuntu ARM64 |
| `projects` | end-to-end project and online workflow plus `manifest_hardening` and `examples` on Windows x64, Ubuntu x64, and Ubuntu ARM64 |
| `online` | hot-swap/manifest/cold-download suite on Windows x64, Ubuntu x64, and Ubuntu ARM64 |
| `package` | `cargo xtask package --locked`, host-triple and `debug_contract` metadata checks, checksum verification, and the unpacked `new/check/build/build --release/build --emit=lib/run/test/clean/rebuild` exercise on Windows x64, Ubuntu x64, Ubuntu ARM64, macOS 15 ARM64, and macOS 15 x86-64; uploads the package |
| `traceability` | `cargo xtask traceability --check` and `cargo xtask host-audit --check` on Ubuntu x64 |
| `debug` | `cargo xtask test --suite debug` on Windows x64, Ubuntu x64, and Ubuntu ARM64: typed access/write/watch, stop/step/stack, protocol/auth/audit, CLI/swap, release hook absence, frame sidecars, checkpoints, and DWARF/CodeView inspection; preflights the platform inspection tools under `STC_REQUIRE_CLANG=1`. The macOS workspace jobs run the same targets and preflight `llvm-dwarfdump` |
| `lean` | `lake build` + vector check |
| `fuzz-smoke` | 60 s per target |
| `cross-target` | `cargo xtask test --suite cross-target` on Windows x64, Ubuntu x64, and Ubuntu ARM64: nine-triple IR/object matrix, header checks, and exe/lib rejection; also assembles the checked-in AArch64 smoke module |
| `docs` | required-document, spec link, and profile checks; Markdown lint |

The workflow is `.github/workflows/ci.yml`; the documentation checks are implemented in
`tools/ci/check_docs.py`. The `docs` job runs from M0. Jobs that need the Rust workspace, suite
harnesses, Lean project, fuzz targets, or cross-target IR fixtures stay skipped until those inputs
exist, so the skeleton never reports a pass for a job that did not run. The `online` job runs the
GOT identity, descriptor/manifest projection, host lifecycle, online-change CLI, and
launcher/embedding artifact suites; the `projects` job runs `new/check/build/run/test/fmt/clean`
and the rename/download/diff/watch workflow; the `traceability` job checks every implemented rule
has test evidence and runs `cargo xtask host-audit --check`, which fails when host-specific code
appears outside the documented platform layer and allowlist. The `coverage` job runs the
workspace tests under LLVM instrumentation, reports
totals and the lowest-coverage files, uploads the LCOV/JSON/HTML reports, and publishes the README
coverage badge to the `badges` branch on `main`; it is reporting-only, and the `test` job remains
the pass/fail gate.
Line coverage is a reporting metric; rule coverage remains the semantic traceability check in §7.
The M6 UI, conformance, execution, projects, traceability, Lean, and fuzz-smoke
jobs are active on the documented matrix. The `debug` job runs the debug suite on Windows x64
and both Linux architectures and, on a manual `workflow_dispatch`, also prints the informational
overhead measurement described in §4.2 on those hosts; it never gates on timing.

Host portability is verified natively, not by cross-compilation. The workspace test jobs run
`cargo test --workspace --locked` on all five native hosts. The separate UI, conformance,
execution, projects, online, debug, and cross-target jobs run on Windows and both Linux hosts;
their test binaries are also part of the macOS full-workspace run. The `package` job runs on all
five hosts, and the VS Code extension smoke runs on Linux and both macOS hosts.
`windows-2025`, `ubuntu-24.04`, `ubuntu-24.04-arm`, `macos-15`, and `macos-15-intel` are pinned
runner labels (D-205, D-250). The M8 phase-2 evidence run
[`40787801942`](https://github.com/r2k-in-the-vortex/stc/actions/runs/40787801942) (commit
`0805a51`) established the Linux x86-64 native baseline; phase-3 run
[`40790831659`](https://github.com/r2k-in-the-vortex/stc/actions/runs/40790831659) (commit
`07162f0`) added the native AArch64 suites; phase-4 run
[`40792824763`](https://github.com/r2k-in-the-vortex/stc/actions/runs/40792824763) (commit
`edd6fae`) added native AArch64 debug parity; and phase-7 run
[`40819548212`](https://github.com/r2k-in-the-vortex/stc/actions/runs/40819548212) (commit
`2aafbc5`) added the ARM64 package job. The final M8 sign-off run
[`40821738218`](https://github.com/r2k-in-the-vortex/stc/actions/runs/40821738218) (commit
`ba97c5a`) passed all 36 jobs.

Unix-only behaviour is asserted on Linux and macOS: state files are mode 0600 and a failed
replace keeps the previous target and removes the temporary file (`stc-runtime` state tests);
debug endpoint and audit files are mode 0600 in a mode-0700 socket directory (`debug_protocol`,
`control`); `dlopen`/`dlsym`/`dlclose` load and retire compiler-produced modules with
`RTLD_LOCAL` symbol scope (`host_lifecycle`), and a retired module disappears from
`/proc/self/maps` after the unload grace where `/proc` is available; the launcher exits 130 on
SIGINT and the test runner kills a timed-out child (`online_cli`, `test_cli`); the
service-priority unit test observes nice +10 in a spawned service thread; artifact names match
`stc`, `libstc_runtime.a`, `<name>.a`, and `<module>-<build>.so` on Unix,
`libstc_runtime.so`/`lib<name>.so` on Linux, and `libstc_runtime.dylib`/`lib<name>.dylib` on
macOS (`package`, `cli_project`, `module_cli`, `execution`); and metadata, the build
manifest, and the package record the host triple (`cli_project`, `module_cli`, and the `package`
job). AArch64 debug coverage on Linux and macOS includes the real service-13 trampoline,
`x29`/`x30` capture, `DW_OP_reg29` extraction, typed locals, breakpoints, stepping, and call
stacks. The host audit runs in the `traceability` job and fails on any host-specific line outside
`tools/ci/host-allowlist.txt` (D-201).

### 6.2 Matrix

- Primary: Windows x64, `x86_64-pc-windows-msvc`; the development host is Windows 11 and CI uses
  GitHub's `windows-2025` runner. Pinned clang/LLVM 23.1.4.
- Secondary, fully native: Ubuntu 24.04 (`ubuntu-24.04`), `x86_64-unknown-linux-gnu` — a full
  native host for the workspace and every suite: workspace tests, diagnostic snapshots,
  conformance corpus, execution tests, project workflow, end-to-end CLI, online-change and debug
  suites, cross-target smoke, traceability with the host audit, docs, and the release package.
  Linux x86-64 has been supported natively since M8 phase 2.
- Secondary, fully native: Ubuntu 24.04 ARM64 (`ubuntu-24.04-arm`), `aarch64-unknown-linux-gnu` —
  a full native host for the same workspace and suite set: workspace tests, diagnostic snapshots,
  conformance corpus, execution tests, project workflow, online-change suite, debug suite,
  cross-target smoke, and release package. The debug suite and package job joined in M8 phases 4
  and 7 respectively, so every suite now runs natively on ARM64.
- Secondary, fully native: macOS 15 ARM64 (`macos-15`), `aarch64-apple-darwin` — the full
  workspace suite, the release package, and the VS Code extension smoke. macOS is a supported
  native host from WL-14 (v3.0.0) at Windows parity for the Windows-available surface, excluding
  EtherCAT and PREEMPT_RT-style hard real time (D-250).
- Secondary, fully native: macOS 15 x86-64 (`macos-15-intel`), `x86_64-apple-darwin` — the same
  workspace, package, and extension-smoke coverage on Intel.
- Runner images are pinned (`windows-2025`, `ubuntu-24.04`, `ubuntu-24.04-arm`, `macos-15`,
  `macos-15-intel`); `-latest` labels are not used, so image migrations do not silently change the
  matrix.
- Host portability (D-042, D-200, D-250): the five pinned runners are the supported native hosts.
  A further `aarch64` cross-target object remains in the `cross-target` job; it is not a host
  support claim.
- Rust toolchain pinned in `rust-toolchain.toml`; Lean pinned in `lean/lean-toolchain`.
- CI builds with `--locked`; a changed lockfile without a manifest change fails the job.
- CI caches cargo and Lake builds; the clang version is printed in every job.

### 6.3 Failure policy

- Any error diagnostic, test failure, snapshot mismatch, Lean `sorry`, fuzz crash, or unsupported
  silent acceptance fails the job.
- Warnings are denied in CI (`-D warnings`), with documented allow-list exceptions.
- Flaky tests are quarantined and fixed; timeouts are not silently retried.

### 6.4 M8 host-portability verification

The M8 verification list is run natively on each M8 native host (`windows-2025`,
`ubuntu-24.04`, and `ubuntu-24.04-arm`); the same commands work locally on a native host:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
STC_REQUIRE_CLANG=1 cargo test --workspace --locked
cargo xtask test --suite debug --locked
cargo xtask test --suite projects --locked
cargo xtask test --suite cross-target --locked
cargo xtask traceability --check
cargo xtask host-audit --check
python tools/ci/check_docs.py
npx --yes markdownlint-cli2@0.24.0
cargo xtask package --locked --out dist
```

`cargo xtask host-audit --check` is the executable form of D-201: it scans workspace Rust
sources, reports every host-specific line (`path:line`), and fails when a line is not in
`tools/ci/host-allowlist.txt` or an allowlist entry is stale. The portable crates may name only
their single documented host module (`stc-codegen/src/host.rs`, `stc-manifest/src/host.rs`);
runtime and driver platform modules list every OS branch with a reason. Cross-target emission in
the `cross-target` suite remains IR/object-only and is not native-host evidence.

## 7. Traceability

- Every rule ID (`STC-*`) appears in at least one test name, test annotation, or conformance
  metadata.
- `cargo xtask traceability` scans `specification/**/*.md` and the tests/corpus and emits a
  report:
  - covered rules,
  - rules marked "not implemented",
  - rules with no test (CI failure if the rule is normative and implemented).
- Evidence is resolved in integration-test names and `STC-*` comments, unit-test sections, UI
  annotations, and conformance `rules` metadata, including shared `codes::CONSTANT` references.
  `tools/ci/traceability-allowlist.toml` records the explicit not-implemented rules.
- Coverage is semantic, not line-based: a rule is covered by a named test, not by hitting a line.

## 8. Manual and exploratory testing

- `examples/` projects are built and run in CI.
- A smoke script builds each example for `module`, `exe`, `lib`, and `ir`, then runs a finite
  cycle count and performs one online swap.
- Release candidates get a manual pass: fresh clone, toolchain install, `stc new`, build, test,
  run, JSON diagnostics, manifest download/rebuild, debug session, and cross-target object
  emission.

## 9. Open testing questions

None as of 2026-10-24. New testing questions are appended here or in
[Decisions](../Decisions.md).
