# Online Change and GOT

Status: Resolved specification (2026-10-24); implemented for the M4.5/M5 surface (2026-10-25) and the M6 online workflow and control channel (2026-10-27); M6.5 phase 0 fixes the debug protocol, session, access, checkpoint, and build contracts (2026-10-27); M6.5 debug/monitoring complete (2026-10-28)  
Profile: `stc-2013-oop-utf8-v1`  
Scope: v1 runtime/platform capability; not an IEC 61131-3 language feature.

This document specifies the host/module execution model, the global offset table (GOT), persistent
memory, the module descriptor, the persistent GOT manifest, and the online-change protocol. It
is the normative companion to
[Runtime and Execution](Runtime-and-Execution.md),
[State and RETAIN](State-and-Retain.md),
[I/O and Devices](IO-and-Devices.md), and
[Debug and Monitoring](Debug-and-Monitoring.md). The byte-level keys, descriptors, manifest,
plan, host API, and build-ID formats are fixed in
[GOT Artifacts and Schemas](GOT-Artifacts.md). The resolved decisions are recorded in
[Decisions](../Decisions.md).

**Implementation status (2026-10-25):** M4.5 implements the host/module split, host-owned GOT
and per-field roots, descriptor/manifest pairing, exact-baseline online change, the
load/prepare/activate/commit/rollback/unload state machine, generation pins, process-image
reconfiguration and direct-cell remap, and the thin launcher/embedding host artifacts for the
M4 scalar surface. The byte formats and host API are fixed by
[GOT Artifacts and Schemas](GOT-Artifacts.md); aggregate/FB roots, OOP descriptors and vtables,
and place-descriptor references are M5 extensions of the same model. M6 implements the
user-facing `stc online download/diff` and `stc run --watch` workflow and the local
control/status thread. Candidate validation, load, and prepare run between cycles on the cycle
thread; fully off-thread prepare remains M7. The Rust `Host` API also drives online
prepare/activation directly. M6.5 phase 4 raised the GOT manifest and its binary/JSON
projections to format 2 to carry enum, subrange, and split-aggregate metadata (D-180); the
descriptor, module, state, metadata sidecar, and host ABI formats are unchanged, and a format-1
manifest is rejected rather than upgraded.

## 1. Terms

| Term | Meaning |
| --- | --- |
| Host | The persistent runtime process that owns the cycle loop, GOT, memory, modules, state, I/O, and services |
| Module | A loadable shared library containing one whole generated program version |
| Generation | One loaded module version and its per-generation GOT slot table |
| GOT | Host-owned table of stable cells; generated code reads/writes persistent state through it |
| Cell | A stable host-owned pointer-sized slot holding a storage pointer, function address, or descriptor address |
| Root | A host-owned persistent storage allocation tracked by identity |
| `GotId` | A persisted 128-bit identity for a root, function, type, instance, task, or export |
| Manifest | The persistent identity/layout/lineage artifact paired with a module |
| Activation | The O(1) cycle-boundary switch from the current generation to the prepared generation |
| Cold download | Stop/reinitialize the program and install a new module without preserving running values |
| Online change | Install a compatible new module while preserving persistent state across a cycle boundary |

## 2. Execution model

### 2.1 Host and module split

The v1 deployment model is a persistent host plus a loadable whole-program module. The host is a
long-lived process. A module is a platform shared library (`.dll` on Windows, `.so` on Linux
and macOS) loaded by the host. Generated code never owns persistent storage and never loads
another module.

The host owns:

- the cycle loop and cycle clock;
- the GOT cell table and root allocator;
- the process image and retained-state buffer;
- module loading, descriptors, manifests, and the active baseline;
- task and configuration state;
- the export registry;
- diagnostics, counters, and the M6.5 service/monitor thread class;
- the debug/monitoring protocol.

The module owns only code and version-local read-only data. It may allocate transient memory
through the host service; that memory is freed when the version fails, retires, or unloads.

On Linux GNU and macOS hosts the loader opens a module with
`dlopen(RTLD_NOW | RTLD_LOCAL)`: every import resolves before the first entry point runs, so a
module with an unresolved import fails to load
(a non-fatal module error), and the module's exports stay out of the global symbol scope, so a
retired generation's symbols cannot satisfy a later module's unresolved imports.

### 2.2 Thread classes

| Thread | Responsibility |
| --- | --- |
| Cycle | Latches inputs, sets task guards, executes ST, publishes outputs; the only thread that executes ST or switches generations |
| Control/status (M6) | Accepts local deploy/status requests for `stc run --watch`; queues deploy work and publishes status; never executes ST |
| Loader/prepare (M7 target) | Loads the candidate module, validates it, prepares roots/state, and builds the temp GOT. In M6 validation/load/prepare runs between cycles on the cycle thread; fully off-thread prepare remains M7 |
| Service/monitor (M6.5) | Typed variable access, debug/monitoring, status, diagnostics, and manifest export at the lowered service priority (Windows below-normal; Linux and macOS nice +10, best effort; D-204); implemented by the local debug server and control/status thread classes |

The control and service threads never block the cycle with unbounded locks. They run one priority
class below the cycle thread, which keeps the process default; lower-than-default is advisory and
a container may refuse it (D-204). They use generation pinning/epoch refcounts so a module cannot
unload while a service reader holds a descriptor. Status publication uses lock-free counters,
double-buffered snapshots, and bounded rings. The M6 control channel is local deployment/status
only and is not the M6.5 debug protocol (D-155).

The M6.5 service/monitor thread hosts at most one debug session per host (D-175). While the session
is stopped the cycle is parked in host service ID 13 with the last output image held; the
session's connection still serves typed reads, watches, and status, and accepts writes/forces, but
a second session/connection is rejected with `STC-E-DEBUG-007` and activation is deferred until
the session ends. Debug reads pin the active generation and do not lock the cycle. Running writes
and forces are queued for the cycle boundary. On a `stc-debug/1.1` session a one-shot write
received while stopped is applied by the parked cycle thread inside service 13 before its
response; no debug write is ever applied from the service thread (§10, Debug and Monitoring
§13–§16).

### 2.3 Artifacts

| Artifact | Contents |
| --- | --- |
| `module` | Loadable code, module descriptor, entry points, embedded metadata, no persistent storage |
| `manifest` | Canonical JSON (`.stc-got.json`) plus compact binary (`.stc-got.bin`), generated from one model |
| `exe` | Thin host launcher that loads an adjacent module and manifest |
| `lib` | Embedding host library (static archive or shared library); generated code remains in the separate module |

A module and its manifest are a pair. The module descriptor is a small binding structure for code
addresses, sizes, entry points, and the paired digest. The manifest is the identity/history
artifact. Both are projections of one compiler model; the manifest is not the sole source of code
addresses. [GOT Artifacts and Schemas](GOT-Artifacts.md) §7 and §9 fix the descriptor and manifest
formats; §11.4 defines the pairing check.

## 3. Global offset table

### 3.1 Scope

Every access that can outlive or cross a module version is GOT-indirected:

- persistent roots (including per-field roots);
- user and standard function calls;
- stored function pointers;
- vtable entries and type/object descriptors;
- direct `AT` variable cells (one per variable or field, per generation).

Stack slots, locals, parameters, compiler helpers, intrinsics, and module-owned read-only data are
direct. A module must never store a pointer into its own code or read-only data in a persistent
root.

### 3.2 Cell kinds

| Cell kind | Holds | Written by |
| --- | --- | --- |
| Data | Pointer to host-owned root storage | Host |
| Function | Address of a function implementation in the active module | Host |
| Descriptor | Address of a runtime-owned type/object descriptor or vtable | Host |
| Direct variable | Pointer to the process-image location for an `AT` variable/field | Host |
| Import/helper | Address of a host service entry point | Host |

Generated code reads cells but never writes them. Only the host writes cells under the control
lock during prepare/activation/rollback.

### 3.3 Slot tables

Each module has a per-generation slot table mapping local slot numbers to host cells. Slot numbers
are local and are not stable across builds; `GotId` is the persistent identity. The compiler emits
sorted slot tables so double builds are byte-identical. Generated code may cache the slot-table
pointer and a root storage pointer within a function, but must not cache a cell value across a
cycle boundary.

### 3.4 Host-only writes and allocation

The host provides a narrow internal allocation service (alloc/free) for transient module needs.
It returns stable, zeroed, host-owned blocks. There is no module-requested rebinding of a GOT
cell. User-visible `__NEW`/`__DELETE` is a v2 vendor extension with a separate design.

## 4. Persistent memory

### 4.1 Root allocation

The host allocates persistent roots at load/prepare time. Storage is stable and never moves.
Removed roots are quarantined until restart or explicit reset; their storage is not freed while
any preserved value may refer to it.

### 4.2 Per-field roots and objects

Persistent aggregates are rooted recursively per field. Every persistent field has its own
`GotId`, cell, storage, type identity, and manifest record. A persistent object is a host-owned
record `{ptr typeinfo, [N x ptr] leaf storage addresses}` whose layout is fixed in
[GOT Artifacts](GOT-Artifacts.md) §8.5; its leaf entries are resolved root addresses, never GOT
cell addresses, so a preserved record needs no rebinding. `THIS`, `SUPER`, interfaces, and object
references carry the record handle, not a contiguous struct pointer.

- **Objects:** every persistent object — a global object, a program-instance object field, a
  nested FB/class instance, or an array element object — gets one hidden non-retained `OBJREC`
  root carrying its record. Each class-typed declaration also gets a non-retained `HANDLE` root
  holding the pointer-sized class value; fresh prepare points it at the declaration's owned
  instance record. FB-typed declarations get no handle root and keep their instance state
  inline. The owned instance's field roots keep their declared retention even when the handle is
  later reassigned, so a cold start restores them while prepare re-points the fresh handle.
- **Arrays:** arrays of scalars, strings, or class handles are one root with GEP indexing; arrays
  of aggregates recurse per element. An array of classes is an array of handles with one owned
  instance, one record, and one set of field roots per element.
- **Strings:** one root per string value, with length and data internal to the root; no
  per-character roots.
- **`OVERLAP`:** one atomic root with aliasing typed views; per-field online change of overlap
  internals requires reset or cold.
- **Value assignment:** FB values copy per field into destination roots and preserve destination
  object identity. Class `:=` copies the handle (sema's reference assignment) and can orphan the
  destination's owned instance, which static memory keeps rooted. Assignment through a
  dereferenced `Object` reference copies state into the referenced object. A record leaf is a
  resolved storage address and is never copied as a storage pointer into another root.

### 4.3 Identity and keys

The current key is the normalized qualified path/signature used to find a declaration in source.
The `GotId` is the persistent identity recorded in the manifest and matched by the runtime.
Tracked renames and moves change the current key while retaining the `GotId`. New declarations
get new IDs; removed entries retire; a reintroduced retired key gets a new ID unless explicitly
reused. Data/type IDs exclude the current type/layout so layout changes remain trackable;
function IDs include the signature.

## 5. Module lifecycle

### 5.1 States

| State | Meaning |
| --- | --- |
| Loaded | Platform loader mapped the module; descriptor not yet trusted |
| Validated | Descriptor, ABI, target, metadata, and manifest pairing passed |
| Attached | Module received the host API table and its GOT context |
| Prepared | Candidate roots/state prepared and temp GOT built (M6: between cycles on the cycle thread; M7 target: loader thread) |
| Active | Module is the current generation at a cycle boundary |
| Retired | Replaced, inside the rollback/grace window |
| Unloaded | Platform unload completed off-thread |

### 5.2 Entry points

A module exports attach, prepare, cycle, shutdown, and detach entry points plus its descriptor.
The exact names and signatures are part of host ABI 2. A module that fails validation is never
attached. Load failures and rejected modules are non-fatal to the host.

### 5.3 Prepare

The host loads the candidate, validates it, checks the manifest baseline, allocates new roots,
copies preserved values under the preservation rules, builds the temp GOT, and records the
candidate plan. In M6 this work runs between cycles on the cycle thread so ST is never
re-entered; fully off-thread loader/prepare remains an M7 hardening item. Prepared code may run
initialization logic with its own temp GOT context but must not publish outputs or mutate the
active generation.

## 6. Activation, commit, rollback, unload

### 6.1 Double-buffered GOT

The host maintains a normal GOT and a temp GOT. The temp GOT contains:

- shared preserved-root cells (same storage as the normal GOT);
- new-root cells for the candidate;
- all function cells bound to the candidate module;
- descriptor/vtable cells for the candidate.

The active generation points at one GOT. The switch is an O(1) pointer swap at a cycle boundary.

### 6.2 Boundary rule

Activation occurs after the old generation completes its cycle and publishes outputs, before the
next input latch. The old version must complete whole cycles only. The new version starts at the
next cycle start with fresh inputs. The clock is continuous across the swap.

### 6.3 Commit and rollback

The previous generation is retained for one successful cycle. If the new generation traps or
fails during that cycle, the host switches back to the previous GOT and module, records the
failure, and keeps the old generation active. A successful cycle commits the new generation;
rollback after commit is another online change or a cold download. The switch and rollback are
bounded; validation and copying are off-thread.

### 6.4 Unload

After commit and a grace period that covers in-flight service readers and debug pins, the host
unloads the retired module off-thread. Cells remain host-owned. A module is never unloaded while
a generation-pinned reader holds a reference to it.

## 7. Persistent GOT manifest

### 7.1 Format

The manifest has two projections generated from one model:

- `.stc-got.json` — canonical JSON for tooling, download, inspection, and cross-developer use;
- `.stc-got.bin` — compact binary for runtime loading.

Both carry a format version and integrity digest. The runtime caches the parsed active record and
does not reparse on every cycle. Artifact size and load cost are measured on a representative
large program; there is no hard size cap in v1. The canonical encodings, section layout, table
ordering, and digest derivations are normative in
[GOT Artifacts and Schemas](GOT-Artifacts.md) §2 and §9.

### 7.2 Content

- header: format version, profile, target triple, ABI version, build ID, parent build ID/digest;
- identity records: `GotId`, current key, kind, scope, owner, signature/type/layout references;
- layout records: per-field paths, offsets, sizes, type keys, array/string/`OVERLAP` shape;
- function/method/FB-body/standard-FB records;
- type/descriptor/vtable records;
- format-2 type metadata: enum member sets and subrange bounds;
- format-2 aggregate shapes for split parent resolution (type and configured-program shapes);
- instance/task/export records;
- current slot mappings and cell kinds;
- online-change plan and compatibility classification;
- quarantine/retirement history;
- integrity digests.

The manifest contains no runtime values. Values remain in host memory and the retained-state
file.

### 7.3 Identity and history

`GotId`s are content-derived 128-bit identities from scope/name/kind, with collision checking.
The manifest records lineage and tracked renames/moves. A build without the active baseline, or
with a baseline that is not exactly current, is a cold-layout build and the runtime requires a
cold download. `stc rename` and the VS Code tracked editor rename persist the same mappings in the
committed `stc.renames.toml` history ([CLI and Manifest](CLI-and-Manifest.md) §3.1) and append it
only after the edit is applied; builds merge that history with CLI `--rename` entries before
identity matching. The standard, history-free `textDocument/rename` does not write history, so a
non-tracked client that renames an identity-bearing declaration leaves the old identity removed
and the new one allocated; the next online candidate rejects or resets that root. A
selected-configuration rename writes no history because it has no GOT identity, but the
configuration name appears in task-guard root keys, so it can change guard identities and force a
cold download. Identity preservation is best-effort: a rename that cannot preserve identity still
applies as a normal rename and warns. The history changes only the rename maps, not the manifest
format. One rename is not online-preservable even with history: a field rename inside a
`FUNCTION_BLOCK` or `CLASS` changes the owner type's `TYPEINFO` descriptor layout hash, and prepare
refuses a changed descriptor shape while a live object depends on it (D-151). The candidate build
rejects it with `STC-E-ONLINE-001`, the active generation is kept, and the next download is cold;
rename-aware descriptor comparison is future work ([FutureWishlist](../../FutureWishlist.md)).

Manifest format 2 covers the type metadata and aggregate shapes in the catalog digest and build
ID. A metadata change that leaves every identity and root layout unchanged can still be an
online candidate against an exact format-2 parent, but the candidate's build ID differs and the
runtime loads the new metadata as part of the candidate manifest; it is never merged into the
active manifest. A format-1 manifest has no such metadata, so it is rejected at decode and the
only permitted path is cold download. An active manifest persisted in either projection must
decode to the same format-2 value before it can serve as a baseline.

### 7.4 Storage, download, and security

The runtime stores the active manifest in its state directory and beside the installed module.
Immutable versioned module files carry a manifest sidecar; a current pointer selects the active
pair. The active copy is authoritative. A downloaded manifest is untrusted parsed data: validate
every field and digest, access-control the export because layout data reveals program structure,
and never execute manifest content. V1 download is local host API/CLI file export; there is no
network deployment protocol.

## 8. Compatibility and preservation

### 8.1 Preservation rules

A root is preserved when its `GotId` is present in the active manifest and its type key, layout
hash, size, and target match. New roots are initialized exactly once. Removed roots are
quarantined and recorded as retired. Initializers apply only to new roots; changed initializers
on preserved roots are ignored.

For FB fields the manifest records the effective initializer selected for
each leaf (D-131). If an existing instance keeps a field whose initializer
changed, `STC-W-ONLINE-002` identifies that preserved root. A new instance of
the same FB receives the new default during prepare. If its first cycle
traps, rollback removes the candidate's fresh roots. Retrying preparation
initializes those roots again. Restoring the previous generation does not
promise to undo arbitrary ST writes to shared storage.
See the [compiled swap regression](../../crates/stc-driver/tests/online_cli.rs).

### 8.2 Changes in v1

| Change | Result |
| --- | --- |
| Code-only change | Online change |
| Field add/remove/reorder | Per-field preserve/drop |
| Tracked field/namespace/package rename or move | Preserve under the old `GotId` |
| Untracked field removal/rename | Diagnostic; explicit allow or cold |
| Field type change, string capacity, array/`OVERLAP` layout | Reset affected root or cold; no field-layout migration |
| Task/resource topology change | Cold download |
| Profile/target/ABI change | Cold download |
| Missing/invalid/unpaired/stale baseline | Cold download |

### 8.3 OOP and interfaces

Class/FB TYPEINFO and class VTABLE records are runtime-owned and keep stable addresses across
compatible swaps. VTABLE entries are host function cells, not raw code, so activation rebinds a
new generation's cells without rewriting a table. A class/FB TYPEINFO's interface map holds the
per-(object type, interface) vtables; inherited interface-map indices stay fixed, so a preserved
interface value or class handle remains valid and an upcast index computed from a static type
still resolves on a derived runtime object. Prepare builds shadow descriptor contents, and
activation patches method cells and interface maps under the cycle boundary (D-151).

Preserved interfaces and class handles survive a compatible swap because the records they refer
to are stable. A descriptor shape change (kind, owner, type key, layout hash, size, align,
vtable shape) rejects while any live instance or interface depends on it, and removing a target
type while a live handle or interface depends on it also rejects, so dispatch can never reach
retired code. A live handle to a removed instance is quarantined rather than freed; rollback
releases fresh records and handles. Hidden `HANDLE`/`OBJREC` roots and descriptor records are
non-retained, so the retained-state payload never contains a record or handle pointer; the owned
instance's field roots are ordinary retained leaves. `REF_TO` values use place descriptors and
are remapped by identity/offset; an `Object` descriptor carries the record handle and TYPEINFO
pointer, and `Stack` descriptors never outlive the call. Phase 4b.6 verifies this contract with
compiler-produced modules: a preserved interface value and class handle keep their record,
handle, TYPEINFO, VTABLE, and per-pair vtable addresses across a warm swap, the next cycle
dispatches through the patched pair to the new method cells, a fresh record and handle are
initialized once at prepare and released on rollback, and a vtable-shape change is rejected
against the active baseline.

### 8.4 State and cold download

Online attach skips the retained-state file load because in-memory state wins. The state file
keeps its existing layout-hash policy for restarts. A cold download stops/reinitializes the
program: non-retained state takes defaults, `RETAIN` values are restored only under the existing
compatibility policy, and transient allocations are not preserved. V1 does not migrate retained
state by `GotId`; a later state format may do so.

## 9. References and `POINTER TO`

Persistent-capable `REF_TO` values are place descriptors:

```text
Null
Root   { got_id, offset, type_key }
Direct { direct_id | area, offset, type_key }
Stack  { frame_id, offset, type_key }
Object { handle, descriptor }
```

`REF(place)` produces the same descriptor directly. An `Object` descriptor's `descriptor` field
is the object's TYPEINFO pointer, so dereference, assignment, and attempts use object semantics
rather than the variable's handle storage. Pointer→`REF_TO` conversion is validated by the host
resolver against active roots/process-image ranges and manifest layout descriptors; an invalid
conversion yields `NULL`, and dereferencing `NULL` traps. `REF_TO`→interface is allowed only for
class/FB object references with a descriptor check. Interfaces are nullable.

`POINTER TO` is a distinct transient-only `STC-POINTER` extension: full typed arithmetic,
indexing, `SIZEOF` for contiguous values, pointer parameters/results, null-dereference traps, and
documented dangling behavior. Pointer storage is transient, including pointer fields inside
transient aggregates; persistent pointer roots/fields are rejected. Pointer→object/interface and
pointer↔integer conversions are not allowed; explicit `POINTER TO`↔`REF_TO` casts are validated
by the host resolver.

## 10. Threads, services, and diagnostics

M6.5 service/monitor threads use typed path/`GotId` access, not raw memory. They run at the
lowered service priority (D-204): one operating-system class below the default-priority cycle
thread, best effort on Linux and macOS. Reads are generation-pinned and do not lock the cycle.
Writes and forcing are queued for cycle-boundary application. A write queued across a swap does
not migrate: the swap ends the session and discards it. A write that is
re-resolved at a boundary against a removed field or changed layout is rejected with
`STC-E-DEBUG-010` and is never retargeted to removed storage.

Every generation swap ends the debug session with `STC-E-DEBUG-019`: breakpoints, watches, queued
writes, and forces are cleared, and a pending activation aborts any stop. The cycle resumes on the
new generation; the client reconnects explicitly and re-binds targets against the new build. Debug
pins delay unload only until released; they never prevent or roll back a committed swap. A swap
while stopped does not preserve the stopped frame, locals, or stack.

The host exposes active/retired build IDs, catalog summary, compatibility state, quarantine list,
and the last rejection. Diagnostics use stable `MODULE`, `MANIFEST`, `ABI`, and `ONLINE` families.
Online-change load-time diagnostics are primary; source warnings are added only for constructs
with no safe runtime rule. The M6 control/deploy additions are `STC-E-ONLINE-007` (control
channel unavailable or unauthorized), `STC-E-ONLINE-008` (deploy rejected), and `STC-E-ONLINE-009`
(active manifest unavailable for download/diff); the compatibility-report generic warning is
`STC-W-ONLINE-007` (`STC-W-ONLINE-002` remains the initializer warning).

## 11. ABI and versioning

Host ABI 2 is a versioned struct (`abi_version` plus `struct_size`, additive within a major).
M4 code-linked artifacts and ABI 1 are not loadable. The module descriptor, manifest format, and
runtime state layout are versioned separately: descriptor/module format 1 and state layout v1 are
unchanged, while the GOT manifest and its binary/JSON projections are format 2 from M6.5 phase 4
(D-180). A descriptor's `manifest_format` field must equal the paired manifest's outer format, so
a format-1 descriptor/manifest pair is rejected on the cold-download path instead of being
reinterpreted. Type metadata and aggregate records are part of the catalog digest and build ID.
A failed compatibility check rejects the candidate before activation. The exact host API table,
service IDs, entry-point signatures, trap boundary, and module descriptor layout are fixed in
[GOT Artifacts and Schemas](GOT-Artifacts.md) §7–§8;
minor 1 is implemented, and M6 appends only service ID 12 (`set_cycle_time_ns(int64_t)`) as
minor 2 for test builds. No debug service was added in M6; M6.5 appended service ID 13
(`debug_check(uint32_t checkpoint_id, uint32_t span_id)`) as minor 3; module-facing debug support
is limited to that service and the checkpoint table lives in the metadata sidecar, not in the
module or descriptor (D-177). Hook-emitting debug modules require minor 3, test builds remain
minor 2 and hook-free, and hook-free debug/release modules require minor 1.

## 12. Definition of done

- A code-only change, field add/remove, and tracked move deploy online on Windows, Linux, and
  macOS with preserved compatible state. A field rename inside a class/FB type is rejected with
  `STC-E-ONLINE-001` and needs a cold download (§7.3).
- An incompatible change is rejected or requires an explicit reset; a missing/stale/corrupt
  baseline forces a tested cold download.
- The cycle-boundary switch is O(1); activation and unload are off-thread, M6 prepares the
  candidate between cycles, and bounded maintenance jitter is an M7 hardening item.
- Generated code contains no persistent raw pointers and no module-owned persistent storage.
- Double builds produce byte-identical modules and manifests; the active manifest can be
  downloaded and used as the next build baseline.
- Hot-swap, manifest, cold-download, rollback, and descriptor tests run in CI on all five
  native hosts.
- Debug reads and boundary-queued writes/forces respect generation pins; a swap ends the session
  with `STC-E-DEBUG-019` and leaves no force, watch, breakpoint, or queued write behind; the
  debug protocol, checkpoint table, and minor-3 service pass the protocol/ABI tests in the debug
  CI job.

## 13. Non-goals and safety

- No per-function hot patching, ancestor/partial-baseline matching, merge, or rebase.
- No field-layout migration, resizing, or pointer translation in v1.
- No network deployment protocol, multi-user scheduling, or remote UI in v1.
- No safety claim. `stc` can control real machinery, but it is not a safety PLC and is not
  responsible for safety in any way; safety must be provided by a separate system and machine
  design as required by law and regulation.
  Debug sessions may hold outputs indefinitely and forced values may be saved on a normal
  shutdown when they override a `RETAIN` root (`STC-W-DEBUG-005`); no automatic fail-safe is
  provided, and all forces are cleared at session end or swap.

## 14. Related documents

- [Runtime and Execution](Runtime-and-Execution.md) — host loop, ABI, services.
- [State and RETAIN](State-and-Retain.md) — state file and cold/warm policy.
- [I/O and Devices](IO-and-Devices.md) — process image and direct variables.
- [CLI and Manifest](CLI-and-Manifest.md) — commands, options, and project tables.
- [Debug and Monitoring](Debug-and-Monitoring.md) — typed access and debug guarantees.
- [Testing and Verification](Testing-and-Verification.md) — hot-swap and manifest test levels.
