# Selective verification of Structured Text with Lean

Let an engineer prove properties of selected ST functions, function blocks (FBs)
and single-task programs while the rest of the application continues to build
normally. Each phase ends with a runnable industrial example and a checked proof.

## Status — Phases 1a through 3a accepted, Phase 3b awaiting owner decisions

This temporary plan follows [Feature Development](workflows/FEATURE-DEVELOPMENT.md)
with the branch and delivery exceptions below. The owner answered Q1–Q8 on
2026-12-16 and approved this plan and Phase 1a scope the same day.
The owner accepted Phase 1a on 2026-12-20 and directed separate follow-up
on the Intel macOS download failure. The owner approved Phase 1b Q1–Q4 and
accepted Phase 1b on 2026-12-20 with the existing initializer restriction.
The owner accepted Phase 2 including the initializer integration on 2026-12-22.
The owner accepted Phase 3a and the invocation-based watchdog on 2027-01-02.
Acceptance does not authorize a PR, merge or change to the release target.

## Phase 0 — close owner questions and lock scope

**Goal.** Set the delivery boundary, semantic obligations and acceptance process.

**Work.** Record the owner's answers, separate the first useful release from
optional extensions, and identify which evidence supports each claim.

| ID | Owner answer, 2026-12-16 | Decision |
| --- | --- | --- |
| Q1 | Continue on `codex/hir-lean-plan`, started from `WL-7` at `821c47c`. WL-7 and v3 can ship independently. Target post-v3 by default, with early inclusion possible if ready. | D-293 |
| Q2 | First ship the smallest useful Lean emission. Develop subsequent capabilities as viable, each independently mergeable. No bundle of phases is required for release. | D-293 |
| Q3 | Preserve the meaning of ST across both outputs. Share lowering, compare every supported construct and prove direct-to-core agreement for the first showcase. Track the scope of evidence without imposing a proof-count target. | D-294 |
| Q4 | Adopt the selective CLI and transitive eligibility contract below. Ordinary builds remain unchanged. | D-295 |
| Q5 | Emit disposable modules and a versioned manifest under `target/stc/lean/`. Keep user proofs in a separate Lake project. Use pinned core Lean through phase 3. | D-295 |
| Q6 | Preserve machine operations and traps, require evidence for stronger mathematical domains, and distinguish initialization, calls, scans and explicit time. The exclusions below apply. | D-294 |
| Q7 | Green CI and phase evidence cover automated checks. The owner reviews each independent specification against its engineering requirement and approves each pre-PR walkthrough. No timing gates. | D-293 |
| Q8 | Isolate pinned Mathlib in a showcase package. Use exact or bounded instances with explicit rounding. Require scalar proportional stability in phase 6. Keep floating-point error bounds, PI/PID stability and finite-precision convergence as research extensions. | D-296 |

**Exit and evidence.** The answers are recorded in [Decisions.md](specification/Decisions.md)
as D-293 through D-296. The ledger records the approved planning commit
and CI. The branch was clean at handoff. Prerequisite fixes are separate commits.
No new wishlist ID, v3 scope change or branch recreation is required.

## Central design principle — resolve ST semantics once

**Both backends must implement the same observable behavior for the same
typed program.** Resolve dialect choices once, before the backend split.
Observations include results, state after each invocation, evaluation order
where observable, termination and traps. A different parser or a second
implementation of ST type promotion could prove a property of a different
program. Even a shared syntax tree alone cannot prevent that mistake.

Feed the same resolved, typed `stc_hir::HirCrate` to the existing LLVM backend
and a new Lean backend alongside `stc-codegen`. Share type resolution, constants,
implicit conversions and build configuration. Never reparse ST in a separate
verification frontend. Record the compiler version, configuration and HIR digest
with each generated module so CI can identify stale proofs.

Keep the current HIR as the input. Add a shared, target-independent elaboration
pass in or beside `stc-hir` that produces explicit operations and ordered steps
for both consumers. Reuse facts already in HIR. Put uniform rules in shared
operation contracts rather than duplicating flags on every expression.
Keep SSA, basic block layout, intrinsics, addresses, calling conventions and
GOT mechanics in LLVM codegen. Verify their observable effects separately.

- **Compiler-owned** Lean definitions describe what the ST does. Emit readable
  functions and explicit state transitions. Preserve source locations for diagnostics.
- **Engineer-owned** specifications describe what it should do. Keep them and
  their proofs in separate files that regeneration never overwrites.
- **Shared library** models scalar operations, initialization, state updates,
  iteration and traces. Reuse `Stc.Exact` and `Stc.Sem` where applicable. Derive
  reusable lemmas for bounds, successful evaluation and induction over calls.

**Application and compiler proofs (owner clarification 2026-12-20).** Emit
direct definitions by default (`run` for functions, later `step` for FBs).
Preserve ST variable and result names where possible. Every showcase ships
a default `Specification` proof and a separate optional `Agreement` proof.
Explain the distinction in source comments. Plain `lake build` must work
after default emission with only the application inputs. Keep compiler probes
out of the application imports. CI exercises both paths independently.

For compiler verification, `--with-hir` adds `Stc.Hir` terms for the
supported core. Check agreement with the reference interpreter, including
termination with sufficient fuel. Generate agreement proofs independently of
user specifications as coverage grows. The existing core models scalar program
cycles but excludes FB calls, enums and aggregates. Extend it incrementally or
justify each lowering to the core. Report agreement coverage separately.

[ProofSketch](lean/ProofSketch.lean) and [EdgeSketch](lean/EdgeSketch.lean) are
hand-written examples of the desired output. The first derives agreement via
the specification. Neither establishes correctness of a generator.

## Where semantics still live in LLVM lowering

Initial audit of the planned subset on WL-7. Rust HIR already records expression
types, resolved operands and [casts](crates/stc-hir/src/hir.rs#L781). The
following rules are still implemented during lowering. Some also have Lean
models. The migration goal is to remove independent choices from the emitters.

| Phase | Current decision point | Shared contract to implement |
| --- | --- | --- |
| 1a | [Expression scheduling](crates/stc-codegen/src/expr.rs#L174) | Distinguish lazy Boolean AND/OR from eager bit operations. Sequence operands left to right, including which trap wins. |
| 1b | [Call evaluation](crates/stc-codegen/src/expr.rs#L214) and [binding](crates/stc-codegen/src/call.rs#L165) | Evaluate actuals in source order into temporaries, then bind by resolved formal. Preserve both orders in the model. |
| 1a, 1b | [Arithmetic](crates/stc-codegen/src/expr.rs#L1302) and [division](crates/stc-codegen/src/expr.rs#L1475) | Select typed checked operations using resolved widths and signedness. Specify overflow, zero divisors and signed minimum with −1 for DIV and MOD. Reuse exact scalar contracts. |
| 1b, 5 | [Conversions](crates/stc-codegen/src/expr.rs#L1579) | Resolve conversion behavior beyond implicit/explicit syntax. Define accepted ranges, narrowing, NaN rejection, conversion traps and real-to-integer truncation. |
| 2, 3 | [Initialization](crates/stc-codegen/src/unit.rs#L1903) and [FB calls](crates/stc-codegen/src/oop.rs#L126) | Specify defaults and initializer order separately from calls. Sequence input evaluation and writes, body execution, retained fields and output copies including negation. |
| 3 | [Standard FB bodies](crates/stc-codegen/src/stdlib.rs#L100) | Give edge detectors, latches, counters and timers versioned transition contracts. Lower their bodies through shared operations or validate the specialized implementations. |
| 4 | [FOR lowering](crates/stc-codegen/src/stmt.rs#L235) | Assign start before sampling end and step once. Specify direction, inclusive tests, zero-step policy, CONTINUE and checked increment after the last body. Reject unsupported step cases. |
| 4 | [Indexing](crates/stc-codegen/src/place.rs#L2371) | Check each index against its declared bounds and normalize by the lower bound. Keep address calculations target-specific. |

### First agreement checks

1. **Boolean short-circuiting (fixed in semantics 1.1).** With default-zero
   DINT `x` and BOOL `y`, compile `y := (x <> 0) AND ((10 / x) > 1);`.
   [STC-GRAM-013](specification/Syntax/Grammar.md#L610) requires short-circuiting.
   The inspected IR branches around signed division and selects false.
   Running the equivalent hand-built Lean HIR through `stcSem` returned
   `divZero` before the fix. [Machine.binaryL](lean/Stc/Sem/Machine.lean#L553)
   now skips the right operand when the Boolean result is determined.
   Keep both skipped and required trapping operands in the regression suite.
2. **Named argument order (fixed in semantics 1.1).** The [exporter](crates/stc-hir/src/core_dump.rs#L1753)
   previously sorted actual expressions before evaluation, changing the first
   trap from division by zero to overflow. A forwarding function now captures
   values in source order before formal binding. Keep both the competing-trap
   and global-read-before-write cases when moving ordering into shared HIR.

## Reusing the Lean IR specification

[Stc.Codegen.Ir](lean/Stc/Codegen/Ir.lean) defines an in-memory target fragment
and well-formedness. [Stc.Codegen.Semantics](lean/Stc/Codegen/Semantics.lean#L1783)
relates its executor to target steps. These are useful for checking what the
emitted IR does. They do not establish that Rust lowering implements the source
semantics. Use the existing [verification roadmap](specification/Verification/VerificationProgramPlan.md#L753)
for artifact validation and source-to-target simulation.

The long-term compiler verification roadmap has two links to the same source
model. Each increment reports which links it has established. The first release
requires the first link for scaling and differential evidence for the second.

1. Prove the readable generated Lean function agrees with source evaluation
   for related inputs and initial states. Include traps and termination.
2. Validate the actual emitted IR against the modeled fragment, then prove its
   execution refines that same source evaluation under documented ABI and
   memory assumptions. Relate decoded results, traps and next state. For FBs,
   prove initialization and preservation of the state relation on each call.

Compose these results to transfer application properties to covered IR.
Start with the guarded division example and checked arithmetic. Compare
executions while building proofs, but label tests as evidence only. The
fragment excludes floating point, process images and debug instrumentation,
among other features. Track unsupported cases separately. LLVM optimization,
machine code and the host runtime remain outside this guarantee.

## Eligibility is transitive

Analyze the typed project before emission. `stc verify --coverage` lists all POUs
and succeeds for a valid mixed project. `stc emit-lean` accepts repeatable
`--pou` selections. Invalid projects, unknown or excluded explicit roots, empty
emission and generation failures return a nonzero status. Neither command
executes user Lean. The manifest records stable qualified names, source spans,
input digests and the versions needed to reproduce the output.

1. Collect local exclusions with source spans for each program organization
   unit (POU). Check its signature, state, initializers, body and referenced types.
2. Build edges for direct calls, nested FB invocations, initializers and library
   dependencies. Require a supported implementation or an explicit, versioned
   semantic model for each dependency. Reject unresolved calls and recursive
   components initially. Never silently substitute an unconstrained result.
3. Propagate exclusions to callers until stable. Report a dependency path to
   the original source location. An excluded caller leaves its callees eligible.
4. Emit all eligible POUs by default, or a selected root and its dependencies.
   Skip excluded roots in coverage mode. Fail an explicit request for an excluded
   root and fail CI if a required proof disappears. Clear stale generated entries
   from the build manifest. An unexpected emission error is a build failure.
5. Report eligibility, emission, checked properties, assumptions and translation
   agreement separately. A green property applies only to its stated scope.

Example coverage report

```text
CommunicationHandler  excluded   pointer dereference at comm.st:142
CommunicationMonitor  excluded   calls CommunicationHandler
Main                  excluded   Main -> CommunicationMonitor -> CommunicationHandler
Watchdog              eligible   consumes explicit received/sequence/time inputs
```

A caller can isolate the driver and pass sampled values to a pure watchdog.
Its proof then covers the watchdog's response to those values. It makes no
claim about the driver delivering correct data.

## Delivery phases and showcases

Each phase adds to the supported subset. Put examples under
`examples/verification/<name>/` with ST source, an independent Lean specification,
proofs, a short engineering explanation and one deliberate mutation. From a clean
build, compile the ST, regenerate Lean and check proofs with Lake without proof
holes or new unreviewed axioms. Run the original and mutated examples against
a concrete witness when possible. A failed proof alone does not establish a bug.

### Phase exits and evidence

The numbered sections define each goal and work package. The table gives
the acceptance tests for each increment alongside the common gates. Accept
and release each row independently. Confirm the scope of the next increment
before starting it. If a later feature is infeasible, earlier releases stand.

| Phase | Exit criteria | Evidence to retain |
| --- | --- | --- |
| 1a | Mixed projects emit exactly the eligible dependency closure. Negative selection, changed dependencies and stale files fail as specified. Boolean guard regressions pass. Scaling meets its specification and Q3 agreement gate. | Coverage and manifest fixtures, Lean theorems, LLVM comparisons, multiply-before-clamping overflow witness |
| 1b | Emit composed pure functions across the added scalar types. Preserve argument order, conversions and trap priority. | Generated call graph, mixed-width tests, guarded division and reversed-name regressions |
| 2 | Prove finite return to Idle or the matching alarm from either moving state, feedback priority, alarm latching and output interlocks for arbitrary histories. Reject invalid enum and subrange assumptions. | Initialization and induction proofs, a full stroke in each direction, traces at calls 99–101 for each stroke, conflicting-command witness |
| 3 | Prove watchdog timeout and recovery with explicit clock assumptions. Match runtime traces for skipped, repeated, nested and independent calls, retained inputs and output copying. | Mixed-project exclusion paths, scan traces, freshness proof and duplicate-message counterexample |
| 4 | Prove moving-average history equivalence and matrix indexing, bounds and product correctness. | Lean proofs, wraparound and nonsymmetric matrix witnesses, package pin record |
| 5 | Check exact inverse identities and singular handling, derivative and integral specifications and the concrete representation bridge approved in Q8. | Theorems with stated domains, cofactor and sample-period witnesses |
| 6 | Verify controller equations and invariants. Prove the agreed closed-loop theorem under explicit plant and sampling assumptions. | Plant model, stability proof, missing-factor and divergent-gain traces |

### Execution and acceptance

After approval, delegate one implementation phase at a time with its locked
scope, constraints and exit tests. Review the returned files, commands, results
and unresolved questions. Keep small conventional commits and a clean handoff.
Run applicable checks before pushing, including `python tools/ci/check_docs.py`,
Markdown lint, `cargo xtask traceability --check`, `cargo xtask host-audit --check`,
`git diff --check`, Rust tests, Lake build, registry audit and differential corpus.
Target 95% line coverage for new code. Check project coverage locally for large
changes and do not push below 85%.

Push each phase and link the covering CI run. Dispatch `ci.yml` if needed.
Wait without writing code while CI runs. Record acceptance only after green CI,
reviewed evidence and any required owner acceptance. Do not advance earlier.
Stop for owner direction on contract or scope changes, unmet exits, ambiguous
base conflicts, two consecutive CI failures, or any intermittent or apparently
unrelated failure. Record the failure even if a rerun passes.

| Phase | Status | Acceptance date | Commit | CI | Evidence and owner reference |
| --- | --- | --- | --- | --- | --- |
| 0 | Accepted | 2026-12-16 | `fdb429e` | [49957575672](https://github.com/r2k-in-the-vortex/stc/actions/runs/49957575672) | Owner approval 2026-12-16, D-293–296 |
| 1a | Accepted by owner, CI exception below | 2026-12-20 | `39595cc` | [50694527256](https://github.com/r2k-in-the-vortex/stc/actions/runs/50694527256) | [Walkthrough](examples/verification/scaling/README.md) and owner acceptance |
| 1b | Accepted by owner with D-067 unchanged | 2026-12-20 | `1777ca8` | [50712668155](https://github.com/r2k-in-the-vortex/stc/actions/runs/50712668155) | [Sensor walkthrough](examples/verification/sensor/README.md), D-297 amendment |
| 2 | Accepted by owner | 2026-12-22 | `2efe5f5` | [50989013291](https://github.com/r2k-in-the-vortex/stc/actions/runs/50989013291) | [Motion walkthrough](examples/verification/motion/README.md), D-298 and initializer integration |
| 3a | Accepted by owner | 2027-01-02 | `43d727e` | [53263144931](https://github.com/r2k-in-the-vortex/stc/actions/runs/53263144931) | [Watchdog walkthrough](examples/verification/watchdog/README.md), Q1–Q5, D-299 |
| 3b | Proposed, awaiting approval | — | — | — | Scan contract and standard blocks, Q1–Q7 below |
| 3c | Timed extension | — | — | — | Detailed review pending |
| 4 | Collections extension | — | — | — | — |
| 5 | Numerical extension | — | — | — | — |
| 6 | Control extension | — | — | — | — |

### Owner walkthrough and closeout

Before each PR, build from the branch and demonstrate a mixed project,
an exclusion path, a successful proof, a mutation with a concrete witness and
a clean regeneration preserving hand-written proofs. Capture commands and logs
and obtain owner approval. Confirm the intended integration branch at release
time. Early v3 inclusion needs an explicit owner decision. Update the relevant
release records and durable specifications for the increment. Report green PR
CI and leave merging to the owner. Record the merge SHA and verify parent CI.
Keep this plan and branch while work continues. Retire them at final closeout
under workflow sections 9–10, without blocking WL-7 or the v3 release.

### Phase 1a acceptance evidence

- Initial implementation `9360d5e` passed [CI](https://github.com/r2k-in-the-vortex/stc/actions/runs/50423254825)
  after compacting CLI help. The revised default passed [CI](https://github.com/r2k-in-the-vortex/stc/actions/runs/50688192767)
  at `ffc013f`. Windows regeneration passed [CI](https://github.com/r2k-in-the-vortex/stc/actions/runs/50690688695)
  at `a7ffa33`.
  At `39595cc` both scaler targets passed with warnings treated as errors,
  the registry audit passed, and all 79 corpus cases matched. The
  [Lean job](https://github.com/r2k-in-the-vortex/stc/actions/runs/50694527256/job/156429220533)
  passed. Overall CI failed because the [Intel macOS smoke job](https://github.com/r2k-in-the-vortex/stc/actions/runs/50694527256/job/156429547810)
  timed out downloading VS Code before tests started. The owner explicitly
  left this for separate follow-up without a rerun. This exception applies
  only to Phase 1a acceptance.
- The [scaler](examples/verification/scaling/main.st) clamps every DINT to
  0–4095 and maps it to 0–10000 with truncation. The
  [specification](examples/verification/scaling/Specification.lean) proves
  success, endpoints, bounds, monotonicity and less than one count of error.
  The [agreement proof](examples/verification/scaling/Agreement.lean)
  independently checks the generated definition against the core interpreter.
- Locally, `python tools/ci/check_lean_emission.py` audited six theorems
  and passed 34 comparisons with compiled ST. The multiply-first mutation
  trapped with OVERFLOW on 2147483647 where the specification requires 10000.
- The walkthrough selected SCALE and rejected MONITOR through READDRIVER.
  Re-emission produced the same module hash and preserved the proof sources.
  The original six CLI integration tests covered 413 of 432 lines of the emitter.
- These checks do not certify LLVM lowering or the binary. The separate
  pre-PR walkthrough and approval gate remains in effect.

### 1a. First usable Lean emission

**Goal.** Let an engineer select a real ST function, import its generated
definition into Lean, prove an independent requirement and repeat after an edit.

**Work.** Implement eligibility, both CLI commands, the manifest and deterministic
Lean module generation. Start with leaf `FUNCTION` bodies using BOOL and DINT,
typed inputs, literals, locals, assignments, IF, comparisons, Boolean guards
and checked integer operations needed for scaling. Route these operations
through shared elaboration in both backends. Support a unit with a selected
pure function even when its enclosing application cannot be dumped as core.
Emit only `run` by default. With `--with-hir`, also emit the reference HIR
and a minimal core harness for unary DINT-to-DINT functions. Compare the
same inputs with the compiled implementation. Report unsupported constructs
explicitly. Leave general calls, FBs and other numeric types for later releases.

**Showcase — analog scaling.** Clamp DINT counts to 0–4095 and scale to
0–10000 with integer truncation. Prove monotonicity, endpoint values, range,
less than one unit of error and absence of traps. Prove the generated function
agrees with the core harness independently of the mathematical specification.
Move multiplication before clamping to expose overflow on a large DINT input.
Use an excluded driver and its callers to exercise the eligibility report.

### 1b. Composable scalar functions

**Goal.** Verify a reusable library of pure functions from a single selected root.

**Work.** Extend emission to acyclic calls, aliases, named constants, additional
fixed-width integers, bit strings, conversions and bitwise operations. Bind named
arguments after evaluating them in source order. Add modeled standard operations
MIN, MAX, ABS, LIMIT, SEL and MUX as their contracts become available. Generate
imports in dependency order and invalidate callers when a dependency changes.

**Showcase — a sensor conversion library.** Refactor the scaler into clamp and
conversion helpers and prove the same result. Exercise guarded division, swapped
named arguments and the existing competing-trap and captured-read regressions.

#### Phase 1b owner decisions

The owner approved Q1–Q4 as recommended on 2026-12-20 (D-297). Keep the Phase 1a example runnable unchanged.

1. **Which calls and declarations qualify?** Support acyclic calls between
   source-defined pure functions, including namespaced helpers, required
   positional or named inputs, scalar aliases and resolved compile-time
   constants. Keep the frontend initializer rules (D-297 amendment). Defer omitted/default
   arguments, recursion, external bodies, output or reference parameters,
   mutable globals, FBs and loops. Keep captured global reads as compiler
   regression tests outside the eligible subset.
2. **How wide is the scalar subset?** Include signed and unsigned 8/16/32/64-bit
   integers, BYTE through LWORD, checked integer arithmetic including MOD,
   comparisons, bitwise AND/OR/XOR/NOT and resolved integer conversions.
   Retain BOOL. Use mathematical Lean integers with width and sign checks at
   ST boundaries and operations. Defer shifts, rotates, bit reinterpretation,
   enums, subranges and floats. Preserve existing STC conversion rules.
3. **Which standard functions ship?** Include ABS, binary MIN/MAX, LIMIT,
   SEL and MUX for supported signatures. Reuse the
   [reference evaluator](lean/Stc/Sem/Values.lean) and validate against
   compiled ST, including unselected trapping arguments, signed minimum,
   reversed LIMIT bounds and out-of-range MUX indices. Resolve any semantic
   discrepancy before admitting an overload.
4. **What demonstrates success?** Add a separate sensor library. For every
   DINT input prove the composed result equals the Phase 1a formula without
   traps. Clamp to 0–4095, convert to UINT, widen to UDINT before multiplying
   by 10000, divide by 4095 and convert back to DINT. Force the product into
   UINT in the mutation. At input 7 the product 70000 exceeds 65535, while
   the correct output is 17. Confirm the actual typed width and trap in both
   backends. Require optional compiler agreement for the composed root across
   its helpers and differential cases for every added operation.

**Already settled.** Keep the existing CLI, generated module names and
application proof interface. Select one root and emit each reachable helper
once. Demonstrate that editing a helper rebuilds dependent proofs, a failing
dependency reports the complete path, and unrelated eligible roots still
work. Check source-order evaluation before formal binding with two competing
traps. Keep `Specification` as the default Lake target and `Agreement` in the
optional compiler build.

#### Phase 1b implementation evidence

- [Baseline CI](https://github.com/r2k-in-the-vortex/stc/actions/runs/50698109954)
  passed at `bd80919` before implementation.
- The [sensor walkthrough](examples/verification/sensor/README.md) selects
  `ScaleSensor` and emits `ClampRaw` and `ConvertCounts` once each. Local
  specification and optional agreement builds passed with warnings treated
  as errors. Re-emission preserved the proof files and generated module hash.
- The compiler checks passed 91 comparisons including eight traps. The
  16-bit product trapped on input 7 and the 32-bit version returned 17.
  Changing the helper multiplier to 11000 changed the root result to 18
  without changing the root definition. The original 34 scaler comparisons
  still pass. Eleven CLI tests covered 699 of 731 emitter lines.
- All 79 differential cases matched. [Full CI](https://github.com/r2k-in-the-vortex/stc/actions/runs/50712668155)
  passed at `1777ca8`. The owner accepted the sensor specification and
  Phase 1b with the existing initializer restriction on 2026-12-20.
- **Q1 resolved.** Keep D-067. The frontend folds constant conversions
  but rejects user-defined calls in scalar declarations with
  `STC-E-CONST-001`. Place runtime calls in the function body.
  [WL-27](FutureWishlist.md#wl-27--compile-time-function-evaluation-ctfe)
  separately proposes CTFE and shared purity analysis. No Phase 2 dependency.

### 2. Readable state machines

**Goal.** Generate a model of one FB instance that an engineer can reason
about over arbitrary input histories, with state names preserved from ST.

**Work.** Generate Lean types for closed enums, named values, subranges and
structures. Lower CASE labels and ranges with their default behavior. Generate
an initializer, input and instance records, a transition for one call and an
output projection. Preserve ordered assignments, unassigned fields and traps.
Require every input on each call initially. Supply a trace runner and induction
lemmas so proofs can use an initial condition and a one-step invariant.

**Showcase — double-acting cylinder.** A single FB controls two solenoid
commands. An operator can extend and then retract without resetting the FB.
Each stroke has its own start command, end switch and timeout alarm.

| Start command | Moving state | Energized command | Target switch | Success | Timeout |
| --- | --- | --- | --- | --- | --- |
| `StartExtend` | `Extending` | `ExtendCmd` | `AtExtended` | `Idle` | `ExtendAlarm` |
| `StartRetract` | `Retracting` | `RetractCmd` | `AtRetracted` | `Idle` | `RetractAlarm` |

**Required theorem — finite return to Idle or alarm.** From every reachable
`Extending` or `Retracting` state with `elapsed = k`, prove `0 ≤ k < 100`.
For every input history, if calls continue, the FB reaches `Idle` or the
matching direction's alarm within the next `100 - k` calls without trapping.
Reset and cancellation satisfy the bound by returning to `Idle` immediately.
Prove that each call which stays in motion decreases the remaining budget
by one, even if start commands repeat.
The bound counts invocations, with no assumption about physical travel time.

**Required theorem — successful completion.** In either direction, the target
switch returns the FB to `Idle` and clears both commands on that same call,
including call 100. Without reset, cancellation or target feedback, the
corresponding alarm must latch exactly on call 100. The opposite switch
cannot complete the stroke or restart the counter. Prove that both commands
are never active together and that either alarm keeps them off until reset.

Demonstrate `Idle → Extending → Idle → Retracting → Idle` without a reset.
Then repeat with a jammed retraction.
Keep `AtExtended` high and `AtRetracted` low. On retraction call 99 the
retract command is still on. On call 100 it turns off and `RetractAlarm`
latches. On call 101 a new extend request cannot clear it. Repeat with
`AtRetracted` arriving on call 100 to show immediate return to `Idle`. Mirror
the boundary tests for extension. Mutate only the retract comparison to
delay its alarm by one call, leaving the extension tests green.

**Direction commands.** Prove by induction from initialization that forward
and reverse commands are never simultaneously true. Remove a guard and show
the conflicting request trace. This concerns commanded outputs only.

#### Phase 2 owner decisions

The owner approved Q1–Q5 on 2026-12-20 with the revised five-state cylinder
and the finite return theorem above (D-298).
Keep the existing CLI, transitive eligibility, source names, checked operations
and split between application specifications and optional compiler agreement.

1. **Invocation boundary.** Model one ordinary, non-inherited FB instance
   with explicit inputs on every call. Generate `init`, `Inputs`, `State`,
   `Outputs`, `step` and an output projection. Use
   `step : State → Inputs → Except Trap State`. State includes persistent
   locals and outputs, so an unassigned output keeps its previous value.
   Reinitialize supported temporaries per call. Stop traces at the first
   trap without promising rollback. Allow Phase 1b helpers. Defer nested
   instances, globals, direct I/O, reference parameters, methods, retention
   across restart, omitted inputs, timers and scan scheduling.
2. **Data and control flow.** Include closed named enums with distinct
   encodings, checked integer subranges, plain scalar-field structures,
   IF and CASE with multiple labels, inclusive ranges, ELSE and no-match
   fallthrough. Preserve explicit enum values and actual ST defaults.
   Require evidence that initialization and transitions preserve valid
   representations. Exclude unsupported representations with a reason.
   Check subranges at their real ST boundaries, including unsigned values
   crossing the sign bit. Resolve mismatches before admitting a type.
3. **Cylinder contract.** Start in `Idle` with both commands off. Accept
   a rising edge on either start input only in `Idle` and only when the
   other start input is low. If the requested switch is already active,
   stay in `Idle` without a command pulse.
   Otherwise enter the matching moving state with a zero counter. Ignore
   new starts during motion or alarm and never queue them. Track both
   input levels on every call so a held request cannot restart motion.
   Reset has highest priority and returns to `Idle`. Cancel blocks starts
   and aborts motion to `Idle` before checking feedback, but cannot clear
   an alarm. The entry call does not count. Check the target switch before
   timeout on calls 1–100 and return directly to `Idle` on success.
   With no target feedback, latch the matching
   alarm on call 100. Deactivate both commands outside motion. Prove both
   deadlines and absence of traps for arbitrary feedback histories.
4. **Direction contract.** Use a separate reversing-drive example. Start
   with both commands off. Stop or simultaneous requests clear both commands.
   A reversal must pass through at least one invocation with both off.
   Prove mutual exclusion and the intervening off call for all histories.
   Remove one interlock and exhibit a concrete conflicting trace. These
   claims concern commanded outputs, independent of actuator response.
5. **Compiler evidence.** Reuse the [core CASE evaluator](lean/Stc/Sem/Machine.lean#L284).
   The current core lacks native FB calls, closed enums and records. For
   these examples, lower a single invocation to scalar core fields with
   explicit state, input and output mappings. Check initialization and
   prove one-step agreement for valid states and inputs, including traps,
   then lift by induction. Compare successive calls on the same compiled
   instance with Lean, including boundaries and mutations. Keep the
   agreement proofs optional for users and mandatory in compiler CI.
   Revisit scope if the encoding cannot preserve the typed HIR semantics.

#### Phase 2 implementation evidence

- [Motion](examples/verification/motion/README.md) connects the generated
  transitions to both contracts. The proofs cover every reachable cylinder
  state and arbitrary input histories. The finite bound counts calls.
- [Optional agreement](examples/verification/motion/Agreement.lean) checks
  startup and one call against scalar HIR, then lifts the state encoding by
  induction. [CI](tools/ci/check_lean_motion.py) audits the theorems and
  compares repeated compiled calls, both mutations and representation probes.
- LLVM subrange checks now respect signedness. A USINT range ending at 200
  accepts 127, 128 and 200 and traps on 201.
- The original startup probe read zero instead of 17 and 14. The
  [initializer fix](FB-Initializers-Plan.md) at `4745201` merged here as
  `fad2c65`. Admit explicit scalar defaults and persistent record members
  per leaf, with explicit overrides taking precedence even when zero.
  Keep unsupported expressions, mismatched type defaults, incompatible
  temporaries and dependents of ineligible helpers excluded.
- The dispenser starts with six units and uses two per request. Prove its
  remaining stock for every input history, check optional HIR agreement,
  and compare compiled output before and after calls. The recorder checks
  inheritance of a negative member and an explicit false override.
- On 2026-12-21 the owner waived the macOS ARM64 VS Code smoke job for
  Phase 2 completion. GitHub could not allocate a runner. The other 44
  [jobs at `31553ed`](https://github.com/r2k-in-the-vortex/stc/actions/runs/50857208474) passed, including Lean and coverage. No rerun is required.
- Initializer integration accepted 2026-12-21. Eligibility `65a66d7` and
  dispenser proofs `2efe5f5` passed [all 45 CI jobs](https://github.com/r2k-in-the-vortex/stc/actions/runs/50989013291),
  including Lean, coverage and macOS smoke. The [integration record](FB-Initializers-Plan.md)
  lists the local checks.
- The owner accepted Phase 2 on 2026-12-22. The owner approved Phase 3a separately on the same day.

### 3. Composition and single-task scans

**Goal.** Verify collaborating FBs and a deterministic single-task PROGRAM
while keeping device drivers outside the model.

**Owner-approved sequence (2026-12-22, D-299).** Keep the Phase 3 exit above.
Each increment has its own walkthrough, CI and acceptance. Approval covers 3a implementation only. Revisit the detailed scan and clock contracts before 3b and
3c respectively. Keep the existing CLI, pinned core Lean, transitive
eligibility, default specification and optional compiler checks throughout.

#### Phase 3 owner decisions (Q1–Q5 approved as recommended)

1. **Delivery boundary.** Split into 3a ordinary FB composition, 3b single-task
   PROGRAM scans and untimed standard blocks, then 3c timers and elapsed time.
   This lets a user prove a multi-instance controller without modeling a PLC
   scheduler or a clock.
2. **Which calls qualify in 3a?** Allow acyclic, statically named child
   instances in persistent VAR sections using the Phase 2 data subset.
   Support named and positional inputs where legal, omitted inputs, reading
   child outputs, and output copies to distinct simple writable scalar targets
   including legal BOOL negation. Allow conditional and repeated calls.
   Exclude dynamic dispatch, aliasing, VAR_IN_OUT, direct child field writes,
   temporary instances, recursion, globals, hardware access and standard FBs
   in 3a. Reject unsupported dependencies with the full path.
3. **Where does input memory live?** Keep the existing fully supplied root
   `step` API. Store each child's input values alongside its own persistent
   state in the parent. Seed omitted inputs from compiled startup, including
   declared defaults. Preserve them across calls. A skipped call changes
   nothing in that instance. A second call sees the first call's changes.
   Match [LLVM call order](crates/stc-codegen/src/oop.rs#L126) using one
   resolved call description for both backends. Evaluate and store each
   supplied input in HIR order, invoke once, then copy and negate outputs
   in order. Stop at the first trap without promising rollback.
4. **Watchdog requirement.** Use two independent channels. Each starts in
   alarm with no previous sequence. A received first sample or a strictly
   increasing DINT sequence is fresh. Missing, duplicate and older samples
   leave the last accepted sequence unchanged. Assume one sender session
   without wrap or restart. Two consecutive fresh calls clear the alarm.
   Any stale call breaks recovery. From healthy operation the third
   consecutive stale call raises the alarm, and fresh data on that third
   call prevents timeout. Count invocations of that channel only.
5. **Evidence.** Prove the independent application contract for arbitrary
   finite histories, including channel isolation. Require optional scalar
   HIR agreement for the composed showcase, including child startup and
   input memory. Compare compiled traces separately. Agreement alone
   does not establish LLVM correctness. Keep these checks in CI and require
   owner review of the engineering contract.

#### 3a. Compose ordinary instances

**Work.** Extend instance layout, dependency discovery, call lowering and
the optional reference representation. Build a two-channel monitor from
two instances of one watchdog type. Keep the driver separate, as in the
coverage report above. Include a caller that depends on the excluded driver.

**Exit and evidence.** Check Q4 and Q5. Exercise the same instance twice,
skip one channel, test defaults before first use and after input omission,
and compare output copies, negation, argument order and trap priority with
compiled ST. Test a deeper nested call and transitive exclusion. Mutate
freshness to accept duplicates. After sequences 1 and 2 clear the alarm,
three more copies of 2 must raise it. Show the mutant stays healthy in
both generated Lean and compiled ST.

**Hold, 2026-12-22.** The owner paused 3a for the compiler-wide transfer
audit on `codex/value-transfer` from WL-7. The local checkpoint includes the
watchdog, composition emitter and tests. Both proof modes and compiled
watchdog witnesses passed locally. No branch CI or acceptance yet.
An INT output of −2 copied to a DINT initialized to 65536 produced 131070.
The checkpoint excluded copies between different representations pending
integration with the shared transfer policy.

**Resumption, 2027-01-01.** The owner merged [PR #31](https://github.com/r2k-in-the-vortex/stc/pull/31)
into `WL-7` at `1833027` and directed resumption. Merge `417dfca` brings
D-300 through D-308 into this branch. Both backends share the ordered HIR
argument iterators and resolve output transfers from formal to destination.
The Lean emitter checks the same HIR invariants before selecting POUs.
Distinct simple output targets now support lossless integer and bit-string
widening with separate destination bounds. Writable aliases and VAR_IN_OUT
remain excluded under D-299, even where native execution supports them.

The [watchdog check](tools/ci/check_lean_watchdog.py) compares the original
−2 regression, UINT 65535, BYTE 255 and the 0..10 upper boundary against
native execution, the direct step and a completed scalar HIR run. The next
value, 11, must trap in all three. These are sampled comparisons. The
arbitrary-history proofs cover the two-channel watchdog requirement.
Obtain owner review before advancing to 3b.

**Local evidence, 2027-01-01.** On Windows, the merged startup paths initially
checked each FB subrange twice. Pass the initializer span into the checked
store and keep one guard per destination. The unchanged stack and persistent
storage test passed. The 19 Lean CLI tests include rejection of an alias
dependency and selection of the widening receiver in both output modes.

- Ran `lake build`, `lake exe stc-sem-tests`, `lake exe vectors`, the registry,
  bridge and placeholder checks, and all four application scripts in
  `tools/ci`. All 79 differential cases matched. Scaling and sensor checked
  34 and 91 native results. Motion and watchdog proofs passed in both modes.
  The watchdog script checked the duplicate mutant, retained child inputs,
  skipped and repeated calls, output conversion and three trap witnesses.
- Ran `cargo fmt`, workspace Clippy with warnings denied, `cargo test --workspace
  --locked --no-fail-fast` with Clang required (2,253 passed), separate
  conformance, both transfer matrices, ignored debug overhead and xtask
  traceability, host-audit and CLI reference checks. The instrumented run
  used Clang on PATH after a Lean-only absolute path produced invalid TOML in
  a CLI fixture. Isolated `cargo llvm-cov` passed 2,250 tests and covered
  130,209 of 152,432 lines (85.4%).
- Checked tracked documentation, Markdown, diffs and the locked fuzz build.
  All nine one-minute smokes passed with the Windows rlib workaround.
  Verified native package metadata and checksums, a fresh project through
  clean and rebuild, the AArch64 object and Electron smoke using the unchanged
  verified VSIX and the new compiler. Native Linux and macOS runs, Linux-only
  hardware shims and hosted artifact uploads remain with CI.

**CI and review, 2027-01-02.** All 45 jobs passed at `43d727e` without
reruns or waivers. The owner accepted the [independent watchdog
specification](examples/verification/watchdog/Specification.lean) and the
invocation-based timeout and recovery contract. This does not establish a
deadline in scans or time.

#### 3b. Lift calls to scans

**Goal.** Prove when the caller actually delivers a three-scan alarm.
In 3a the theorem counts calls. A PROGRAM can call a child zero, one or
several times in the same scan.

**Owner review, 2027-01-02.** Q1–Q7 are proposals. No implementation
authorization yet. Keep the existing CLI, selective dependency analysis,
default specification proofs and optional compiler agreement.

1. **Unit of selection.** Keep `--pou` by PROGRAM name. Resolve one instance
   in the selected configuration or use the compiler's implicit instance.
   Include the instance, bindings and model versions in the manifest. Report
   ambiguous instances as excluded. Keep unrelated POUs eligible. Do not
   infer the behavior of another task or of an entire configured resource.
2. **Scan boundary.** One scan is one host cycle for this instance. Treat the
   [host-owned task guard](crates/stc-codegen/src/unit.rs#L2251) as a Boolean
   input for guarded tasks. A false guard runs no bindings or body and leaves
   state and the last output image unchanged. Unguarded instances always run.
   Start from cold initialization. Exclude scheduler policy, restart, retention,
   online change, elapsed time and concurrency.
3. **Image and transfers.** Use typed logical ports. Support explicit sampled
   inputs and distinct writable output sinks at the configuration boundary,
   with simple scalar connections and literals. Bind a declared port only
   when the selected plan does so. Preserve unconnected inputs from startup
   or the last stored value. Apply resolved input transfers, execute the body
   once, then apply output transfers in binding order. Use the same checks
   as LLVM. Exclude arbitrary body globals, overlapping sinks, direct physical
   I/O, pointers, VAR_IN_OUT and unsupported configuration overrides. Stop
   at the first trap without a rollback or post-trap image claim.
4. **Standard blocks.** Support R_TRIG, F_TRIG, SR, RS, CTU, CTD and CTUD
   as nested dependencies. Identify them by resolved prelude definitions,
   respecting user shadowing. Share a versioned description of startup,
   private memory and transitions with LLVM. [The current backend](crates/stc-codegen/src/stdlib.rs#L311)
   synthesizes their behavior outside ordinary ST bodies. An empty synthetic
   body must never count as a verified implementation. Preserve independent
   edge memory, retained inputs, repeated calls and reset/load priority.
5. **Cold-start edge semantics.** Recommend matching the current compiler
   and documenting the difference from IEC 61131-3:2013 Table 44. A first
   low F_TRIG input produces no pulse here. IEC describes a pulse. A first
   high R_TRIG input pulses. Changing startup is a separate observable
   compiler decision that must precede a different Lean model.
6. **Counter limits.** Recommend modeling current signed 16-bit wrap and
   signed output comparisons exactly. IEC Table 45 uses implementation-defined
   counting limits with guards. Any change to bounded counting requires a
   coordinated compiler decision. Test rising edges, held levels, reset
   before load, simultaneous up/down edges and both limits.
7. **Proof and demonstration.** Require the generated PROGRAM to establish
   the call frequency in the main example. Prove the two-channel history,
   isolation, third-stale-scan deadline and two-fresh-scan recovery over
   arbitrary legal histories with the task enabled. Carry forward the
   no-wrap, no-restart sequence assumption. For an intermittent task prove
   the bound in executed scans only. Include a second example that counts
   distinct alarm episodes with R_TRIG and CTU. A sustained alarm counts
   once until it clears and rises again. State any no-overflow premise.

**Baseline evidence.** With the existing compiler at `8a4190c`, a temporary
one-cycle ST probe gave the same results in debug and release. Cold F_TRIG
at FALSE returned FALSE and R_TRIG at TRUE returned TRUE. Loading CTUD with
32767 and raising both edges left 32767. After lowering both inputs, raising
only CU produced −32768. Loading CTD with −32768 then raising CD gave 32767.
These observations inform Q5 and Q6. They do not settle the desired policy.

**Work after approval.** Record durable decisions and the supported subset.
Reuse the resolved instance and binding order across both backends. Extend
the 3a layout and step model with PROGRAM startup, the task guard and image
transfers. Add standard blocks and their version checks. Keep the application
specification independent of generated code. Check scalar HIR agreement
for the showcase and compare actual native code separately.

**Exit and evidence.** Start healthy and miss three samples. The normal
caller alarms on scan three. Skipping the middle call leaves only two
misses. Calling twice on scan one and once on scan two alarms on scan two.
Check a fresh packet on the deadline, recovery, a disabled task, startup,
binding traps and mixed-project exclusion paths. Exercise all seven blocks
at startup and boundaries against debug and optimized native traces. Require
all earlier examples, workflow gates, green CI and owner walkthrough approval.

#### 3c. Establish elapsed-time bounds

**Work.** Model TON, TOF and TP against the [compiled standard blocks](crates/stc-codegen/src/stdlib.rs).
Supply a timestamp per timer invocation. One timestamp per scan would
require an additional runtime guarantee. Specify resolution, rollover,
monotonicity and maximum sampling gap before proving a timed watchdog.

**Exit and evidence.** Compare controlled clock traces at, before and
after expiry. Prove timeout and recovery under explicit sampling assumptions.
Show why unbounded gaps preclude a wall-clock deadline even if the call
bound holds. Keep proofs of the sampled logic separate from claims about
the driver or scheduler.

### 4. Collections and verified refactoring

**Goal.** Let engineers prove array-processing routines correct and compare
optimized implementations with simpler algorithms.

**Work.** Emit fixed-size and nested arrays with declared ST lower bounds,
checked indexing and functional updates. Translate statically bounded FOR
loops into terminating Lean iteration over explicit accumulator state. Preserve
inclusive bounds, step direction, counter width and final increment traps.
Supply loop-invariant and array-update lemmas. Introduce the separate pinned
Mathlib package for the matrix specification without adding it to core Lean.

**Moving average.** Prove a circular buffer with an incremental sum produces
the same output history as recomputing the last N samples, with zero-filled
startup, N positive and explicit rounding. Prove index and accumulator bounds.
Mutate wraparound and exhibit the first divergent history.

**Matrix product.** Prove nested loops implement the row-by-column dot product
for compatible rectangular dimensions. Use an ordered fold to isolate indexing
from arithmetic. Connect it to Mathlib matrix multiplication under semiring
laws, then prove a bounded DINT instance has no intermediate overflow.
Swap two indices and show a failing nonsymmetric example.

### 5. Numerical specifications

**Goal.** Relate machine computations to mathematical results under explicit,
checkable numeric assumptions.

**Work.** Add reusable decoding functions and lemmas for representability,
intermediate bounds, division preconditions and rounding. Instantiate abstract
operations with exact or bounded arithmetic and require a theorem connecting
each claimed concrete implementation to the abstract algorithm. Keep REAL
and LREAL outside eligibility until rounding and exceptional values are modeled
for each operation. Floating-point error bounds remain research work.

**Matrix inversion.** Prove a 2 by 2 inverse satisfies both identity products
over an exact field for nonzero determinant, with a separate singular branch.
Demonstrate a concrete representable instance. Flip a cofactor sign. Require
conditioning and error bounds before claiming approximate floating-point accuracy.

**Derivative and integration.** Prove a backward difference matches its discrete
formula for positive sample periods and is exact for affine signals under exact
arithmetic. Check a rectangular integrator against its finite sum. Mutate the
sample period. Truncation bounds under smoothness assumptions are optional research.

### 6. Closed-loop control

**Goal.** Connect generated controller transitions to sampled plant models
and distinguish controller correctness from closed-loop stability.

**Work.** Provide a Lean composition function that samples the plant, invokes
the controller and advances the plant in an explicit order. Define gain,
sampling, initial-state and saturation assumptions. Provide induction lemmas
for bounded state and a contraction argument for scalar proportional control.
State which arithmetic model the theorem covers and require an explicit
connection to the generated transition for any implementation claim.

**PID controller.** First prove the ST update equations, saturation, integrator
bounds, reset and anti-windup behavior for arbitrary input histories. Remove
the integral sample-time factor to demonstrate a mismatch.

**Stability.** Compose a controller with an explicit sampled plant. Begin with
proportional control of a scalar linear plant and prove contraction for a
specified gain range. Show a gain outside the stable region with a divergent
trace. PI/PID Lyapunov proofs and finite-precision convergence to a bounded
neighborhood remain research goals outside the release gate.

## Semantic boundaries

- Centralize overflow, traps, division, casts and evaluation order in typed
  helpers. A mathematical proof needs a bridge from the actual operations,
  including intermediate widths. A success theorem must exclude traps.
- Emit named enum constructors when initialization and all writes preserve the
  declared domain. Preserve numeric encodings. For duplicate or undeclared
  values, use an underlying scalar with named constants or reject the use.
  Require evidence for subrange invariants before using Lean subtypes.
- Preserve ST value semantics for structures and arrays. Reject pointers,
  references, aliasing VAR_IN_OUT, mutable external globals, direct hardware
  access, dynamic dispatch, uncontrolled loops, concurrent tasks and persistent
  restart behavior until separately modeled. Full language coverage is optional.
- Initially trust the ST frontend and Lean translation. Compare generated
  models against runtime traces to catch discrepancies. Existing Aeneas work
  on Rust kernels can inform later translator proofs. Neither those checks
  nor a model theorem alone certify the LLVM executable, scheduler or plant.

## Positioning and prior art

The distinguishing design is a PLC compiler emitting runtime code and readable
Lean definitions from one typed HIR, with selective proof checking in CI.
Avoid a priority claim without stronger evidence. CERN's
[PLCverif](https://plcverif-oss.gitlab.io/plcverif-docs/userdocs/) automatically
translates PLC code and requirements for model checkers. The 2011
[ST2Why paper, section IV](https://annals-csis.org/proceedings/2011/pliks/44.pdf)
describes an ST-to-Why translator based on CPDev's ST compiler and verification
via Coq. It does not establish whether the runtime and proof paths consumed a
single resolved typed representation.
