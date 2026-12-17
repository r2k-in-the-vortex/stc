# I/O Routing and Backends

Status: WL-5.2 phase 0 contract lock (2026-10-31); the WL-5.2 EtherCAT implementation and
hardware evidence are complete (2026-11-01); the WL-5.1 Modbus TCP server implementation and
evidence are complete (2026-11-02); WL-7 Phase 0 added a marked EtherCAT per-device startup/mismatch,
status-layout-2 and shim-ABI-2 amendment (accepted 2026-11-21, implementation pending,
D-277/D-278/D-279), plus the stable diagnostic families and emission rules (accepted 2026-11-23,
D-280); WL-7 Phase 0 was approved 2026-11-23 and implementation is pending

Profile: `stc-2013-oop-utf8-v1`  
Related: [I/O and Devices](IO-and-Devices.md), [Runtime and Execution](Runtime-and-Execution.md),
[CLI and Manifest](CLI-and-Manifest.md), [Online Change and GOT](Online-Change-and-GOT.md),
[Architecture](Architecture.md), [WL-5.2 report](../Verification/EtherCAT-Host.md),
[Decisions](../Decisions.md), [v2.0.0 release notes](../../RELEASE-NOTES.md)

## 1. Scope and authority

This document fixes the v2.0.0 hardware-I/O contract: the machine-profile schema and selection,
the route graph, the multi-backend coordinator, the EtherCAT status device, transparent fault and
recovery behavior, online-change compatibility, and the evidence sequencing for the backend
campaign. WL-5.2 implements the EtherCAT backend; WL-5.1 implements the Modbus TCP server
backend under the same coordinator contract (§4.5), and the MQTT client under the same contract
(§4.6).

The accepted decisions and their rationale are in [Decisions](../Decisions.md) §2, WL-5.2
EtherCAT decisions D-211–D-228 and WL-5.1 Modbus TCP decisions D-229–D-243. This document
records the resulting contract and fixes the schema. If implementation finds a conflict, the
decision register is amended first and this document follows.

The v1 backends (`null`, `memory`, `file`) and the v1 binding precedence remain as specified in
[I/O and Devices](IO-and-Devices.md) and [CLI and Manifest](CLI-and-Manifest.md). The contract
here is additive: a project without hardware devices behaves exactly as in v1.

Protocol details stay out of the language and compiler. The compiler validates the manifest and
the selected profile only; it does not interpret EtherCAT PDOs, sync managers, IgH calls, or
Modbus function codes.

## 2. Machine profiles and `[io].config`

### 2.1 Selection and embedding

- There is one source-controlled machine profile per machine, for example `io/bench.toml` or
  `io/line1.toml`. The profile contains the backend device configuration and PDO map for every
  data device on that machine, plus the `[[routes]]` table. Read-only status devices
  (`ethercat-status`) have no profile entry.
- The logical device tree and channel descriptors stay in `stc.toml`: device names, `kind`,
  `[[io.devices.channels]]` names, directions, and widths. The profile references devices by
  name; it does not redefine the logical tree.
- `[io].config` selects exactly one profile per build. The value is a path relative to the
  project root and must stay inside the project root. A missing file, a path escape, or a TOML
  parse error fails the build.
- The compiler canonicalizes the selected profile, resolves its route endpoints against the
  program and the device tree, and embeds the profile and the effective routes in
  `<name>.stc-meta.json`. The artifact is self-contained and reproducible; the runtime does not
  read the profile file at run time.
- The compiler emits the effective device tree, the PDO/channel map, and the resolved routes.
  Route validation covers endpoint resolution, fan-in, direction, and width (§3).
- `[io].engineering` optionally names the durable EtherCAT engineering configuration file
  (§2.3). It is relative to the project root, must stay inside it, and is the authoring source
  from which the selected profile's EtherCAT tables are projected. The profile remains the
  compiler-facing file selected by `[io].config`.
- `[io].config` and the route `kind` spellings are fixed by this contract. Metadata JSON key
  names and Rust type names are phase-1 implementation defaults; they do not change this
  contract.

Example selection in `stc.toml`:

```toml
[io]
# A single-backend project may name the hardware backend; a mixed project
# omits backend or leaves it "null" and lets each device's kind select one.
backend = "ethercat"
# Source-controlled machine profile, resolved and embedded at build time.
config = "io/bench.toml"

[[io.devices]]
name = "diewu"
kind = "ethercat"

[[io.devices.channels]]
name = "OUT0"
direction = "output"
width = 1
```

### 2.2 Profile schema

A profile is a TOML document with one `[device.<name>]` table per data device and one top-level
`[[routes]]` array. The profile references devices by their declared name; it does not repeat
the logical tree or the device `kind`. The runtime rejects a profile device name that is not
declared in `stc.toml`, and a declared data device of a hardware backend kind that has neither a
profile entry nor inline `config`. Status devices have no profile entry.

```toml
# io/bench.toml (selected by [io].config; embedded at build time)
[device.diewu]
master = 0
alias = 0
position = 0
vendor = "0x00000b95"
product = "0x00010200"
revision = "0x00000001"
recovery-cycles = 3

[[device.diewu.syncs]]
index = 0
direction = "output"
watchdog = "enable"

[[device.diewu.syncs.pdos]]
index = "0x1a00"

[[device.diewu.syncs.pdos.entries]]
index = "0x3101"
subindex = 1
bits = 8

[[device.diewu.pdo-channels]]
name = "OUT0"
entry = { index = "0x3101", subindex = 1 }
bit = 0

# OUT1..OUT7 use bits 1..7 of 0x3101:01; OUT8..OUT15 use 0x3101:02 bits 0..7.
# IN0..IN15 mirror this on 0x3001:01 (IN0..IN7) and 0x3001:02 (IN8..IN15).

# IN0 fans out to the PLC input and to physical OUT1. OUT0 is driven by
# Main.Out0 through the single-sink binding shorthand in stc.toml.
[[routes]]
source = { kind = "physical-input", device = "diewu", channel = "IN0" }
sinks = [
  { kind = "plc-input", variable = "Main.In0" },
  { kind = "physical-output", device = "diewu", channel = "OUT1" },
]

[[routes]]
source = { kind = "plc-output", variable = "TaskA.Out" }
sinks = [{ kind = "plc-input", variable = "TaskB.In" }]
```

Device table rules:

| Key | Type | Rule |
| --- | --- | --- |
| `master` | integer | Non-negative master index. |
| `alias` | integer | Non-negative slave alias. |
| `position` | integer | Non-negative ring position; distinct per device. |
| `vendor`, `product`, `revision` | integer or hex string | Slave identity; string spellings are accepted for convenience and normalized before comparison. |
| `startup-timeout` | — | **Retired by D-278.** No startup deadline exists; PLC cycles start after master activation. The profile parser rejects `startup-timeout` and `startup_timeout` as a retired key (`STC-E-PROJECT-009`). |
| `recovery-cycles` | integer | Consecutive healthy exchanges required before the stale/fault state clears. |
| `syncs` | array | Sync-manager, PDO, and entry tree, declared in order. |
| `pdo-channels` | array | Logical channel name to PDO entry and start bit. |
| `dc` | table | Optional distributed-clock configuration. |

`[[routes]]` is a top-level array in the same profile, not a key of `[device.<name>]`; §3
defines it.

**WL-7 amendment — identity schema (accepted 2026-11-21; implemented in Phase 5, D-277/D-278).**
For the WL-7 engineering schema, `position` must be unique and dense per master; `vendor`,
`product` and `revision` are required exact values with no wildcard or range; `serial` is an
optional hard runtime check and `alias` remains optional. `startup-timeout` is retired: the
engineering schema rejects it (`STC-E-IO-ETH-025`), and from Phase 6 the profile parser rejects
both spellings as a retired key (`STC-E-PROJECT-009`) with a migration message. A project that
still declares it fails the build instead of silently losing the former deadline; removing the key
changes the effective configuration and follows the cold-download rule (D-267).

The WL-7 profile keys `serial`, `mode` and `startup`, and the optional `width` on
`[[device.<name>.pdo-channels]]`, are parsed by `stc-manifest` and validated offline. `mode`
names the selected mode bundle; `startup` is the projection of the selected mode's ordered startup
operations; `width` narrows a channel to a bit slice that fits beside its `bit` inside the
referenced entry.

- `syncs` mirrors the IgH slave PDO configuration: each `syncs` entry has `index`,
  `direction` (`input` or `output`), and `watchdog` (`enable` or `disable`); each `pdos` entry
  adds a PDO `index`; each `entries` entry adds an `index`, a `subindex`, and a `bits` width.
  Entry order inside a PDO defines the concatenated bit ranges.
- A `pdo-channels` entry resolves through an entry already declared in the same device's
  sync/PDO tree; it cannot name an undeclared entry. Its `bit` must lie inside the entry width.
  For a selected device, the runtime cross-checks that every declared `[[io.devices.channels]]`
  channel maps to exactly one `pdo-channels` entry and every `pdo-channels` entry maps back to a
  declared channel; duplicate or missing mappings are rejected at cold start.
- Device names and channel names are unique in `stc.toml`; that is the compiler's validation
  surface. Slave positions and entry/index/subindex combinations must be unique, and
  overlapping PDO entries or channel bit ranges are rejected at cold start.
- The optional `dc` table carries `assign-activate`, `sync0-cycle`, `sync0-shift`,
  `sync1-cycle`, and `sync1-shift` in the same units as the IgH distributed-clock API.
  `assign-activate` is the vendor-specific `u16` AssignActivate word passed to
  `ecrt_slave_config_dc`; the schema accepts integers in `0..=65535` and rejects booleans,
  strings, and out-of-range values (D-227). Distributed clocks are configured only when
  `assign-activate` is present; without it the device runs free-run. A `dc` table that
  requests synchronization but omits `assign-activate` is `STC-W-IO-ETH-002`. The DIEWU
  profile omits `dc` by owner decision.
- The V2.0.0 profile model is static: an ESI parser, dynamic PDO discovery, and SDO-based device
  configuration are deferred (WL-7). The hand-maintained map is the contract.

#### 2.2.1 Build-time channel and PDO validation

When a profile device declares `pdo-channels`, the build checks every declared
`[[io.devices.channels]]` channel against that post-remap process image and reports
`STC-E-PROJECT-014` for each disagreement:

- **One-to-one mapping.** Every declared channel must map to exactly one `pdo-channels` entry and
every `pdo-channels` entry must map back to a declared channel; a missing or extra mapping is
rejected.
- **Direction.** The sync that owns the channel's entry fixes its direction; a channel declared
`input` under an output sync (or the reverse) is rejected, and a declared `inout` channel is
rejected for EtherCAT.
- **Slice width.** The effective width is the profile's `width` when present and the declared
channel width otherwise; a `width` that narrows a channel to a different slice than `stc.toml`
declares is rejected. EtherCAT slices are 1, 8, 16, 32 or 64 bits wide (D-292).
Each slice addresses the domain buffer directly, so an entry can exceed one
scalar. Multi-bit offsets are byte-aligned relative to the entry. Default
exposure takes the largest fitting scalar first and covers trailing bits
individually. IgH requires the original entry length to fit in 8 bits even
when the application uses only one slice.
- **Entry fit and alignment.** The slice must lie inside its entry and a slice wider than one bit
must start on a byte boundary.
- **Overlap.** Two channels mapped into the same entry must not share a bit range.

Device and channel names are already unique in `stc.toml`, and the profile parser already rejects
a duplicate `pdo-channels` name, an undeclared entry and a slice outside its entry. Validation runs
at build time, needs no hardware and no ESI, and reports at the profile's device table. The runtime
check at cold start (`STC-E-IO-ETH-007`) keeps its meaning for an artifact whose project surface is
not re-validated.

### 2.3 WL-7 engineering configuration

The durable desired configuration is the engineering file named by `[io].engineering`, a JSON
document with protocol `stc-ethercat-config/1`. It is the authoring source: identity, selected
mode, named alternate mode bundles, the canonical PDO configuration with the declared-entry
remap and the constraint facts needed for offline validation, channel exposure, the explicit DC
selection with its factor-resolved effective values, and the ordered generic startup plan. It is
reviewable offline and does not need the ESI to revalidate.

- Identity and position are exact: one dense position per master, exact vendor/product/revision,
  and optional `serial`/`alias` instance checks. Absent means no check; declared means a hard
  check. Neither substitutes for position.
- Exactly one mode bundle is `selected` per device. Alternates are persisted but inert until
  explicitly selected; only the selected mode's PDO/channel/startup/DC projection reaches the
  compiler-facing profile.
- Generic startup operations form one ordered, required plan. Each operation names an object,
  an explicit value type, an explicit 8/16/32-bit wire width, an explicit `preop`/`safeop` state,
  a bounded timeout and a verification policy (`none`, `best-effort`, `required`). Values are typed
  at parse time and stored with an unambiguous spelling, so an unsigned `8` and a float `8.0` never
  alias. An operation that
  addresses PDO assignment or mapping objects is rejected (`STC-E-IO-ETH-020`); PDO configuration
  is applied only through the native PDO path.
- The former fatal `startup-timeout` device field is retired from this schema. `startup-timeout`
  and `startup_timeout` are rejected wherever they appear (`STC-E-IO-ETH-025`).
- A missing or unreadable engineering file is `STC-E-IO-ETH-026`; schema, identity and semantic
  errors are reported with the offending device and key. The same code covers a failure to write
  the canonical form.

Serialization is deterministic: objects are emitted with sorted keys, newline-separated, and an
unedited load/save is byte-identical. `stc ethercat config save` writes that canonical form.
`stc ethercat config project [--out <file>]` emits the compiler-facing profile text for the
selected modes, and `stc ethercat config validate --profile <file>` cross-checks that projection
against the engineering file, reporting `matches` or the differing fields.

Comparison with observed state is policy-free. `stc ethercat config diff --observed-config
<file>` compares a recorded observation (`stc-ethercat-observed/1`) and reports each check as
`match`, `different`, `unverified` or `not applicable`; it exits non-zero when the configuration
differs and never rewrites identity or topology. `stc ethercat config capture <out> --object
<position>:<index>[:<subindex>]` copies selected observed values into a new engineering file as
explicit startup operations, leaving the source untouched. `stc ethercat sdo save-startup`
persists one commissioning value into the selected mode only when the engineer asks for it; a live
read or write is never implicitly saved as desired configuration.

Phase 5 consumes recorded observations only. Live identity, PDO and SDO reads through ABI 2, and
therefore live diff and capture, land in Phase 7; until then those commands report the recorded
document they were given.

**Compiler integration (Phase 6).** A project build that sets `[io].engineering` loads that file
and requires `[io].config` as well, because the selected-mode projection is the compiler-facing
device surface: an engineering file without a profile is `STC-E-PROJECT-009`. Every configured
device must be declared in `[[io.devices]]` with `kind = "ethercat"`; a missing or differently
kinded declaration is also `STC-E-PROJECT-009`. The build then validates the document offline with
no ESI resolution — `EngineeringConfiguration::validate` runs with an empty capability resolver, so
only the persisted facts, identity, dense positions and declared-bound channel exposure are
checked — and cross-checks the selected modes' projection against the parsed profile, reporting
each differing device field and the `config project` remedy. A cross-check mismatch is
`STC-E-PROJECT-009` because the profile is stale relative to its authoring source.

A successful build embeds the engineering summary alongside the profile: the project-relative
path, the document protocol, the SHA-256 digest of its canonical text, and per device the name,
position, exact vendor/product/revision, optional serial and alias, the ESI source and digest the
configuration was authored against, and the selected mode name. The digest covers topology,
selection, PDO assignment/mapping and the declared-entry remap, startup operations, DC values,
constraint facts and the ESI reference, so every persisted EtherCAT input reaches the artifact's
effective-configuration hash (§7) and any change forces a cold download (D-267). Compiler
projection is a pure function of the persisted document: no hardware, TwinCAT or vendor ESI
directory is consulted, and the same inputs produce byte-identical metadata.

### 2.4 Precedence

The effective device configuration is resolved field by field with this precedence, highest
first:

1. The selected source profile (`[io].config`).
2. Inline `[io.devices].config` in `stc.toml`.

Inline device `config` remains valid as a default for projects without a profile and for fields
the profile omits. The profile and inline values are embedded in the artifact metadata, so the
deployed artifact does not read a source profile at runtime. Routes always come from the profile
embedded in the artifact.

No runtime configuration override is exposed by the shipped CLI. The formerly documented
`--io-config <path>` diagnostic override is **not implemented**; the CLI parses only `--io` and
`--io-file`, and the embedded profile is authoritative. Likewise, the EtherCAT shim path is not a
flag: the loader reads the `STC_ETHERCAT_LIBRARY` environment variable, falling back to the
default library name. The specification previously described both as flags; this paragraph
records the implemented surface and the gap. WL-5.1 does not add a runtime override (D-243).

## 3. Route graph

### 3.1 Schema

Routes are a directed graph over the shared process image. The table lives in the selected
machine profile under `[[routes]]`, alongside the PDO map; it is not accepted in `stc.toml`. The
existing `[[io.bindings]]` in `stc.toml` remains the single-sink shorthand (§3.3).

A route has exactly one `source` object and a non-empty `sinks` array:

| Object | Kind | Required keys | Meaning |
| --- | --- | --- | --- |
| Source | `physical-input` | `device`, `channel` | A declared physical input channel. |
| Source | `plc-output` | `variable` | A fully qualified direct `%Q` variable. |
| Sink | `plc-input` | `variable` | A fully qualified direct `%I` variable. |
| Sink | `physical-output` | `device`, `channel` | A declared physical output channel. |

The four allowed source-to-sink combinations are:

| Source | Sink | Applied at |
| --- | --- | --- |
| `physical-input` | `plc-input` | Input boundary, after the backend latch. |
| `physical-input` | `physical-output` | Input boundary, after the backend latch (pass-through). |
| `plc-output` | `physical-output` | After the scan, before the backend publish. |
| `plc-output` | `plc-input` | Input boundary of the next scan, with one scan of latency. |

Any other source/sink pairing is rejected. A source object must use `device`/`channel` for a
physical kind and `variable` for a PLC kind; mixing the two spellings, omitting a required key,
or adding an unknown key is invalid.

### 3.2 Direction, width, and mapping rules

- Physical inputs are sources only; physical outputs are sinks only. `%I` variables are sinks
  only; `%Q` variables are sources only. `%M` markers are not route endpoints in v2.0.0.
- A `plc-input` sink must be a direct `%I` variable and a `plc-output` source must be a direct
  `%Q` variable. A non-direct variable, an address in another area, or a `%M` address is
  rejected with `STC-E-IO-BINDING-002`.
- Source and sink widths must be equal. A physical endpoint uses its declared channel `width`
  in bits; a PLC endpoint uses its variable type width. A width mismatch is
  `STC-E-IO-BINDING-002`.
- A physical endpoint must fit inside one PDO entry. Split or multi-entry mappings are out of
  scope for v2.0.0. An 8-, 16-, or 32-bit value must be byte-aligned in the entry and in the
  process image; a 1-bit `BOOL` may use any entry bit.
- Every endpoint must resolve: the device must be declared, the channel must be declared with
  the matching direction, and the variable must exist with a direct address. An unresolved
  endpoint is `STC-E-IO-BINDING-002`. A route that names a device whose `kind` has no registered
  backend is rejected at cold start with `STC-E-IO-BINDING-003`.
- The compiler validates the effective route graph against the program and the declared device
  tree. The runtime revalidates physical route source/sink representation and the bound image
  ranges at cold start and fails closed; it never substitutes an unrouted value for a physical
  endpoint.

### 3.3 Fan-out, fan-in, and bindings

- A source may fan out to many sinks, either as multiple entries in one `sinks` array or across
  routes. A physical input may drive both a PLC input and a physical output in the same scan.
- Each sink has exactly one source. Two sources claiming the same PLC input or physical output
  are fan-in and are rejected with `STC-E-IO-BINDING-001`. The compiler rejects it at build
  time; the runtime revalidates and rejects it at cold start.
- The compiler emits the effective graph, and the runtime also rejects duplicate sink claims
  across bindings and routes. Binding and route claims are one namespace: a project binding and
  a route that write the same physical output conflict.
- `[[io.bindings]]` is the single-sink shorthand: `variable` + `device`/`channel` + `direction`
  is equivalent to a route with one source and one sink. Its precedence over pragmas and raw
  addresses is unchanged ([I/O and Devices](IO-and-Devices.md) §4).
- In a project that selects a machine profile, an unrouted direct `%I` variable is a warning, not
  an error. It keeps its declared/default input value, and the compiler emits
  `STC-W-IO-ROUTE-001` naming the variable and its effective default. The runtime keeps the same
  default in the process image. A `%I` variable is routed when a binding supplies its
  `device`/`channel` shorthand or when it is the `plc-input` sink of a route.
- In the same project, an unrouted direct `%Q` variable is a warning: its value is discarded and
  the compiler emits `STC-W-IO-ROUTE-002` naming the variable. A `%Q` variable is routed when a
  binding supplies its `device`/`channel` shorthand or when it is the `plc-output` source of a
  route. These warnings do not apply to a project without a profile, which has no route graph and
  keeps v1 behavior.
- Fan-in remains `STC-E-IO-BINDING-001`; an unrouted variable is never accepted as a second
  source for an already claimed sink.
- Route cycles are allowed. They are resolved by the one-scan PLC→PLC buffer described in
  §3.4 and produce no warning; a cycle is expected behavior, not a configuration error.

### 3.4 Timing and cross-backend routes

- Physical-input routes are applied after every backend has latched and after the global input
  defaults have been applied to unbound areas. That is the same scan's input image, so a
  pass-through output is published in the same cycle.
- PLC-output→physical-output routes are applied after the scan and before the backend publish,
  so the physical output carries the scan's value in the same cycle.
- PLC→PLC routes are staged from their `%Q` sources after the scan and applied to their `%I`
  sinks at the next input boundary. This adds exactly one scan of latency and makes every route
  cycle well-defined.
- Cross-backend routes are allowed because every route operates on the shared process image. A
  Modbus input may drive an EtherCAT output, or the reverse, without either backend knowing
  about the other. The coordinator, not a backend, applies the route.
- A route carries the values that are in the image. If a backend is faulted, its bound inputs
  are stale and its bound outputs are unchanged (§6); the route does not silently substitute,
  suppress, or rewrite data.

## 4. Multi-backend coordinator

### 4.1 Device dispatch and registry

Hardware backends are selected per device `kind`, not by one global selector:

- Each declared device's `kind` resolves to a registered backend instance at cold start.
  Devices of the same kind share one backend instance; the instance owns only those devices and
  their bindings.
- `[io].backend` and `--io` remain the default for unbound image areas and for projects without
  hardware devices. They do not constrain the number of device backends. A single-backend
  project is a project whose devices share one kind, not a separate runtime path.
- WL-5.2 registers the kinds `ethercat` and `ethercat-status`; both are served by the same
  EtherCAT backend instance, so the status device reads the same master and slave state as the
  data devices. WL-5.1 registers `modbus-tcp` and `modbus-tcp-status` as one Modbus TCP server
  backend instance (§4.5); there is no `modbus` or global `[io].backend = "modbus-tcp"` spelling.
- A device whose `kind` has no registered backend is a cold-start error; the run never begins.
- A declared device of a registered kind is configured by default even when it has no bindings,
  so its health is visible; its unbound output entries are zeroed at configuration time. A
  backend may define an explicit opt-out for unused devices.
- When `[io].backend` names a hardware backend, the coordinator uses the `null` behavior for
  unbound image areas; the hardware instances handle their bound ranges.

### 4.2 Backend interface

The coordinator-facing interface is a backend-neutral Rust trait in `stc-runtime`. Exact type
names are a phase-1 default; this shape is the contract WL-5.1 builds against:

```rust
// Shape only; no protocol type crosses this interface.
trait DeviceBackend {
    fn cold_start(&mut self, config: &BackendConfig) -> Result<(), Error>;
    fn latch_inputs(&mut self, image: &mut ProcessImage) -> Result<(), Error>;
    fn publish_outputs(&mut self, image: &ProcessImage) -> Result<(), Error>;
    fn status(&self) -> BackendStatus;
    fn shutdown(&mut self) -> Result<(), Error>;
}
```

- No EtherCAT, Modbus, or other protocol type crosses the interface. The coordinator does not
  know what a PDO, a sync manager, or a Modbus register is.
- `latch_inputs` writes only the instance's bound `%I` ranges and its status-device block.
  `publish_outputs` reads only the instance's bound `%Q` ranges. The coordinator applies routes,
  never a backend.
- `status` returns a per-backend summary for the launcher's verbose status output
  (`stc run -v`): backend name, device count, state, exchange and fault counters, last fault,
  and the configuration hash. The control `Status` JSON does not include I/O reports in
  v2.0.0; the verbose launcher output is the implemented operator surface. A second backend
  adds its own entry without changing the EtherCAT fields.
- A runtime failure reports a fault status and does not abort the run. Backends are not
  safety-rated and do not implement a fail-safe output state.

### 4.3 Cycle-boundary order

The coordinator owns one shared process image and applies this order deterministically:

1. **Cold start.** Parse metadata; resolve each device `kind` to a backend instance; group
   bindings, physical sinks, and routes by device; call `cold_start` for every instance in
   device declaration order. The run does not begin until every instance reports ready or its
   startup timeout fails the run.
2. **Input boundary.** Apply the global input defaults to unbound areas; call each instance's
   `latch_inputs` in device declaration order; apply physical-input→`plc-input` and
   physical-input→physical-output routes; apply the buffered PLC→PLC sources to their `%I`
   sinks.
3. **After the scan.** Apply `plc-output`→physical-output routes; stage the PLC→PLC route
   sources; call each instance's `publish_outputs` in the same declaration order; apply the
   global output behavior to unbound areas.
4. **Shutdown.** Call `shutdown` for every instance in reverse declaration order.

The order is device declaration order for start, latch, and publish, and its reverse for
shutdown. It is deterministic and is covered by coordinator tests.

### 4.4 Conflicts and isolation

- Bound image ranges are disjoint across devices and backends. Overlapping claims, fan-in, and
  a route or binding that names a sink already claimed by another source are rejected at cold
  start; a conflicting configuration fails closed.
- Fault state is per backend. One backend's fault does not alter another backend's data, and
  the aggregate status reports every backend.
- A partial cold start is never left running: if one backend fails to start, the coordinator
  shuts down the instances already started in reverse order and fails the run. The failure is
  fatal with a clear diagnostic and no PLC outputs are published.
- Output publication runs on every cycle attempt, including a rolled-back or faulted cycle, so
  a fieldbus watchdog is not tripped by a missing frame. The values sent are the PLC's values,
  unchanged.

**WL-7 amendment — EtherCAT cold start and per-device isolation (accepted 2026-11-21;
implementation pending, D-277/D-278).** For the EtherCAT backend, `cold_start` completes when the
master is open and activated, not when every configured slave is configured or in OP. The instance
still reports ready as a backend; a missing, mismatched or failed slave is a device-scoped runtime
condition and does not fail the run. `startup-timeout` is retired and no startup deadline fails the
run. Identity comparison happens before any configuration write, so a mismatched device receives no
configuration data. The coordinator's all-backend startup rule, partial-start rollback and fault
isolation are unchanged; this amendment scopes only the EtherCAT backend's definition of a ready
start and the per-device consequence of a slave failure.

**WL-7 amendment — shim ABI 2 (accepted 2026-11-21; implementation pending, D-279).** The EtherCAT
backend's project-owned shim moves to ABI 2 as the only supported ABI. ABI 1 is retired with no dual
loader, fallback or legacy verification-unavailable path; a library that fails the ABI 2 handshake
is rejected with an explicit diagnostic. ABI 2 carries forward the lifecycle, configuration,
registration, status and cycle surface the backend needs and adds position-authoritative
identity/discovery, PDO configuration/read-back, SDO upload/download and startup-SDO queuing, DC
read-back where supported, per-device domain/WC status, capability reporting and structured results.
The shim reports facts and capabilities only; the Rust backend computes `match`/`unverified`/`stale`.
SDO Information is attempted, and an IgH capability gap is reported while the ESI-only view remains
usable. The coordinator contract, `DeviceBackend` trait and fixed process image are unchanged.

### 4.5 Modbus TCP backend contract

WL-5.1 implements a Modbus TCP **server** backend in
`crates/stc-runtime/src/io_modbus_tcp.rs`. It uses `std::net` and `std::thread` only: no new
crate, optional artifact, host prerequisite, or C shim. The coordinator, `DeviceBackend` trait,
cycle order, route graph, configuration hash, EtherCAT backend, and host ABI are unchanged.
Device `kind` dispatch selects the backend, exactly as for EtherCAT.

#### 4.5.1 Kinds and profile schema

- `kind = "modbus-tcp"` is a data device. One backend instance serves every Modbus data device
  and status device in the project.
- `kind = "modbus-tcp-status"` is the optional read-only status device (§4.5.6).
- There is no `[io].backend = "modbus-tcp"`, no `--io` value, and no `[test] io` value. A
  Modbus-only project omits `[io].backend` or leaves it `null`; unbound image areas keep the
  null behavior (D-241).
- A `modbus-tcp` data device has no inline addressing. Its configuration is the selected
  machine profile, and the profile must map every declared channel. There is no profile-less or
  runtime-override bind path (D-243).

Profile keys for `[device.<name>]`:

| Key | Required | Meaning |
| --- | --- | --- |
| `bind` | yes | Non-empty TOML array of literal `"ip:port"` strings; one listener per entry. IPv6 uses `[address]:port`. Hostnames are rejected. Port 0 is allowed and gets an ephemeral port. |
| `unit` | no | 1..=247. When present, a request for another unit id returns exception 0x0B. When absent, the unit id is accepted and echoed. One unit applies to all binds of the server. |
| `max-connections` | no | Total across all binds; default 8, range 1..=128. At the limit a new connection is accepted and closed immediately. |
| `idle-timeout` | no | Positive duration; default 60 s. Closes a connection with no complete request for the interval, including a partial frame. |
| `word-order` | no | Device default for 32/64-bit register channels: `high-first` (default) or `low-first`. |
| `[[device.<name>.channels]]` | yes | One entry per declared channel: `name`, `table`, zero-based `address`, optional `byte` for 8-bit register channels, optional per-channel `word-order`. |

`table` is `coil`, `discrete-input`, `holding-register`, or `input-register`. `byte` is `low`
(default) or `high` and is valid only for 8-bit register channels. A per-channel `word-order`
accepts `high-first`, `low-first`, `abcd`, `cdab`, `dcba`, `badc`, or an integer permutation
list of length `width/8`. Duplicate channel names, undeclared names, missing mappings,
width/table mismatches, overlapping spans, and out-of-range spans fail closed. The only allowed
overlap is a low/high 8-bit pair sharing one register.

Reduced example:

```toml
[device.modbus0]
bind = ["192.168.1.7:15020", "192.168.2.7:567"]
unit = 1
max-connections = 8
idle-timeout = "60s"
word-order = "high-first"

[[device.modbus0.channels]]
name = "CoilIn0"
table = "coil"
address = 0

[[device.modbus0.channels]]
name = "DwordIn0"
table = "holding-register"
address = 20
word-order = "dcba"

[[device.modbus0.channels]]
name = "LwordOut0"
table = "input-register"
address = 30
word-order = [6, 7, 4, 5, 2, 3, 0, 1]
```

A `modbus-tcp` device rejects EtherCAT keys (`master`, `syncs`, `pdo-channels`, `dc`, and the
identity/startup keys) with `STC-E-IO-MODTCP-001`. The compiler validates profile structure and
reports structural errors as `STC-E-PROJECT-009`; the runtime validates semantics with the
Modbus codes in §4.5.7.

#### 4.5.2 Zero-based addressing and mapping

The four Modbus tables are independent address spaces, and **every address in the profile and
on the wire is zero-based**:

| Table | First element | `address = 0` | `address = 1` | `address = 1024` | Functions |
| --- | --- | --- | --- | --- | --- |
| `coil` | first coil | vendor 00001 | vendor 00002 | vendor 01025 | FC1 read; FC5/FC15 write |
| `discrete-input` | first input | vendor 10001 | vendor 10002 | vendor 11025 | FC2 read only |
| `input-register` | first register | vendor 30001 | vendor 30002 | vendor 31025 | FC4 read only |
| `holding-register` | first register | vendor 40001 | vendor 40002 | vendor 41025 | FC3 read; FC6/FC16 write |

Vendor reference numbers are one-based and must be converted by subtracting one before they are
written as `address`. For example vendor holding register `40021` is `address = 20`; a 32-bit
channel there covers addresses 20..21 (vendor `40021..40022`). The configured address is placed
directly into the PDU; no layer adds or subtracts one. The profile never accepts vendor
notation, and documentation labels one-based values only as vendor reference numbers.

Direction and width:

| Table | `input` channel (client → PLC) | `output` channel (PLC → client) |
| --- | --- | --- |
| `coil` | FC5/FC15 write; FC1 read; latched to `%I` | FC1 read from published `%Q`; writes return 0x02 |
| `discrete-input` | Rejected: no write function | FC2 read from published `%Q` |
| `holding-register` | FC6/FC16 write; FC3 read; latched to `%I` | FC3 read from published `%Q`; writes return 0x02 |
| `input-register` | Rejected: no write function | FC4 read from published `%Q` |

- `coil` and `discrete-input` carry 1-bit `BOOL` channels only.
- `holding-register` and `input-register` carry 8-, 16-, 32-, or 64-bit channels. A boolean in a
  register is a 16-bit channel, not a 1-bit channel.
- A register channel occupies `ceil(width/16)` registers: 1 for 8/16 bits, 2 for 32 bits, and 4
  for 64 bits. The span must fit in the 16-bit address space and must not overlap, except for one
  low/high 8-bit pair.
- An 8-bit channel selects one byte of its register with `byte = "low"` (default) or `"high"`.
  For register value `0x1234`, low is `0x34` and high is `0x12`. A write updates input-claimed
  bytes, preserves output-claimed bytes, and ignores unclaimed bytes; unclaimed bytes read zero.
- A write must cover complete input-mapped channels. FC6 cannot write part of a 32/64-bit
  channel; FC16 must cover the whole span. A partially covered wide channel returns 0x02 and
  applies nothing. A write range containing any unmapped, read-only, or output-only address
  returns 0x02 and applies nothing.
- Reads may address any mapped register, including part of a wider channel; the selected words
  are returned in the configured order. A read range containing an unmapped address returns
  0x02 with no partial data.
- Never-written input channels read zero. Last writer wins between clients.

#### 4.5.3 Byte and word order

Every 16-bit register is big-endian on the wire. The process image is little-endian, and the
backend converts the numeric value rather than raw image bytes. Device `word-order` selects the
default for 32/64-bit channels; a per-channel `word-order` overrides it. Letters A..H denote the
value bytes from most significant to least significant; the table gives wire order from the
lowest register address upward.

| `word-order` | 32-bit wire order | 64-bit wire order | 32-bit index list |
| --- | --- | --- | --- |
| `high-first` | A B C D | A B C D E F G H | `[0, 1, 2, 3]` |
| `low-first` | C D A B | G H E F C D A B | `[2, 3, 0, 1]` |
| `abcd` | A B C D | A B C D E F G H | `[0, 1, 2, 3]` |
| `cdab` | C D A B | C D A B G H E F | `[2, 3, 0, 1]` |
| `dcba` | D C B A | D C B A H G F E | `[3, 2, 1, 0]` |
| `badc` | B A D C | B A D C F E H G | `[1, 0, 3, 2]` |

Named letter forms are 4-byte patterns applied per 32-bit half for 64-bit values. Device
`low-first` at 64 bits reverses all four 16-bit words (GHEFCDAB), while per-channel `cdab` is
the per-half pattern (CDABGHEF). An explicit list is a permutation of `0..n-1`, length 4 or 8,
where 0 is the most significant value byte; duplicates, out-of-range values, and the wrong
length are rejected with `STC-E-IO-MODTCP-001`. Coils and discrete-input bits are packed
LSB-first in responses.

#### 4.5.4 Binds, connections, and the cycle boundary

- `bind` is required and explicit; there is no wildcard default. Every entry gets one listener
  thread, and all entries of a server share one register bank, channel map, counters, and
  connection budget. A concrete duplicate `ip:port` is rejected within and across devices;
  port-0 entries receive distinct ephemeral ports reported in diagnostics.
- Each accepted connection gets one thread, blocking socket reads with a read/write timeout,
  `TCP_NODELAY`, and an idle timeout. A per-server slot guard enforces `max-connections` across
  all listeners and is released on every exit path. One client's error or disconnect affects
  neither another connection nor another listener.
- The cycle thread performs only the bank/image copies under a mutex. No `accept`, `read`,
  `write`, flush, or DNS resolution runs on it. PDU decode/encode happens on the connection
  thread; only the bank apply is under the lock.
- A client write completed before `latch_inputs` is visible to the following scan; a later write
  is visible to the next scan. A PLC output published by `publish_outputs` is visible to clients
  after the boundary. A read racing with the copy sees the previous or new bank, never a partial
  publish.
- FC15/FC16 apply under one bank lock, so a latch cannot observe half a multi-write. Client
  disconnects do not clear, zero, or stale the last committed inputs.

#### 4.5.5 Cold start and fault policy

- Cold start parses and validates every device config, channel map, direction, width, span,
  byte placement, and image range; binds every configured address; and only then spawns
  listener threads and seeds the bank to zero. Any bind/listen failure is **all-or-nothing** and
  fatal with `STC-E-IO-MODTCP-002`; listeners already bound by the instance are closed and the
  run never begins. `cold_start` is idempotent and tears down a previous start first.
- At runtime each listener is isolated. A failed listener is marked `Faulted`, reported as
  `STC-W-IO-MODTCP-002`, and retried with backoff; the other listeners of the server and other
  server devices keep serving. `server<N>.listening` is false until every listener is accepting,
  and the aggregate backend state stays `Faulted` while any listener is faulted.
- Malformed frames, unsupported functions, illegal addresses/values, timeouts, and disconnects
  are normal server events: they update counters and return an exception where possible. They
  never fault the backend, change the image, or stop the scan. There is no stale-input flag.
- Shutdown stops accepting, closes listeners, wakes and joins connection threads, and sets
  `Stopped`. It is idempotent and is also called from `Drop`; it never rewrites image values.
- This is not a safety function. The PLC decides what to do when the server is not listening.

#### 4.5.6 Status device and diagnostics

The optional `modbus-tcp-status` device has no profile entry and uses
`config = { layout = 1 }`. Only read-only `AT %I` bindings are allowed; unknown layouts,
unknown channels, and width or direction mismatches fail closed. `<N>` is the zero-based index
of the configured Modbus data device in declaration order; status devices are not counted.
Unbound fields cost no image bytes, and the backend fills bound ranges at the input boundary.

| Channel | Type | Meaning |
| --- | --- | --- |
| `server<N>.listening` | `BOOL` | Every configured listener is bound and accepting. |
| `server<N>.listeners` | `UINT` | Number of configured listeners. |
| `server<N>.bound_listeners` | `UINT` | Number of listeners currently accepting. |
| `server<N>.connections` | `UINT` | Current live connections across all listeners. |
| `server<N>.requests` | `UDINT` | Complete ADUs processed. |
| `server<N>.writes` | `UDINT` | Successful writes. |
| `server<N>.exceptions` | `UDINT` | Exception responses sent. |
| `server<N>.malformed` | `UDINT` | Framing errors that closed a connection. |
| `server<N>.last_error` | `UDINT` | Last backend/listener error code. |

The launcher's verbose status (`stc run -v`) prints one `io-backend modbus-tcp` line with
`server<N>.bind`, `listeners`, `bound_listeners`, `connections`, `peak_connections`, `requests`,
`reads`, `writes`, `exceptions`, `malformed`, `unbound`, `last_error`, and per-listener
`server<N>.listener<M>.{bind,state,connections,last_error}`. Counters are since start and
saturate rather than wrap. `last_error` is 0 (none), 1 (bind/listen), 2 (accept), or 3
(internal). The control `Status` JSON has no I/O reports in v2.0.0; the verbose launcher output
is the operator surface. Status values are diagnostic, not safety-rated.

#### 4.5.7 Modbus diagnostic codes

| Code | Condition |
| --- | --- |
| `STC-E-IO-MODTCP-001` | The Modbus device or channel configuration is invalid (unknown keys, bad word-order/byte value, wrong permutation length, duplicate or overlapping map entries). |
| `STC-E-IO-MODTCP-002` | A bind/listen failed at cold start; the server is not started. |
| `STC-E-IO-MODTCP-003` | A bound channel does not resolve, or its direction, width, or image range disagrees with the declaration. |
| `STC-W-IO-MODTCP-001` | A declared Modbus channel is unbound. The condition is recorded in diagnostics; the locked `DeviceBackend` interface has no notice channel, so it is not emitted as a warning (traceability allowlist). |
| `STC-W-IO-MODTCP-002` | A runtime listener failed and is retrying. |

Per-request protocol exceptions are counters, not diagnostics. Structural profile errors use
`STC-E-PROJECT-009`; a changed Modbus configuration during online change uses
`STC-E-ONLINE-IO-001`.

#### 4.5.8 Security and online change

Modbus TCP has no standard authentication or encryption. Every input-mapped coil/register on
every bind is writable by any client that can reach any bound address. Bind explicitly, audit
the whole array, use a trusted or segmented network or host firewall on every bind, and treat
network input as untrusted field input. Connection limits and idle timeouts bound resource use
but do not prevent a determined denial of service. The server is not a safety function and
provides no fail-safe output state; see [NON-SAFETY.md](../../NON-SAFETY.md).

The existing configuration hash covers the profile digest, device kinds/configs/channels,
bindings, and routes. A code-only swap or a same-configuration swap keeps the Modbus instance,
listeners, live connections, and counters. Any change to the bind array, unit, word order, byte
placement, table, address, width/span, channel map, or binding changes the hash and returns
`STC-E-ONLINE-IO-001`; a cold download is required. A client connect/disconnect is not a
configuration change, and no Modbus-specific image remap exists.

### 4.6 MQTT client backend contract

The MQTT backend is a **client** of one or more external brokers. It is additive: it registers the
`mqtt`/`mqtt-status` kinds, adds no compiler or language surface, and does not change the
coordinator, the `DeviceBackend` trait, or the cycle order. The broker is external and out of scope;
the base package ships no broker and no broker dependency. The wire version is MQTT 5.0 only, and
the protocol core is project-owned.

#### 4.6.1 Kinds, transport, and lifecycle

- `kind = "mqtt"` is a data device. Each device owns one broker session on its own session thread
  and one exchange bank. `kind = "mqtt-status"` is the optional read-only status device (§4.6.3).
- Cold start parses and validates every device and channel, loads all TLS and credential material,
  and only then spawns session threads. A configuration or material failure is fatal and
  all-or-nothing. An unreachable or silent broker never fails the run: the device starts faulted
  and retries forever with the configured backoff ladder.
- Only the session thread resolves DNS, connects, handshakes, encodes and decodes packets, runs
  keepalive, acknowledges QoS 1/2 traffic, and backs off. The cycle thread only copies image
  ranges into and out of the bank under one short mutex.
- Reconnect and backoff follow the configured ladder, whose last entry repeats. Every connection
  failure, transport loss, malformed or oversized packet, protocol error, keepalive timeout,
  broker DISCONNECT, and TLS handshake failure is a non-fatal per-device fault.
- Keepalive sends `PINGREQ` after the configured interval and treats a missing `PINGRESP` as a
  keepalive fault. Inputs keep the last accepted value and report `input.stale` after
  `stale-timeout`; a value is never replaced by zero or by a declared default.
- CONNECT carries the MQTT 5 clean-start flag, session-expiry interval, receive maximum, maximum
  packet size, the optional last will, and the optional credentials. A reconnecting session
  follows the profile's clean-start and session-expiry semantics.
- Subscribing requests retain handling 0, so the broker replays a retained message for each
  subscription on subscribe and on every reconnect.
- Shutdown requests a clean DISCONNECT with the normal reason code (0) when connected, sends
  `close_notify` on TLS, closes the socket, and joins the session thread. It is idempotent and
  called from `Drop`; it never rewrites image values.

#### 4.6.2 TLS and credentials

TLS is opt-in per device and uses the approved `rustls` stack with a user-supplied CA file. There
is no bundled, system, or web trust store. The broker certificate chain and the configured
`tls.server-name` (the host when omitted) are verified against that CA. A profile may configure
`client-cert-file` and `client-key-file` for mutual TLS; both or neither are required, and a
mismatched pair fails closed. A device that configures TLS never falls back to plaintext.

`tls.verify = false` is an explicit escape hatch: it skips certificate-chain and host-name checks
while the connection still uses TLS. Cold start accepts it and reports
`client<N>.tls = insecure` plus `client<N>.last_warning = STC-W-IO-MQTT-003`; the default is
verification.

Credentials and TLS material live in user files referenced relative to the project root (`stc run`
passes `--project-dir`; embedding hosts use the module directory). On Unix the files must not be
readable by other users. Material is loaded once at cold start; a missing, empty, malformed,
unreadable, or non-private file fails closed with the code in §4.6.4 before any socket is opened.
Trailing CR/LF is trimmed from a user-name file (UTF-8) and from a password file (opaque bytes).
No credential or key byte appears in a diagnostic, `stc run -v`, a fault message, or a log.

The threat model: the broker is a network peer, MQTT payloads are untrusted field input, and the
backend is not a safety function and provides no fail-safe output state. It shares the WL-1.2
secret-handling stance, not its SSH transport.

#### 4.6.3 Status device and diagnostics

The optional `mqtt-status` device has no profile entry and uses `config = { layout = 1 }`. Only
read-only `AT %I` bindings are allowed; unknown layouts, unknown channels, and width or direction
mismatches fail closed. `<N>` is the zero-based index of the configured MQTT data device in
declaration order; status devices are not counted. Unbound fields cost no image bytes. There is no
broker RTT field.

| Channel | Type | Meaning |
| --- | --- | --- |
| `client<N>.connected` | `BOOL` | The device session is connected and subscribed. |
| `client<N>.state` | `UINT` | 0 idle, 1 connecting, 2 connected, 3 backoff, 4 disconnecting, 5 closed. |
| `client<N>.reconnects` | `UDINT` | Completed reconnect attempts since start. |
| `client<N>.messages_in` | `UDINT` | Accepted inbound messages. |
| `client<N>.messages_out` | `UDINT` | Published outbound messages. |
| `client<N>.dropped` | `UDINT` | Messages rejected on payload decode or encode. |
| `client<N>.last_error` | `UDINT` | Last fault code (§4.6.4 fault values). |
| `client<N>.reason` | `UDINT` | Last MQTT reason byte seen from the broker, 0 when none. |
| `input.stale` | `BOOL` | At least one input is the last received value, not current. |
| `cycle.exchanges` | `UDINT` | Cycle boundaries seen by the backend. |
| `cycle.faults` | `UDINT` | Fault episodes since start. |

The launcher's verbose status (`stc run -v`) prints one `io-backend mqtt` line carrying the same
counters plus `client<N>.host`, `client<N>.port`, `client<N>.tls` (`off`, `verified`, or
`insecure`), `client<N>.last_warning`, and `client<N>.last_fault`. Counters are since start and
saturate rather than wrap. The control `Status` JSON has no I/O reports in v2.0.0. Status values
are diagnostic, not safety-rated.

`client<N>.last_error` uses these stable numeric fault values: 0 none, 1 resolve, 2 connect,
3 connect timeout, 4 CONNACK rejected, 5 transport closed, 6 transport I/O, 7 protocol, 8 oversize,
9 keepalive, 10 broker disconnect, 11 payload decode, 12 payload encode, 13 packet-id exhausted,
14 TLS handshake.

#### 4.6.4 MQTT diagnostic codes

| Code | Condition |
| --- | --- |
| `STC-E-IO-MQTT-001` | The MQTT device or channel configuration is invalid (unknown keys, bad duration or range, unknown encoding or byte order, duplicate topic or channel, bad will or backoff shape). |
| `STC-E-IO-MQTT-002` | A declared channel does not resolve, or its direction, width, or image range disagrees with the declaration. |
| `STC-E-IO-MQTT-003` | TLS material is missing, unreadable, malformed, not private, has no CA certificate, has an invalid server name, or has a mismatched client certificate and key. |
| `STC-E-IO-MQTT-004` | Credential material is missing, unreadable, empty, not private, or not UTF-8 for a user name. |
| `STC-W-IO-MQTT-001` | A declared MQTT channel is unbound. The condition is carried in the validated backend plan; the locked `DeviceBackend` interface has no notice channel, so it is not emitted as a warning (traceability allowlist). |
| `STC-W-IO-MQTT-002` | A client fault: disconnected, retrying, inputs stale. Reported as state, counters, and `last_fault` diagnostics rather than as a separate warning (traceability allowlist). |
| `STC-W-IO-MQTT-003` | TLS certificate and host-name verification is disabled by `tls.verify = false`; reported as `client<N>.last_warning`. |

Structural profile errors stay `STC-E-PROJECT-009`. A changed MQTT mapping during online change
uses `STC-E-ONLINE-IO-001`.

#### 4.6.5 Online change

The existing configuration hash covers the profile digest, device kinds/configs/channels, bindings,
and routes. A code-only swap or a same-configuration swap keeps the MQTT session, its broker
connection, and its counters. Any change to the broker host/port, TLS or credential references,
client identifier, keepalive, clean start, session expiry, timeouts, backoff ladder, QoS, retain,
topic, payload encoding, byte order, channel map, or binding changes the hash and returns
`STC-E-ONLINE-IO-001`; a cold download is required and restarts the session with fresh counters.
A broker-side disconnect is not a configuration change.

The runnable [`examples/mqtt`](../../examples/mqtt/README.md) project exercises this contract with
Mosquitto and MQTTX Web, including retained replay, last will, reconnect/stale inputs, TLS, bad
credentials, and an unsupported broker version.

## 5. EtherCAT status device

### 5.1 Channel layout

A project may declare a read-only status device in `stc.toml` and bind `AT %I` variables to its
channels. The device has no PDO map and no profile addressing:

```toml
[[io.devices]]
name = "ecat-status"
kind = "ethercat-status"
config = { layout = 1 }

[[io.devices.channels]]
name = "input.stale"
direction = "input"
width = 1
```

The runtime implements the full channel set below and fills the bound block at the input
boundary before the module runs, so the PLC sees the current state in the same scan. The project
binds only the fields it needs; unbound fields cost no image bytes. `<N>` is the zero-based index
of the configured EtherCAT data device in device declaration order; status devices are not
counted. For example, `slave0.al_state` is the first configured data device and
`slave1.online` the second.

| Channel | Type | Meaning |
| --- | --- | --- |
| `master.phase` | `UINT` | IgH master phase. |
| `master.active` | `BOOL` | Master has an active application. |
| `master.slaves_responding` | `UINT` | Responding slave count. |
| `master.link_up` | `BOOL` | EtherCAT link state. |
| `master.last_error` | `UDINT` | Last backend error code. |
| `master.recoveries` | `UDINT` | Successful recovery count. |
| `domain.wc_state` | `UINT` | Working-counter state. |
| `domain.working_counter` | `UINT` | Last working counter. |
| `slave<N>.al_state` | `UINT` | Per-slave application-layer state. |
| `slave<N>.online` | `BOOL` | Per-slave online flag. |
| `slave<N>.operational` | `BOOL` | Per-slave operational flag. |
| `input.stale` | `BOOL` | Inputs are the last received values, not current. |
| `cycle.exchanges` | `UDINT` | Successful exchanges since start. |
| `cycle.faults` | `UDINT` | Fault episodes since start. |

ecrt 1.6.13 exposes no lost-frame, Tx-error, or frame-loss counter, so these are not status
channels. The runbook and report read them from `ethercat master` at run boundaries (D-224).

**WL-7 amendment — status layout 2 (accepted 2026-11-21; implementation pending, D-278).** Layout 2
keeps every layout-1 channel and adds one per-device validity channel:

| Channel | Type | Meaning |
| --- | --- | --- |
| `slave<N>.input_stale` | `BOOL` | That device's inputs are held or not current: offline, not in OP, identity/configuration failure, or its data was not updated this cycle. |

`<N>` is the same configured-data-device index as layout 1. Under layout 2, global `input.stale` is a
summary meaning at least one device is stale or the backend exchange itself failed; the per-device
channel is the PLC's validity gate. Layout 1 keeps its existing meaning and remains available for
compatibility; layout 2 is the WL-7 monitoring surface. The process image stays fixed, so a failed
device never shifts or reuses a healthy device's channel offsets.

### 5.2 Binding and versioning

- All status channels are read-only from the PLC's perspective. Only `AT %I` variables may bind
  to them; a `%Q` binding or a write is rejected. A status device is not a physical route
  endpoint; routes name channels of data devices, and the PLC reaches status values through its
  `%I` bindings.
- `config.layout` selects the layout version. Layout 1 is the table above; layout 2 adds
  `slave<N>.input_stale` and redefines global `input.stale` as a summary. An unknown layout,
  an unknown channel name, or a channel width mismatch is rejected at build or cold start;
  unknown channels are never silently ignored.
- The backend fills the block from master, domain, and slave state each cycle. A project that
  binds no status channels incurs no image cost.
- `stc run -v` prints the same diagnostic information for operators. The control `Status` JSON
  does not include I/O reports in v2.0.0. The status block and the operator output are
  diagnostic, not safety-rated, and do not implement a fail-safe output state.

## 6. Transparent fault and recovery behavior

The master never rewrites the data it exchanges. Fieldbus failure changes status and counters,
not process-image values.

| State | Entry | Behavior |
| --- | --- | --- |
| `Opening` | Cold start | Request master, configure slaves, activate. Failures are fatal startup errors. |
| `WaitingForOp` | After activation | Exchange frames until all configured slaves are operational and the domain is healthy, or `startup-timeout` expires. |
| `Running` | Healthy exchange | Latch inputs, publish outputs, count exchanges. |
| `Faulted` | WC/AL/link fault | Keep sending the PLC output values unchanged; keep the last received input image and set the stale/fault status registers; keep exchanging and retrying; record the transition. |
| `Recovering` | Healthy exchange observed | Require `recovery-cycles` consecutive healthy exchanges before returning to `Running`; clear the stale flag and increment the recovery counter. |
| `Closed` | Stop, trap, or setup failure | Stop exchanging and release the master; do not rewrite outputs. |

- On a fault the runtime does not zero outputs, default inputs, or exit. The PLC output values
  continue to be sent unchanged, the last received inputs are presented as stale, and
  `input.stale`, the domain working counter, the master error and recovery registers, and the
  per-slave state are visible every cycle.
- Recovery is automatic when communication returns, after the configured number of consecutive
  healthy exchanges. Connect and disconnect of a configured slave are normal and use this path.
- Adding or removing a device is a topology change; the runtime does not reconfigure the master
  while running, and a cold download is required.
- A runtime fault is non-fatal and retries indefinitely. A startup failure is fatal and the run
  never begins. A fieldbus fault is reported as `STC-W-IO-ETH-003`; the transparent policy
  replaces the removed persistent-fault error.
- Fault state is per backend. This section fixes the EtherCAT policy; §4.5.5 fixes the Modbus
  policy. The coordinator keeps one backend's fault from masking or silently changing another
  backend's data.
- This behavior is not a safety function. The PLC logic must use `input.stale` and the status
  registers; safety must come from a separate system and machine design.

### 6.1 WL-7 amendment — degraded per-device startup and mismatch policy

The startup action determines transfer direction. Verification-only entries
can issue an upload and comparison only. Verification policy controls how
unavailable read-back is handled. D-290 and D-291 describe the persisted
metadata and the IgH 1.6.13 queue restrictions. Preflight each device's
complete plan before its first write. Stop at the first transfer error or
comparison mismatch. Do not promise rollback of already queued writes.

Accepted 2026-11-21; implementation pending (D-277/D-278). For the EtherCAT backend this subsection
supersedes the `Opening`/`WaitingForOp` split, the run-fatal startup sentence, and the global-stale
consequence in the state table and bullets above. The `Faulted`/`Recovering` behavior remains, but
applies per device as well as to the backend exchange.

- **Comparison is policy-free.** Every identity, PDO, startup and DC check reports `match`,
  `different`, `unverified` or `not applicable`. Unavailable read-back is `unverified`, never
  `match`.
- **Master failure stays fatal.** Master open or activation failure fails the run and starts no PLC
  cycles. Once the master is active, the backend is ready even with missing slaves, and PLC cycles
  start without waiting for every configured slave to reach OP.
- **Failures are isolated per device.** A device that is offline, identity-mismatched, or fails
  required configuration does not enter OP. Its configuration data is not written; its inputs are
  held and marked stale; its outputs are not applied. Other matching devices continue.
- **No lazy matching.** There is no fallback to serial, alias, position, revision range or
  "compatible" product, and no automatic rebind. An identity mismatch means zero writes to that
  device. A matched device that later fails may retain partial writes; no rollback is claimed.
  D-274, D-272 and D-269 blockers are device-scoped.
- **Positions are evaluated independently.** A present-but-non-OP slave normally still forwards
  frames, so a later matching device may operate. A missing slave breaks or shifts the chain;
  downstream devices then fail their position/identity checks and stay offline. There is no
  renumbering. Extra slaves, downstream shifts and a missing DC reference clock are reported, with
  no free-run fallback and no automatic topology repair.
- **Startup timeout and reconnect.** `startup-timeout` is retired. Reconnect support applies to
  devices that were configured at activation; a device absent at activation stays offline until
  restart or cold download unless a safe runtime reconfiguration path is proven. Hot-connect groups
  are out of WL-7 scope.
- **Per-device validity.** Status layout 2 (§5.1) reports `slave<N>.input_stale`; global
  `input.stale` is a summary. The process image stays fixed, so a failed device cannot shift or
  reuse a healthy device's region.
- **Not a safety function.** Continuing the PLC while devices are failed is diagnostic behavior,
  not a safety claim. A future `strict` policy may stop the run on a required mismatch without
  changing the comparison semantics.

## 7. Online change

The coordinator computes a configuration hash over:

- the canonical selected profile contents;
- the device tree (device names, kinds, and channel descriptors);
- the backend kinds and the PDO/channel map;
- the effective bindings and routes, including each bound variable's image area, offset, and
  width.

The hash is carried in the backend status and compared when a candidate generation is prepared.

- A code-only swap or a same-configuration swap whose hash is unchanged keeps the backends
  active, their mappings live, and the last published outputs live. The status device and
  counters continue.
- A candidate whose hash differs is rejected with `STC-E-ONLINE-IO-001`, and the active
  generation continues. The deployment path must use a cold download.
- Adding or removing a device, changing a `kind`, changing the PDO/channel map, changing a
  route, or changing a bound variable's area, offset, or width changes the hash and therefore
  requires a cold download. A configured-slave reconnect is not a configuration change.
- Compatible image remapping of unbound areas follows the existing host rules
  ([Online Change and GOT](Online-Change-and-GOT.md)); a change that affects a bound backend
  range is a configuration change, not a remap.
- The policy is backend-neutral: a mixed project includes every backend's configuration in the
  hash. For Modbus, an unchanged hash preserves the server's listeners, live connections, and
  counters; a change to the bind array, unit, word order, byte placement, table,
  address/span, channel map, or binding requires a cold download (§4.5.8).

## 8. Evidence sequencing

The backend campaign is split so that frame-level evidence is gathered without physical wiring:

- **Phases 3–5** use open-ended (unwired/unloaded) I/O. A cycle succeeds at the frame level:
  the send is accepted, the receive/process path sees the reply, the domain working-counter
  state is healthy, all configured slaves are operational, there are no send/receive errors,
  and, sampled from `ethercat master` at run boundaries, the master's lost-frame and Tx-error
  counters do not increase. For timing runs, skipped periods and missed deadlines must also be
  zero. Physical I/O values are not verified.
- **Phase 6** builds the loopback harness (all 16 outputs to all 16 inputs with the correct NPN
  common), runs the automated all-points matrix, performs the physical fault injection (cable
  unplug/replug, slave power cycle, configured-slave reconnect), and completes all manual and
  physical tests.
- The hardware-in-the-loop evidence is single-slave. Multi-slave configurations are covered by
  configuration, mapping, and mock tests; the boundary is stated in the report.
- Open-ended I/O proves the fieldbus and runtime path, not the field wiring or signal integrity.
  Frame-level success is not physical I/O proof.
- There is no CI timing gate. Timing results are host- and hardware-specific, and no hard
  real-time or safety claim is made.
- **WL-5.1 Modbus TCP evidence** is functional and cross-host, not physical. The workspace CI
  matrix runs the codec, backend, error-path, lifecycle, online-change, and end-to-end fixture
  tests on Windows x86-64, Linux x86-64, Linux AArch64, macOS ARM64, and macOS x86-64. A real
  mixed bench run on `ecat-host` had the DIEWU EtherCAT slave and the Modbus TCP server active
  concurrently with
  zero backend faults, but it did **not** connect a Modbus signal to an EtherCAT signal;
  cross-backend routing is proven by the mixed mock test, and the no-cross-wiring limitation is
  recorded. No independent third-party Modbus client was run. See
  [Modbus TCP Server](../Verification/Modbus-Server.md).

## 9. Compiler and runtime boundary

**Compiler:**

- parses `stc.toml`, resolves `[io].config` against the project root, requires the file to exist
  and parse as TOML, and embeds its canonical contents;
- validates device and channel uniqueness, route endpoint resolution against the program and
  device tree, the fan-in rule, direction, and width;
- consumes `[io].engineering` as persisted input: it validates identity, dense positions,
  constraint facts and channel exposure offline, cross-checks the projection, and embeds the
  summary and digest, without resolving an ESI, selecting a mode or touching a bus;
- emits the effective device tree, PDO/channel map, and routes in metadata;
- does not load IgH, speak EtherCAT or Modbus, or add a protocol-specific field to the language
  or to generated code.

**Runtime:**

- interprets the embedded profile, PDO map, and routes;
- dispatches devices by `kind`, applies routes at the cycle boundary, and validates sink
  conflicts and binding resolution at cold start;
- delegates all bus and protocol behavior to a backend.

The profile and routes are source-controlled inputs to the build, not runtime files. The
metadata is self-contained, so the artifact can be deployed to the target host without copying
the source profile.

## 10. Diagnostics

The contract uses these stable codes. The WL-5.2 implementation fixed the original EtherCAT set and
its wording; WL-7 fixes the additional families and emission rules in D-280. Diagnostics that are
defined but not yet emitted are recorded in the traceability allowlist. New codes are append-only
within their family; unused numbers stay reserved, and human text is never parsed.

| Code | Condition |
| --- | --- |
| `STC-E-IO-BINDING-001` | A sink has more than one source (fan-in), or two routes/bindings claim the same output. |
| `STC-E-IO-BINDING-002` | A route endpoint does not resolve, or its direction or width is invalid. |
| `STC-E-IO-BINDING-003` | A route or device names a `kind` with no registered backend. |
| `STC-E-PROJECT-014` | A declared EtherCAT channel disagrees with its mapped PDO slice at build time: missing or extra `pdo-channels` mapping, direction, slice width, entry fit, byte alignment, or overlap. `STC-E-IO-ETH-007` keeps its cold-start meaning. |
| `STC-W-IO-ROUTE-001` | In a project that selects a machine profile, an unrouted direct `%I` variable keeps its declared/default value. |
| `STC-W-IO-ROUTE-002` | In a project that selects a machine profile, an unrouted direct `%Q` variable is discarded. |
| `STC-E-ESI-001`–`009` | ESI import/capability failures: missing/unreadable file or path outside the project root, unsupported version/construct or external resource, malformed input or resource-limit breach, ambiguous identity/revision selection, and a source/identity change requiring re-import. Emitted by the importer with the D-280 structured payload. |
| `STC-E-IO-ETH-001` | The shim/library is missing, cannot be loaded, fails the ABI 2 name/version/symbol handshake, or is an ABI 1 library. |
| `STC-E-IO-ETH-002` | The IgH master cannot be requested (busy, unavailable, or permission denied). |
| `STC-E-IO-ETH-003` | Identity, serial or alias mismatch, or invalid position/alias, detected during engineering or preflight; a runtime mismatch isolates the device as `STC-W-IO-ETH-004`. |
| `STC-E-IO-ETH-004` | PDO/sync configuration or entry registration failed. |
| `STC-E-IO-ETH-005` | Master activation, domain data, or release failed. |
| `STC-E-IO-ETH-006` | The EtherCAT device or channel configuration is invalid. |
| `STC-E-IO-ETH-007` | A bound channel does not resolve, or its direction or width or image range mismatches. |
| `STC-E-IO-ETH-008` | **Retired by D-278:** the startup timeout is no longer a fatal gate; the code remains reserved and is not emitted. |
| `STC-E-IO-ETH-009`–`019` | Topology/compare failures: invalid or duplicate dense position, extra slave, downstream position shift, serial/alias mismatch, or missing DC reference. Each position is evaluated independently. |
| `STC-E-IO-ETH-020`–`029` | Engineering mode/PDO/DC/channel configuration failures: invalid or ambiguous mode, constraint violation or remap outside the ESI-declared set, live remap refusal (`022`), invalid/missing DC or factor, and channel-exposure errors. |
| `STC-E-IO-ETH-030`–`039` | SDO commissioning/startup failures: object unavailable, access denied, abort, timeout/state failure, verification mismatch, or required read-back unavailable, with the object index/subindex and abort code in the payload. |
| `STC-E-IO-ETH-040`–`049` | Ownership/setup/ABI failures: master ownership conflict, write outside setup mode, or a required ABI 2 capability unavailable. A library that fails the ABI 2 handshake, including an ABI 1 library, is `STC-E-IO-ETH-001`. |
| `STC-W-IO-ETH-001` | A declared EtherCAT channel is unbound. |
| `STC-W-IO-ETH-002` | Distributed clocks were requested but no `assign-activate` is configured. |
| `STC-W-IO-ETH-003` | Fieldbus fault: outputs unchanged, inputs stale, status registers updated; recovery continues. |
| `STC-W-IO-ETH-004`–`019` | Runtime degraded: a device is isolated (`004`), a per-device stale transition occurs, the DC reference is missing (`006`), an extra slave is present (`007`), downstream positions shift (`008`), SDO Information is unavailable (`009`), or a required read-back/capability is unavailable (`010`). Emitted on state transitions; per-cycle truth is `slave<N>.input_stale`. |
| `STC-E-IO-MODTCP-001` | The Modbus device or channel configuration is invalid. |
| `STC-E-IO-MODTCP-002` | A Modbus bind/listen failed at cold start; the server is not started. |
| `STC-E-IO-MODTCP-003` | A bound Modbus channel does not resolve, or its direction, width, or image range mismatches. |
| `STC-W-IO-MODTCP-001` | A declared Modbus channel is unbound; recorded in diagnostics (no notice path). |
| `STC-W-IO-MODTCP-002` | A runtime Modbus listener failed and is retrying. |
| `STC-E-IO-MQTT-001` | The MQTT device or channel configuration is invalid. |
| `STC-E-IO-MQTT-002` | A declared MQTT channel does not resolve, or its direction, width, or image range mismatches. |
| `STC-E-IO-MQTT-003` | MQTT TLS material is missing, unreadable, malformed, not private, or mismatched. |
| `STC-E-IO-MQTT-004` | MQTT credential material is missing, unreadable, empty, or not private. |
| `STC-W-IO-MQTT-001` | A declared MQTT channel is unbound; carried in the plan (no notice path). |
| `STC-W-IO-MQTT-002` | An MQTT client fault; reported as state and counters (no notice path). |
| `STC-W-IO-MQTT-003` | MQTT TLS verification is disabled by `tls.verify = false`. |
| `STC-E-ONLINE-IO-001` | The I/O configuration changed and a cold download is required. |

## 11. Open questions

No design questions remain as of 2026-11-02. The WL-5.2 decisions are
[Decisions](../Decisions.md) §2, D-211–D-228; the WL-5.1 Modbus TCP decisions are D-229–D-243.
The WL-7 amendment is accepted by D-277/D-278/D-279/D-280; its remaining implementation details
(per-device domain or equivalent fixed-image layout, and the exact code assigned within each D-280
family) belong to WL-7 Phases 3/7. The diagnostic families, severity split, ownership and emission
rules are fixed by D-280.
The exact Rust type names and metadata JSON key spellings are implementation defaults fixed in
phase 1; they do not change the contract in this document.
