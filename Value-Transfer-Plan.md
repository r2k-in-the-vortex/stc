# Value transfer and conversion consistency

## Status and delivery

Owner approved Q1–Q9 as recommended on 2026-12-22 and authorized Phase 1.
See D-300 through D-308. Phases 1 through 4 accepted with owner waivers.
Phase 5 passed without waivers on 2026-12-31. The owner accepted the Phase 6
walkthrough on 2027-01-01 and authorized a PR to `WL-7`. Merge remains with
the owner.
The application Lean branch stays on hold.

- Branch `codex/value-transfer` starts at local `WL-7` (`821c47c`). After
  fetch, `origin/WL-7` was one commit behind (`3b565c7`). No base changes.
- Lean Phase 3a is paused at local `codex/hir-lean-plan` (`5ad44d6`).
  Neither that checkpoint nor the separate FB initializer changes are
  prerequisites for this branch. Keep a clean path back to WL-7.
- Follow [Feature Development](workflows/FEATURE-DEVELOPMENT.md). Durable
  decisions are recorded in [Decisions](specification/Decisions.md)
  by amendment. Hand off one phase at a time.
  Check decision IDs on both branches before allocation. The Lean branch
  already uses D-293 through D-299.

## Why this matters

```st
FUNCTION_BLOCK Source
VAR_OUTPUT Y : INT; END_VAR
    Y := -2;
END_FUNCTION_BLOCK

PROGRAM Main
VAR
    fb : Source;
    Bound : DINT := 65536;
    Plain : DINT := 65536;
END_VAR
    fb(Y => Bound);
    Plain := fb.Y;
END_PROGRAM
```

Both results should be −2. With a 16-bit store, the upper half of the
destination still contains 1 and the observed result is 131070. Narrowing
can instead write more bytes than the destination owns. Equal widths also
fail to guarantee the right representation or destination range.

### Baseline evidence

Rebuilt the compiler and static runtime at `821c47c` on Windows with
`cargo build --locked -p stc-driver --bin stc` and
`cargo build --locked --target-dir target/test-runtime -p stc-runtime`.
Compiled ten local diagnostic programs with `stc build --emit=ir,exe`,
then ran one cycle with a snapshot. These observations predate the fix.

| Probe | WL-7 result | Required or proposed outcome |
| --- | --- | --- |
| INT −2 into DINT seeded with 65536 via ordinary assignment | −2 in all eight destinations | Preserve |
| Same via FB or FUNCTION output | 131070 in all eight for each call kind | −2 |
| Method output | 131070 | −2 |
| Configured PROGRAM input and output | 131070 in both directions | −2 |
| FUNCTION output 11 into DINT (0..10) | Stored 11 | RANGE, as observed for assignment and FB output |
| FUNCTION VAR_IN_OUT, INT formal with DINT actual | Accepted, produced 131070 | Reject incompatible writable alias |
| FB VAR_IN_OUT, DINT on both sides | Caller stayed at 65536 after callee wrote −2 | Caller sees −2 |

The eight targets were global, PROGRAM local, record member, array element,
reference and pointer dereferences, and mapped %Q and %M variables. The
original snapshots are local diagnostics under `target/value-transfer-baseline`.
The [assignment control](crates/stc-driver/tests/fixtures/value_transfer/assignment.st)
retains all eight destinations and a function result. To reproduce FB
copy-back with the same seeds, add the Source block above and replace each
`dst := N;` in Main with `fb(Y => dst);` using a local `fb : Source;`.
For FUNCTION copy-back, use an INT output set to −2 and bind the same targets.
The ST example above uses a PROGRAM local to isolate this issue from the
separate FB startup bug.

Earlier investigation on the Lean branch found failures in 18 widening
pairs across signed, unsigned and bit-string families, REAL to LREAL,
DINT to REAL, and DINT 40000 to INT. The latter emitted a 32-bit store
and returned −25536 instead of trapping. Reproduce these as permanent
tests on this branch. Do not infer a universal conversion rule from a
passing comparison between two compiler paths.

### Additional baseline witnesses

Each block below is a standalone source. Build one cycle with a snapshot
and inspect the named globals. These are reproduction cases for the later
repairs. Their expected values come from the approved contract.

Method output. Expect TestWide = −2.

```st
CLASS Sender
METHOD PUBLIC Emit : BOOL
VAR_OUTPUT Y : INT; END_VAR
    Y := -2;
    Emit := TRUE;
END_METHOD
END_CLASS
VAR_GLOBAL TestWide : DINT := 65536; END_VAR
PROGRAM Main
VAR obj : Sender; ok : BOOL; END_VAR
    ok := obj.Emit(Y => TestWide);
END_PROGRAM
```

PROGRAM connections. Expect TestInput = TestOutput = −2.

```st
VAR_GLOBAL
  Seed : INT := -2;
  TestInput : DINT;
  TestOutput : DINT := 65536;
END_VAR
PROGRAM Main
VAR_INPUT V : DINT := 65536; END_VAR
VAR_OUTPUT Y : INT; END_VAR
  TestInput := V;
  Y := -2;
END_PROGRAM
CONFIGURATION C
RESOURCE R ON Cpu
  PROGRAM inst : Main (V := Seed, Y => TestOutput);
END_RESOURCE
END_CONFIGURATION
```

Constrained output. Expect RANGE before writing 11.

```st
TYPE Small : DINT (0..10); END_TYPE
VAR_GLOBAL TestSmall : Small; END_VAR
FUNCTION Send : BOOL
VAR_OUTPUT V : DINT; END_VAR
  V := 11;
  Send := TRUE;
END_FUNCTION
PROGRAM Main
VAR ok : BOOL; END_VAR
  ok := Send(V => TestSmall);
END_PROGRAM
```

Mismatched writable alias. Expect a compile-time diagnostic.

```st
VAR_GLOBAL TestWide : DINT := 65536; END_VAR
FUNCTION SetValue : BOOL
VAR_IN_OUT V : INT; END_VAR
  V := -2;
  SetValue := TRUE;
END_FUNCTION
PROGRAM Main
VAR ok : BOOL; END_VAR
  ok := SetValue(V := TestWide);
END_PROGRAM
```

Exact FB alias. Expect TestWide = −2.

```st
VAR_GLOBAL TestWide : DINT := 65536; END_VAR
FUNCTION_BLOCK SetValue
VAR_IN_OUT V : DINT; END_VAR
  V := -2;

END_FUNCTION_BLOCK
PROGRAM Main
VAR fb : SetValue; END_VAR
  fb(V := TestWide);
END_PROGRAM
```

## Where to enforce the contract

| Boundary | Current code and proposed obligation |
| --- | --- |
| Legality | [Assignment classification](crates/stc-hir/src/transfer.rs) and [coercion](crates/stc-sema/src/check.rs#L5266) resolve the permitted conversion once. Distinguish exact, implicit, explicit-only and forbidden. |
| Value expressions | [Assignment](crates/stc-sema/src/check.rs#L480) already coerces the RHS. Audit [initializers](crates/stc-sema/src/consteval.rs#L1468), results, defaults, FOR values and call inputs for equivalent checking. |
| Outputs | [Argument checking](crates/stc-sema/src/check.rs#L3659) can accept a pair without recording a conversion. Carry a typed copy-back operation through HIR. [FBs](crates/stc-codegen/src/oop.rs#L126) write a returned value. [Functions and methods](crates/stc-codegen/src/call.rs#L449) can pass the destination address. Both need the same semantic check. |
| PROGRAM connections | [Sema](crates/stc-sema/src/check.rs#L6287) and [both transfer directions](crates/stc-codegen/src/unit.rs#L2207) must use the actual source and destination, which swap roles for outputs. |
| Storage | [Place writes](crates/stc-codegen/src/expr.rs#L525), [dereferences](crates/stc-codegen/src/reference.rs#L500), [aggregate writes](crates/stc-codegen/src/place.rs#L2847), direct image accesses and indirect argument passing need checked destination types before any store, copy or pointer handoff. |
| Verification | Extend [HIR invariants](crates/stc-hir/src/hir.rs#L1845) to verify resolved transfers in release builds. Test malformed HIR independently of frontend tests. |

A value transfer needs its source type, destination type, direction, conversion
and destination checks, plus the source span for diagnostics. Use ordinary
typed casts where they suffice. An output place must remain writable, so put
the conversion on the transfer to that place. Resolve writable aliases with a
separate storage compatibility rule. Prove an identity transfer cheaply when
types and constraints permit it.

Require semantic and physical checks at different levels. A checked DINT to
REAL conversion and a DINT subrange check cannot be inferred from store
width. An LLVM opaque pointer alone cannot certify destination capacity.
Keep compiler-internal stores for ABI bookkeeping, descriptors and runtime
metadata distinct from ST payload writes. Inventory raw stores, bulk copies
and writable addresses, document each exemption and guard against new bypasses.

## Phase 0 — owner decisions

**Goal and work.** Agree on language behavior, compatibility and release gates
before changing the compiler. The decisions below define the approved
scope. Check against D-014, D-015, D-064, D-065, D-130, D-138, D-146,
D-147 and D-211 and the [calling convention](specification/Architecture/Architecture.md).

1. **Scope and delivery.** Treat this as one compiler correctness fix for
   WL-7, independently mergeable from Lean. Include function, method,
   FB and PROGRAM bindings, aliases, aggregate and scalar transfers.
   Deliver the reproducible scalar failures first. Keep the same-type FB
   VAR_IN_OUT defect in scope with its own tests and commit.
2. **Conversion policy.** Apply the Phase 5 IEC integer decision below,
   superseding D-064’s blanket implicit integer rule. Preserve existing
   explicit conversion syntax and behavior. An implicit binding must reject explicit-only
   and forbidden pairs. Apply ordinary assignment's documented range,
   signedness, rounding and string rules, even at equal widths. Diagnose
   known invalid constants at compile time and trap invalid dynamic values
   before writing. Check any discrepancy in ordinary assignment against the
   specification and seek a ruling on unspecified behavior.
3. **Outputs and ordering.** Preserve existing argument evaluation order
   and evaluate every actual and destination exactly once at its specified
   point. Preserve compatible direct outputs under D-138. For conversions
   or additional destination checks use formal-typed storage, then transfer
   after successful return in source binding order, including legal Boolean
   negation. Preserve FB retained outputs and omitted inputs. The first
   failing copy leaves its target unchanged and stops later copies. No
   rollback of earlier writes or direct aliases. For a converted FUNCTION
   or METHOD output that can go unwritten, require a definite value before
   copy-back or reject that binding with a diagnostic. Never invent a zero
   result or reverse-convert an unrelated old target value.
4. **Writable aliases.** Require compatible representation, constraints
   and write permission for VAR_IN_OUT and external aliases. Reject
   mismatches even if numeric assignment is legal. Preserve actual storage
   identity and immediate visibility, including FB VAR_IN_OUT. Do not
   silently turn aliases into converted temporaries. Retain documented
   conformant descriptors, reference and object compatibility rules where
   safe. Distinguish rebinding a reference from writing through it.
5. **Overlapping actuals.** Preserve existing valid direct alias behavior.
   Reject statically evident overlap involving a converted output and
   another writable actual if semantics would depend on temporary choice.
   For unresolved aliasing keep the existing caller responsibility and
   document the evaluation and copy-back order. No general pointer analysis.
6. **Enforcement and compatibility.** Require a verified HIR transfer or
   valid alias at every ST boundary and a destination-aware codegen check
   before emission. Reject malformed HIR even in release mode. Preserve
   public ABI, artifact formats, layout and online-change contracts.
   Rebuild callers and callees together. Verify online change and rollback
   within one compiler version. Cross-version online change is unsupported.
   D-304 permits the internal aggregate passing change. Escalate any
   further ABI or schema change before implementing it.
7. **Evidence.** Require an independently specified conversion matrix,
   targeted native debug and optimized runs, negative HIR tests and
   regression coverage of every transfer path. Keep a fast representative
   set in normal CI and run the full generated matrix before acceptance.
   No timing gate. Existing verification must stay green.
8. **Formal verification and resumption.** Require a Lean proof for the extracted
   integer transfer classifier. For every admitted implicit elementary
   integer pair, prove that every source value is representable in the
   destination and retains its mathematical value. Check subrange
   constraints separately. Explicit casts retain their own semantics. A direct store must preserve representation and
   destination constraints. Use existing extraction and exact semantics.
   Stop for review if the extraction boundary prevents this proof. Keep application Lean emission and watchdog agreement on
   the Lean branch. Resume 3a only after owner review of the fix and
   explicit integration direction.
9. **WL-7 prerequisites.** Reuse the isolated baseline
   rustfmt and Clippy cleanup (`c01e7ec`) and unsigned subrange correction
   with regression (`ebd26f6`) from `codex/fb-initializers` as separate
   commits if still absent. The clean base fails `cargo fmt --all --check`
   at `crates/stc-driver/src/cli/catalog.rs` lines 1652 and 1791.
   The subrange correction is needed to trust unsigned boundary tests.
   Applied as `333f2b5` and `1dbf828` respectively. No other changes imported.

**Exit and evidence.** Record Q1–Q9 answers, any specification amendments,
the reviewed transfer inventory, branch and baseline evidence, approval
date, commit and green CI. Until then there is no implementation handoff.

**CI interruption (2026-12-22).** GitHub cancelled the
[macOS ARM64 release package](https://github.com/r2k-in-the-vortex/stc/actions/runs/51178489345/job/158066599374)
before a hosted runner acquired the job. All other jobs passed on the
first attempt (44 passed, zero steps on the cancelled job). Under workflow
§7 the owner waived only that runner shortage for Phase 0 and directed
Phase 1 to proceed. No waiver applies to Phase 1.

### Reviewed transfer inventory

The following links locate the WL-7 baseline paths by source file. Follow
the named routines after line numbers move.

- Sema uses [assignment and calls](crates/stc-sema/src/check.rs),
  [declarations](crates/stc-sema/src/types.rs) and
  [initializers](crates/stc-sema/src/consteval.rs).
- [HIR nodes](crates/stc-hir/src/hir.rs) describe value operands and places.
  The [transfer policy](crates/stc-hir/src/transfer.rs) is shared with sema.
- Codegen uses [statements](crates/stc-codegen/src/stmt.rs),
  [expressions](crates/stc-codegen/src/expr.rs), [calls](crates/stc-codegen/src/call.rs),
  [objects](crates/stc-codegen/src/oop.rs), [standard blocks](crates/stc-codegen/src/stdlib.rs),
  [instances](crates/stc-codegen/src/unit.rs) and [I/O](crates/stc-codegen/src/config.rs).
  [Places](crates/stc-codegen/src/place.rs) and [references](crates/stc-codegen/src/reference.rs)
  reach the [IR builder](crates/stc-codegen/src/ir.rs).

Each row names its semantic entry,
HIR transfer or storage boundary, backend path and primary regression.
Phase 1 enforces the ordinary assignment row. Subsequent rows name the phase
responsible for their migration and dedicated enforcement.

| Route | Sema and HIR | Lowering and destination | Witness or gate | Phase |
| --- | --- | --- | --- | --- |
| Scalar assignment, function and method result | check_assign_parts, Assign, Cast | stmt to expr.write_place and place.write_place_path | Signed extension, same-width conversion, bad cast | 1 |
| Call inputs and defaults | check.rs argument coercion, ArgHir.value | call, oop.lower_fb_call, unit.bind_abi_params | Named order, first trap, omitted input | 2 |
| Functions and methods, including dispatch | ArgHir.target, output direction | call.prepare_indirect_argument, deferred copies or caller addresses | Widths, constraints, unwritten output, alias | 2 |
| FB and standard FB outputs | ArgHir.field and target | oop.lower_fb_call, stdlib fields, output negation | Direct assignment oracle and two outputs | 2 |
| PROGRAM inputs and outputs | check_config_value, BindingHir | unit before and after program body | Both configured directions | 3 |
| Initializers and defaults | resolve_initializers, lower_initializer, declaration init | unit global and instance init, place array and struct builders, module initializer | Fresh vs preserved storage, constant rejection | 3 |
| Loop control | check_for, For | stmt.lower_for, control variable store | Boundary step and overflow | 3 |
| Direct and mapped I/O | PlaceHir direct and AT paths | expr.write_direct_pointer, bitfield, place and config routes | %Q and %M sentinels, reject %I writes | 3 |
| Reference rebinding, dereference, pointer writes | RefAssign vs Assign, Deref | reference.write_deref and expr pointer address | Null, subrange, pointed value vs handle | 4 |
| Writable aliases and configuration access | InOut, external_target, VarAccessHir, ConfigInitHir | call, oop, unit binding, place resolution | Immediate visibility and invalid pair rejection | 4 |
| Records, arrays, strings and object values | StructInit, ArrayInit, aggregate and object assignment | place.write_leaf, write_aggregate_place, string_copy, reference.copy_object_state | Layout, capacity, split roots, lifetime, IN isolation | 4 |
| Raw storage and ABI | Validated transfers vs internal operations | ir.store, storage helpers, descriptors and host services | Check payload types and review exemptions | 5 |

## Implementation phases

### 1. Establish the shared transfer contract

**Goal and work.** Make every route auditable. Map source syntax through
sema, HIR, lowering and storage. Include initialization, loops, results,
arguments, PROGRAM connections, service I/O, references, strings, arrays,
records and object copies. Classify each path as value conversion, checked
identity, alias, structured copy or internal operation. Add the shared
resolver and validator, first on ordinary assignment. Introduce checks
alongside each migration so intermediate commits stay buildable.

**Exit and evidence.** Retain a reviewed inventory with source locations,
baseline failing witnesses and independent expected results. Typed assignment
tests pass. Inject missing, reversed and incompatible transfers into HIR
and verify release codegen rejects them. Land regressions with the repairs
they exercise so no known failure is marked as a passing conversion.

**Phase 1 evidence.** Semantic analysis and HIR now share the conversion
policy for ordinary assignment. Tests inject malformed transfers and verify
that projection and LLVM emission reject them, including in a release build.
The native `value_transfer/assignment.st` control checks that `INT#-2` reaches
`DINT` destinations as `-2` across local, global, field, array, pointer,
reference, mapped I/O and function result paths. Call outputs remain in Phase 2.

At `709bb10`, 43 jobs passed including Lean proofs and Rust coverage.
GitHub marked the run failed after cancelling the ARM64
[macOS tests](https://github.com/r2k-in-the-vortex/stc/actions/runs/51214460814/job/158189027178)
and [VS Code smoke test](https://github.com/r2k-in-the-vortex/stc/actions/runs/51214460814/job/158189308982).
Neither job acquired a hosted runner. Both ran zero steps.
The owner waived these two runner shortages for Phase 1 on 2026-12-22.

### 2. Repair call transfers

**Goal and work.** Resolve input and output direction, overload viability,
formal storage and copy-back for functions, static and dispatched methods,
ordinary and standard FBs. Apply Q3–Q5. Cover omitted outputs, unassigned
outputs, multiple targets, negation, target evaluation and callee traps.

**Exit and evidence.** Both spellings of the example return −2. Test all
scalar families and destination kinds, including same-width representation
changes. Preserve neighboring bytes and bits on success and failure. Capture
generated IR for width changes, native results and a two-output trap witness.
Check exact direct output and exported library ABI controls.

**Implementation and regression evidence.** The new
[call checks](crates/stc-hir/src/call_transfer.rs) validate resolved bindings
after body checking and again before projection. Converted function and
method outputs need a definite value across all reachable implementations.
A direct binding retains the caller address. For converted scalar outputs
the caller captures the address once and supplies formal-typed storage.
[Copy-back](crates/stc-codegen/src/output.rs) uses the assignment conversion
and destination checks. ABI and artifact formats are unchanged.

The [native regressions](crates/stc-driver/tests/execution.rs) named
`call_outputs_*` cover the original 131070 result, eight destinations,
dispatched methods, FB retention, standard FBs, neighboring storage, callee
failure and copy order. The ordered case binds C, B, A. C commits −2,
B traps on 40000 into INT and A remains untouched. A second variant
checks 11 into DINT (0..10). The debug and optimized scalar matrix
includes all 18 same-family widening pairs and DINT to REAL.
[Semantic tests](crates/stc-sema/tests/call_transfer.rs) cover ambiguous
storage, definite assignment and overload selection. The
[projection tests](crates/stc-codegen/tests/module_artifacts.rs) inject
invalid bindings. Phase 4 still owns FB alias visibility and split storage.

**Acceptance.** On 2026-12-26 all 44 jobs that started passed at
`1f07e37`, including Lean proofs, Rust coverage, macOS tests and both
macOS editor smoke jobs. GitHub marked the run failed because the
[macOS ARM64 release package](https://github.com/r2k-in-the-vortex/stc/actions/runs/51990001862/job/160745879433)
never acquired a hosted runner and ran zero steps. The owner waived this
capacity cancellation for Phase 2. The package itself remains unverified
on that platform for this run.

### 3. Repair PROGRAM connections and implicit value transfers

**Goal and work.** Check configured inputs before invocation and outputs
afterwards. Audit constant and dynamic initialization, defaults, returns,
FOR start/end/step and increment, direct image values and mapped I/O.
Keep protocol byte encoding and device routing outside ST conversions.

**Exit and evidence.** Demonstrate both PROGRAM directions, initial and
later scans, one successful and one failing boundary per path, rejection
of input image writes, and stable image offsets. Compare local, global,
field, element, direct, pointer and reference destinations with native
results. Use the memory or file backend, without hardware.

**Implementation and local evidence.** Both directions now place a cast on
the read side in [HIR](crates/stc-hir/src/program_transfer.rs). The
[release gate](crates/stc-hir/src/implicit_transfer.rs) checks explicit
initializers, defaults and loop operands. A unary `FOR` operand previously
reached LLVM at DINT width even with an INT control variable. The regression
now checks the conversion before the loop. Increment overflow still traps.

The owner confirmed the typed-literal rule on 2026-12-26 (D-302).
`WORD#1` requires explicit narrowing to BYTE. Untyped `0` and `1` still
work as Boolean literals. The date regression checks both rejection of
implicit LDATE narrowing and the day count after `LDATE_TO_DATE`.

[Native tests](crates/stc-driver/tests/execution.rs) check −2 and −1 on
successive scans in debug and optimized builds. An input RANGE trap leaves
the invocation count at zero. An output RANGE trap leaves it at one and
preserves the destination. The same suite covers return, default, startup,
loop and image transfers alongside the eight assignment destinations.
Direct and mapped probes with `%IB4` and `%QW3` retained offsets of 32 and
48 bits and image sizes of 5 and 8 bytes, respectively. No hardware required.

**Owner decision, 2026-12-27 (D-303).** IEC 61131-3:2013 §6.6.4 Table 47 lists
PROGRAM inputs, outputs and in-outs. §6.8.1 Table 62 features 8a–9b and
Figure 28 describe resource connections to PROGRAM inputs and from outputs.
Feature 10g covers internal variables through access paths. Annex A separates
`Prog_Cnxn` from ST `Invocation`. The grammar uses a symbolic variable on
the PROGRAM side. The root must be a declared `VAR_INPUT` for `:=` or
`VAR_OUTPUT` for `=>`. Nested selectors inherit that direction. Earlier
builds also accepted internal variables and globals in that position.
Move such connections to declared ports. Globals remain valid on the
external side of a connection.

**CI evidence.** At `dac3368`, all 44 jobs that started passed, including
both macOS compiler suites, Lean proofs and Rust coverage. GitHub marked
the run failed because the [macOS ARM64 VS Code smoke job](https://github.com/r2k-in-the-vortex/stc/actions/runs/52235804991/job/161533942526)
could not acquire a hosted runner. It ran zero steps. The owner waived
this runner shortage for Phase 3 on 2026-12-28.

### 4. Enforce alias and aggregate semantics

**Goal and work.** Repair same-type FB VAR_IN_OUT visibility and audit
VAR_EXTERNAL, VAR_ACCESS, VAR_CONFIG, references, pointers, object handles,
split storage, conformant arrays, fixed-capacity strings and aggregate
assignments. Verify capacity, layout, lifetime, writability and required
leaf conversions. Allow bulk copies only with established compatibility.

**Exit and evidence.** Demonstrate the caller sees −2 through the FB alias
and updates are visible during the call. Include a two-alias observation,
write/read controls, capacity and overlapping-copy cases, and negative
binding diagnostics with source spans. Demonstrate preservation of existing
reference, object, retain and online-change behavior.

**Local progress (2026-12-28).** FB bodies and calls through THIS use an
invocation-local table of actual leaf addresses. The persistent record
keeps its identity and layout. Rebuild callers and bodies together.
Native tests cover two aliases, an indexed binding, a method, a split
structure, whole-word mapped aliases, a shared input and in-out actual,
string capacity and interleaved dotted initializers. Existing restrictions
on persistent conformant-array descriptors still apply.

**Regression before D-304.** A split global can supply independent leaf
addresses to an FB. A FUNCTION or METHOD taking an ordinary structure
expects one contiguous pointer. The current temporary delays visibility
until return. This native reproduction reads 65536 instead of −2.

```iecst
TYPE Pair : STRUCT X : DINT; Y : DINT; END_STRUCT; END_TYPE
VAR_GLOBAL P : Pair; Observed : DINT; AfterCall : DINT; END_VAR
FUNCTION Update : BOOL
VAR_IN_OUT A : Pair; END_VAR
  A.X := -2;
  Observed := P.X;
  Update := TRUE;
END_FUNCTION
PROGRAM Main
VAR ok : BOOL; END_VAR
  P.X := 65536;
  ok := Update(P);
  AfterCall := P.X;
END_PROGRAM
```

The one-cycle snapshot gave Observed = 65536, AfterCall = −2 and P.X = −2.
The call returned successfully and copied both fields back.

**Owner decision D-304 (2026-12-29).** Approved Q1–4 and Q6. Q5 resolved
by excluding cross-version online change. Preserve the existing `Bump(bp)`
call and demonstrate that both reads in the reproduction above give −2.
Also write P.Y through the global during the call and prove it survives.

#### 4a. Share alias resolution

Use one storage identity rule for every applicable POU (Q1). Generalize
the FB leaf binding and place cursors. Use a call-local descriptor with
a contiguous base or a leaf table for potentially split aggregates (Q2).
Keep single-root pointers, conformant bounds and object conventions.
Test two aliases, indexed actuals evaluated once and trap lifetime.

#### 4b. Pass aggregate aliases to functions and methods

Change the compiler-internal calling convention for affected parameters
(Q3). Bind directly to caller storage, forward descriptors through nested
calls and remove delayed copy-back for aliases. Preserve the public ABI,
artifact formats, persistent layout and retain storage. Run the regression
above on contiguous and split actuals in debug and optimized builds.

#### 4c. Check addressability across calls

Propagate whole-object address requirements through forwarding, overrides,
SUPER and interface dispatch (Q4). Diagnose a split actual at its source
when an operation such as ADR or REF requires a contiguous object. Keep
addressable leaves usable subject to lifetime and permission checks.
Exercise dynamic indexing, nested structures and debugger inspection.

#### 4d. Verify swaps, runtime cost and stack use

Build both generations with the same compiler version (Q5). Check warm
activation, preserved state, virtual dispatch and rollback after a trap.
Compiler upgrades require a full rebuild and fresh deployment. No
cross-version migration, compatibility shim or new version gate is planned.

Benchmark generated ST and record stack usage (Q6). Compare scalar,
contiguous, freshly assembled and forwarded split aliases across sizes.
Include loops and nested calls to check for accumulating stack allocations.
Report target, build flags and measurements separately from C prototypes.

**Generated ST measurements (2026-12-29).** Windows x86-64, i7-13850HX,
Clang 23.1.4, release (-O2). Median of 11 scans after warm-up, 20,000
iterations per scan, in ns per iteration including loop and indirect call.
The operation increments the first DINT. These are local measurements,
not cycle-time bounds. The last two columns are Clang static frame sizes
for the two loop functions in bytes, excluding callers and callees.

| Fields | Scalar | Contiguous | Build split table each time | Forward | Build frame | Forward frame |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 2 | 5.6 | 5.7 | 9.8 | 8.0 | 72 | 72 |
| 16 | 6.6 | 6.6 | 19.2 | 8.0 | 184 | 72 |
| 128 | 4.9 | 5.8 | 125.9 | 8.1 | 1080 | 72 |

Forwarding moves the one-time table to the caller. Its frame was 56,
168 and 1064 bytes respectively. The table is allocated once per call
site per activation, including in a loop. Run locally with

```powershell
cargo test --locked -p stc-driver --test module_cli aggregate_alias_cost -- --ignored --nocapture
```

**Local verification before the descriptor change.** 373 HIR, semantic and codegen tests and 40 execution
tests passed. Two online watch tests missed their initial baseline and
the hello project CounterCounts test timed out during concurrent builds.
All 17 online and four project tests passed on a serial rerun. The owner approved
separate follow-up for these intermittent timeouts on 2026-12-29 (§7).

**Accepted 2026-12-29** at `935c0ce`. The final local run passed 382 HIR,
semantic and codegen tests, 42 execution tests and 22 module tests.
The benchmark ran separately. Both reads in the reproduction returned
−2 and the independent write of 42 survived. Same-version dispatch
through a base class and interface observed 2, then 22 after activation.
The trapping candidate rolled back to 22 and the next scan reached 42.
Split parameters have no contiguous native debug address. Inspect the
original storage roots. FB address checks conservatively include all
methods that use the field.

[CI run 52645897397](https://github.com/r2k-in-the-vortex/stc/actions/runs/52645897397)
passed all 43 executed jobs, including the final CI check. GitHub reported
failure after cancelling the macOS ARM64
[release package](https://github.com/r2k-in-the-vortex/stc/actions/runs/52645897397/job/162919044151)
and [VS Code smoke](https://github.com/r2k-in-the-vortex/stc/actions/runs/52645897397/job/162919468961)
jobs. Both ran zero steps. GitHub confirmed hosted runner shortages for
both jobs and the owner waived those shortages for Phase 4 only.

### 5. Close remaining bypasses and run the matrix

**Owner decision, 2026-12-29.** Adopt IEC 61131-3:2013 §6.6.1.6,
Figure 11 for implicit elementary integer transfers. Permit identity,
same-signedness widening and unsigned to strictly wider signed.
Require explicit conversion for every signed to unsigned transfer,
equal-width sign change and narrowing. Decide from the entire source
range, even when a typed constant happens to fit. Preserve contextual
typing of untyped literals and existing explicit conversion behavior.
For example, `u : UINT := 1` remains valid, `u := INT#1` requires an
explicit cast and `u := INT_TO_UINT(INT#-1)` still yields 65535.
Writable aliases still require compatible storage.

**Implementation scope.** Amend D-064 and D-300, align the shared
classifier, diagnostics and independent oracle, and audit expression
promotion and all inventory routes. Of the 64 ordered integer pairs,
26 permit implicit transfer (8 identities, 12 same-sign widenings and
6 unsigned to wider signed). The other 38 require explicit conversion.
Update affected fixtures, examples and migration guidance. Keep negative
coverage for formerly accepted bindings and preserve native boundary,
trap and sentinel tests using explicit conversions and constrained
destinations. Rerun both matrices. Earlier Phase 5 counts predate this
decision and cannot serve as acceptance evidence.

**Export ABI decision, 2026-12-29 (D-307).** The owner approved
scalar VAR_OUTPUT and VAR_IN_OUT exports through pointers. Both formerly
forwarded values where the callee expected addresses. Reuse the callable
ABI classifier, check argument types before indirect dispatch and exercise
both directions from C. Preserve input-only exports. Rebuild affected
callers with corrected declarations. No aggregate export extension.

**Expression decision, 2026-12-30 (D-308).** The owner approved the
smallest lossless common integer type for arithmetic, comparisons,
overloaded functions and folding. INT with UINT uses DINT, DINT with
UDINT uses LINT and signed with ULINT requires an explicit cast. Fitting
untyped literals follow their typed peers. The assignment destination
does not select the evaluation type. Selectors are separate from values.

**Local evidence, 2026-12-30.** The [matrix](tests/transfer/README.md)
passed in release validation with 74 implicit, 189 explicit-only and
578 unavailable pairs. Native debug and optimized modules each passed
1,248 writes and 282 expected traps, including explicitly converted
integers. The C harness checked both writable export directions, the old
value, the result and three guard words. Both driver suites passed
(43 execution and 24 active module tests). All 64 ordered integer
promotion pairs passed in debug and release. Folded and native results
agreed for INT#-1 plus UINT#65535. Release tests rejected a removed
conversion, a dropped subrange constraint and an incompatible alias.
The raw IR inventory covers 127 reviewed operations. Phase 4 CI measured
132,555 of 154,324 lines. Phase 5 passed the CI coverage gate.

**CI correction, 2026-12-30.** [Run 52820543975](https://github.com/r2k-in-the-vortex/stc/actions/runs/52820543975)
on `d0330f7` failed in the standalone conformance corpus. All nine failed
test jobs on attempt 3 reported the same `traps/subrange.st` error. The
inline execution fixture had been migrated but the corpus still narrowed
DINT to INT implicitly. Use an INT source with value 11 and preserve the
expected runtime range trap for 0..10. The owner approved a separate
fuzz lockfile synchronization after the expanded local gate caught stale
workspace versions.

Windows pre-push checks under [workflow §5](workflows/FEATURE-DEVELOPMENT.md)
passed with Clang 23 and the MSVC library path and stdio setting. The
standalone conformance suite and all 2,225 workspace tests passed.
Instrumented tests covered 128,226 of 150,390 lines (85.3%). Ran the
remaining local checks including debug overhead, AArch64 object emission,
the native package and fresh project, 74 Lean differential cases, extension
packaging and the VS Code 1.146.0 smoke. Nine fuzz targets ran for 60 seconds
each in a temporary Rust-library-only build to avoid the Windows DLL linker
conflict. Native Linux and macOS runs, the Linux EtherCAT shim and hosted
artifact publication remain CI-only.

**Goal and work.** Make validation unconditional across migrated routes.
Restrict unchecked stores, address passing and memory copies to reviewed
internal operations. Generate cases from an independent expectations table,
including explicit-only and invalid pairs, multiple widths and signedness,
boundary and out-of-range values, nonzero seeds, constrained destinations,
unaligned storage and sentinels. Use equivalent spellings as a second check.

**Exit and evidence.** Account for every inventory row and every applicable
type pair. Report exercised, forbidden and inapplicable cases separately.
Check optimized and debug results, diagnostics, traps, source spans and
unchanged neighboring storage. Demonstrate detection of a deliberately
omitted conversion, missing range check and incompatible direct alias.

**Acceptance, 2026-12-31.** All 45 jobs passed at `dc7b030` on
[attempt 4](https://github.com/r2k-in-the-vortex/stc/actions/runs/52894558960/attempts/4).
The LSP debounce fixture now waits for initialization and diagnostic delivery.
It passed 32 repeated runs, the Windows workspace passed 2,225 tests and the
instrumented run covered 128,244 of 150,408 lines (85.26%). The earlier ARM64
debugger idle/pause timeout failure remains a separate open runtime issue
on `codex/debug-session-state` at `0c370f7`. The rerun passed without a waiver.

### 6. Verify and hand off

**Goal and work.** Check the agreed scalar property and document its scope.
Run the existing Lean and compiler verification suites. Prepare a walkthrough
covering assignment equivalence, a range trap, in-out visibility and a
PROGRAM connection. Document diagnostics and which artifacts to rebuild.

**Exit and evidence.** Retain proof and extraction evidence, matrix results,
full CI and owner walkthrough approval before any PR. The owner merges.
After separate approval, bring the fix to `codex/hir-lean-plan`, adapt its
emitter to the resolved transfers and remove only exclusions supported by
new agreement and native tests. Recheck the watchdog and earlier examples.
No Lean application tooling is required to build the WL-7 fix.

**Proof evidence, 2026-12-31.** The HIR integer arm calls
[`classify`](crates/stc-hir/src/integer_transfer.rs) with source then destination
width and signedness. Charon `7b462d9` and Aeneas `ab34bd2` extracted that
production function on the pinned Ubuntu host. The [model header](lean/aeneas/StcGenerated/IntegerTransfer/Model.lean)
records the commands and hashes. Repeating extraction yielded identical bytes
for the generated body. No toolchain pins changed.

The [exact theorems](lean/Stc/Exact/Transfer.lean) cover all fitting mathematical
integers. The [bridge](lean/aeneas/Bridge/IntegerTransfer.lean) checks the actual
classifier against the lossless layout rule. For elementary integer widths
8, 16, 32 and 64, all admitted inputs convert to the same value and fit the
destination. The extracted exact kernel result follows by composition with
`convert_refines`. Exact copies preserve bits. A separate check of inclusive
destination bounds still rejects 11 for 0..10, even with identical layouts.
This establishes neither guard insertion nor correctness of HIR traversal,
LLVM lowering, aliasing or explicit casts. Retain the independent matrix
and native tests for those boundaries.

Lean 4.35.0 compiled all three new modules against the existing bridge cache
after comparing dependency sources. The pinned-host audit used
`#print axioms` on `classifier_iff`, `implicit_preserves`, `direct_store` and
`generated_preserves` in `Stc.Bridge.IntegerTransfer`. Only `propext`,
`Classical.choice` and `Quot.sound` appeared. Extraction remains trusted.
The new registry records P2-T34, P2-T35 and P2-E08 make no new V1 claim.

**Walkthrough.** See the [reproduction commands](tests/transfer/README.md#native-walkthrough)
and [upgrade guidance](USER-GUIDE.md#upgrading-projects-that-move-values-between-types).
Use fresh builds for compiler upgrades. Keep both generations on one
compiler version when testing online change.

**Windows checks, 2026-12-31.** Ran `cargo fmt --all -- --check`, workspace
Clippy with warnings denied, `cargo test --workspace --locked --no-fail-fast`
with Clang required (2,225 passed), separate `cargo xtask test --suite conformance --locked`,
the ignored debug overhead check and xtask traceability, host audit and CLI
reference checks. The full transfer matrix repeated the 74/189/578 split
in debug and release. The native matrix repeated 1,248 writes and 282
expected traps per mode. Optimized malformed-operand, implicit-transfer
and raw inventory tests passed. Separate debug and release executable
snapshots matched every walkthrough row. `stc check` rejected the typed
sign change with STC-E-CONV-002 and wrong-width alias with STC-E-CALL-002.

`lake build`, `lake exe stc-sem-tests`, `lake exe vectors`, the placeholder
scan, registry audit (95 records) and 74-case differential corpus passed.
The standard bridge check matched four source pins and both checked-in
models. The extra `--require-generated` check also requests the optional
Wire fallback, which is absent on this branch. Verified the new model
explicitly. Documentation and Markdown checks used an index export.
The locked fuzz check and nine one-minute smokes passed using the Phase 5
Windows workaround. Verified the AArch64 object, native package metadata,
checksums and fresh-project lifecycle. Reused unchanged VSIX build checks
and ran Electron with the new packaged compiler, including online change.
Native Linux and macOS execution, Linux EtherCAT shim and hosted artifact
publication require CI.

**Separate follow-up approved by owner, 2026-12-31.** During `cargo llvm-cov --workspace --locked`,
the coverage CLI quiet-mode case timed out waiting for UsesAddOne (5 s)
while Electron smoke was active. The ordinary run and all 11 instrumented
coverage CLI tests run serially passed. No timeout was changed. Investigate
`quiet_suppresses_the_human_summary_but_still_writes_reports` under load
separately. The cause is unconfirmed. The full isolated rerun passed all
2,222 instrumented tests, including the original quiet-mode case. Coverage
was 128,254 of 150,416 lines (85.3%). The 85% gate and report generation passed.

**Phase 6 review, 2026-12-31.** All 45 jobs passed at `b2349d4` in
[CI 53068523839](https://github.com/r2k-in-the-vortex/stc/actions/runs/53068523839).
No waiver or rerun was needed. The Windows walkthrough built each source
with `stc build --emit=exe,ir` in both `--debug` and `--release` modes and
ran the resulting executables with `--snapshot`. Both modes gave these results.

| Case | Observed |
| --- | --- |
| Assignment and FB output into DINT seeded with 65536 | ViaAssign and ViaBlock both −2 |
| Ordered output bindings, middle value 40000 | RANGE, process exit 4. Head −2, Bad 7, Tail 12345 |
| Split record passed to VAR_IN_OUT | Observed −2 inside the call, AfterCall −2, sibling Y 42 |
| PROGRAM connections over two scans | Input and output both −2 on scan one and −1 on scan two |

## Boundaries and workflow gates

- No new ST syntax, conversion families, pointer arithmetic, scheduler or
  fieldbus behavior, runtime migration, unrelated startup changes or
  general proof of LLVM correctness. Existing supported operations remain
  in scope even when their semantics require more than a numeric cast.
- Each phase follows workflow §§4–7. Review the subagent's changes, run
  applicable tests, docs, Markdown lint, traceability, host audit and diff
  checks before push. Target 95% new line coverage and preserve the 85%
  project gate. Record acceptance date, commit and full green CI per phase.
  Wait during CI. Stop for owner review on new decisions, unmet gates,
  unrelated or intermittent failures or two consecutive CI failures.
- Follow §§8–10 for walkthrough, parent PR, owner merge and cleanup.
  Do not advance Lean Phase 3a or change the WL-7 release schedule as a
  side effect of approval.

| Phase | Status | Accepted | Commit | CI |
| --- | --- | --- | --- | --- |
| 0 | Accepted with owner waiver | 2026-12-22 | `938f0ec` | [51178489345](https://github.com/r2k-in-the-vortex/stc/actions/runs/51178489345) |
| 1 | Accepted with owner waiver | 2026-12-22 | `709bb10` | [51214460814](https://github.com/r2k-in-the-vortex/stc/actions/runs/51214460814) |
| 2 | Accepted with owner waiver | 2026-12-26 | `1f07e37` | [51990001862](https://github.com/r2k-in-the-vortex/stc/actions/runs/51990001862) |
| 3 | Accepted with owner waiver | 2026-12-28 | `dac3368` | [52235804991](https://github.com/r2k-in-the-vortex/stc/actions/runs/52235804991) |
| 4 | Accepted with owner waiver | 2026-12-29 | `935c0ce` | [52645897397](https://github.com/r2k-in-the-vortex/stc/actions/runs/52645897397) |
| 5 | Accepted | 2026-12-31 | `dc7b030` | [52894558960](https://github.com/r2k-in-the-vortex/stc/actions/runs/52894558960) |
| 6 | Accepted after owner walkthrough | 2027-01-01 | `b2349d4` | [53068523839](https://github.com/r2k-in-the-vortex/stc/actions/runs/53068523839) |
