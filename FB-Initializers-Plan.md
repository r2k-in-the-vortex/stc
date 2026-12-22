# Function block declaration initializers

## Phase 0 — reproduce and approve

The owner approved the plan and Q1–Q4 on 2026-12-21 under
[Feature Development](workflows/FEATURE-DEVELOPMENT.md) §§2–4.
Branch `codex/fb-initializers` starts at local `WL-7` (`821c47c`), also the
base of `codex/hir-lean-plan`. Deliver the compiler fix independently.

**Goal.** Ensure each fresh FB instance sees its declared field values
before its first call. Preserve the distinction between instance lifetime
and call lifetime.

**Baseline.** Built the WL-7 debug compiler and runtime, compiled a one-cycle
ST program to LLVM IR and an executable, then inspected its snapshot.
The FB samples `VAR_OUTPUT Y : DINT := 17` and `VAR N : DINT := 14` before
adding 1 and 2 respectively. It overwrites a temporary initialized to 9.

| Observation | WL-7 | Required |
| --- | --- | --- |
| PROGRAM instance, first call | 0, 0 | 17, 14 |
| Same instance, second call | 1, 2 | 18, 16 |
| Global instance, first call | 0, 0 | 17, 14 |
| Function-local instance, sum at entry | 0 | 31 |
| Temporary on both calls | 9, 9 | 9, 9 |
| Direct PROGRAM scalar | 23 | 23 |

[Global and PROGRAM initialization](crates/stc-codegen/src/unit.rs#L1903)
skips declarations lacking an outer initializer. Inspect the separate
stack allocation path as well. Preserve the per-leaf storage and restore
contracts in D-032, D-102, D-131 and D-147.

### Approved owner decisions

1. **Scope.** Cover explicit field initializers accepted by the existing
   frontend for stored FB inputs, outputs and locals, including nested,
   inherited and array-contained FBs in global, PROGRAM and stack storage.
   Keep current initializer legality and diagnostics. Exclude unrelated
   standalone type-default changes, class construction, CTFE and new syntax.
2. **Precedence.** Use the first applicable value in descending priority
   from configuration override to instance initializer, field declaration
   and finally the existing type default.
   Resolve precedence per leaf. An explicit zero wins. Preserve existing
   expression evaluation rules. A supplied call input replaces its stored
   value. Never reapply instance defaults on an ordinary call.
3. **Lifetime.** Initialize fresh storage once, including each new stack
   instance. Preserve restored retained values and matching online-change
   roots. Initialize only new roots during online change. A changed default
   takes effect on fresh initialization. No ABI or migration policy change.
4. **Delivery.** Verify and push the standalone fix first. After green CI
   and the manual walkthrough, integrate the verified commits into
   `codex/hir-lean-plan` without waiting for a release merge. Remove only
   exclusions for defaults proven to agree with the executable. Keep the
   two branches independently reviewable. No PR or parent merge without
   owner approval.

**Exit and evidence.** The [D-131 amendment](specification/Decisions.md)
records the initialization contract. No owner questions remain open.
Phase 0 passed CI before implementation began.
Use the workflow's per-phase handoff, review, checks and CI gates. Report
new semantic questions before proceeding.

### Phase ledger

| Phase | Status | Acceptance date | Commit | CI |
| --- | --- | --- | --- | --- |
| 0 | Accepted | 2026-12-21 | `c0b307e` | [50918086127](https://github.com/r2k-in-the-vortex/stc/actions/runs/50918086127) |
| 1 | Accepted by automated gates | 2026-12-21 | `66135f0` | [50968567981](https://github.com/r2k-in-the-vortex/stc/actions/runs/50968567981) |
| 2 | Accepted by automated gates | 2026-12-21 | `2adc5ea` | [50974637254](https://github.com/r2k-in-the-vortex/stc/actions/runs/50974637254) |
| Lean branch | Walkthrough approved, integration authorized | — | — | — |

## Phase 1 — initialize fresh instances

**Goal and work.** Derive effective field initialization from typed HIR.
Use it for persistent and stack storage, including nested paths. Preserve
object records, independent instances and temporary initialization. Inspect
initializer metadata as well as generated stores.

**Exit and evidence.** Commit failing-then-passing compiled regressions
for the table, independent instances, nested and inherited fields, arrays,
explicit overrides where legal and input replacement. Check generated IR,
run affected compiler suites and demonstrate a passing full CI run.
No intermediate delivery may overwrite a preserved root.

### Phase 1 evidence

The compiler fix landed at `a08ab4e` on this branch. Full CI passed on
`66135f0` with all five startup regressions. The local compiler and semantic
analysis suites passed 335 tests. The focused coverage run exercised 211 of
220 changed production lines in the four compiler files (95.9%).

- The compiler selects the effective initializer for each storage leaf.
  The manifest and startup stores share that selection. Persistent writes
  stay inside the existing cold-start or new-root guard. Stack storage
  receives its own defaults after object records are wired.
- [Executable regressions](crates/stc-driver/tests/execution.rs) cover the
  baseline table, independent instances, inheritance, arrays, nested
  assignments, partial overrides, explicit zero and function results.
  Before the fix the first output and the omitted sibling both read zero.
  They now read 17 and 14 respectively. The test also checks the second
  invocation and a supplied input.
- [Metadata](crates/stc-codegen/tests/module_artifacts.rs) tracks only the
  effective value for each FB leaf. [IR checks](crates/stc-codegen/tests/place_lowering.rs)
  verify both stack and persistent range checks for USINT 128 in 0..200.
  The branch reuses the signedness correction from `hir-lean-plan`.
- The Windows sandbox denied access to a control pipe and five watch
  tests missed startup or deployment. On the host, the execution,
  online CLI and state I/O suites passed serially with unchanged timeouts.
  Phase 2 adds the dedicated lifecycle scenarios below.

## Phase 2 — verify restart and online change

**Goal and work.** Exercise cold start, warm restore and online changes with
mixed existing and new fields. Check changed initializer diagnostics and
metadata against actual values. Correct any discrepancies within scope.

**Exit and evidence.** Assert values before and after restart, a compatible
change and rollback. Demonstrate that preserved values survive and fresh
leaves get their defaults once. Run full CI, update durable documentation
and present a reproducible manual walkthrough for owner review.

### Phase 2 walkthrough

On 2026-12-21 the Windows host passed 30 execution, 18 online CLI and
9 state I/O tests. Both focused regressions passed again after tightening
the rollback check to require the division-by-zero trap. Full CI passed.
The manual restart run produced the values below. No additional compiler
or runtime changes were needed. The owner approved the walkthrough and authorized downstream
integration on 2026-12-21. PR and parent-branch actions remain separate.

Run both compiled regressions from the repository root with Clang available.
Set `STC_REQUIRE_CLANG=1` so a missing compiler fails the run.

```powershell
$env:STC_REQUIRE_CLANG = '1'
cargo test --locked -p stc-driver --test state_io_cli --test online_cli fb_defaults_apply
```

For an independent restart check on Windows, run the following in PowerShell 7
from the repository root. Use a fresh copy so retained state from earlier
runs cannot influence the first observation.

```powershell
cargo build --locked -p stc-driver --bin stc
cargo build --locked -p stc-runtime --target-dir target/test-runtime
$stc = (Resolve-Path target/debug/stc.exe).Path
$lib = (Resolve-Path target/test-runtime/debug/stc_runtime.lib).Path
$dir = Join-Path (Resolve-Path target).Path ("restart-" + [guid]::NewGuid().ToString("N"))
Copy-Item -Recurse crates/stc-driver/tests/fixtures/fb_restart $dir
Push-Location $dir
try {
    function Invoke-RestartProbe {
        & $stc run --runtime $lib @args
        if ($LASTEXITCODE) { throw "Probe failed" }
        $bytes = [IO.File]::ReadAllBytes("$dir/outputs.bin")
        (0,4,8,12 | ForEach-Object { [BitConverter]::ToInt32($bytes, $_) }) -join ", "
    }
    Invoke-RestartProbe --cycles 2
    Invoke-RestartProbe --cycles 1
    (Get-Content main.st -Raw).Replace(':= 17;', ':= 71;').Replace(':= 14;', ':= 82;') |
        Set-Content main.st -Encoding utf8NoBOM
    Invoke-RestartProbe --cycles 1
    Invoke-RestartProbe --cycles 1 --reset-retain
    Invoke-RestartProbe --cycles 1
} finally {
    Pop-Location
}
```

The [fixture](crates/stc-driver/tests/fixtures/fb_restart/main.st) records
`(Total, Session)` on each side of the last call. Only Total is retained.

| Run | Before | After |
| --- | --- | --- |
| Cold, second cycle | 18, 16 | 19, 18 |
| Warm | 19, 14 | 20, 16 |
| Warm after changing defaults to 71 and 82 | 20, 82 | 21, 84 |
| Reset retained state | 71, 82 | 72, 84 |
| Warm after reset | 72, 82 | 73, 84 |

The [online regression](crates/stc-driver/tests/online_cli.rs) keeps the FB
layout stable and adds another instance. Changing Y's default from 17 to 90
changes its digest and emits `STC-W-ONLINE-002` only for the preserved Y.
The old instance keeps `(Y, N) = (22, 4)`. The new one starts at `(90, 2)`.
A forced division by zero after updating only fresh storage restores the
old generation and removes the candidate's roots. After one old scan the
values are `(26, 5)`. Retrying starts the candidate at `(90, 2)` again.
After commit and one more scan the two instances hold `(37, 7)` and
`(95, 4)`. This checks rollback of the candidate and its new storage.
It makes no guarantee about undoing arbitrary writes to shared storage.

## Downstream integration — Lean branch only

**Goal and work.** Bring the verified compiler commits into the Lean branch.
Allow matching nonzero initializers in the supported subset. Keep exclusions
for unsupported expressions and representations. Leave the WL-7 fix free of
Lean-emitter dependencies.

**Exit and evidence.** Add a nonzero FB example comparing compiled startup
and repeated calls with generated Lean. Check the default specification,
optional interpreter agreement and transitive eligibility. Rerun the motion
showcase, existing proofs and full branch CI. Record the branch revisions
and results separately.

**Accepted 2026-12-21 on `codex/hir-lean-plan`.** Merge `fad2c65` brought
in `4745201`. Commit `65a66d7` updated eligibility and `2efe5f5` added the
[dispenser and recorder checks](examples/verification/motion/README.md).
Compiled stock matched Lean at startup and after each call (6, 4, 4, 2, 0, 0).
The specification and optional interpreter agreement cover every finite
request history. All 114 targeted Rust tests, 11 semantics groups, 79 corpus
cases and 125 scaling and sensor comparisons passed.
[Full CI](https://github.com/r2k-in-the-vortex/stc/actions/runs/50989013291)
passed all 45 jobs at `2efe5f5`. This record applies only to the Lean branch.
