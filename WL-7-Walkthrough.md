# WL-7 manual walkthrough — evidence record

**Status:** retested 2026-12-13. Owner review pending. This is the workflow §8 gate
before the WL-7 pull request. It is a working document at the repository root and is deleted at
closeout, like `WL-7-Plan.md`; the durable summary belongs in
`specification/Verification/ESI-Configuration.md` in Phase 9.

- Branch and commit: `WL-7` at `3b565c74e`
- Host: `ecat-host` (Dell Wyse 5070), Ubuntu 24.04, kernel `6.12.115-ecat-rt`, IgH EtherCAT
  master 1.6.13, `/dev/EtherCAT0`, master 0, one DIEWU slave at position 0
- Slave: vendor `0x00000b95`, product `0x00010200`, revision 1, serial 0, alias 0, no CoE
  mailbox (`sdo_count=0`), no `<Dc>` section
- Binary: `target/debug/stc` built from the branch on the host (SHA-256
  `2a88ee054946eb0fb389e99f0149addc200c3d96f54d378fbbb72bd10ecbb25c`, `stc 2.0.0`)
- Shim: `target/wl7/libstc_io_ethercat.so` (SHA-256
  `4b5426bf1040b0aa97aa746b2c225a97d3f3b58fa319deda811315f0b63e787c`)
- Project: `~/stc-wl7-walkthrough` on the host (one `diewu` device, four input and four output
  bits, free-run, status layout 2 is not used; diagnostics come from `stc run -v`)
- ESI: `esi/diewu.xml` written on the host from the device's SII/`ethercat cstruct` data for this
  walkthrough. It is **not committed** (D-264 keeps vendor description files local) and its digest
  in the engineering file is the local marker `local-20261209`.
- Logs: `~/stc-wl7-walkthrough/logs/`; `run-match.log` SHA-256
  `d2de69150b9cc2d2ee31bd347c843eba60dee2eda0e0bd2865379f7830b0ae7b`, `run-mismatch.log`
  SHA-256 `c4ba728132cea4de1065ba0c70bdeadf46c4a4e6ab973650169bf3bc29840b85`

The walkthrough follows the Phase 9 item list: offline topology creation, ESI inspection,
PDO/mode selection, setup-mode entry and exit, live scan, SDO browse/read/write, explicit save of
startup values, config diff/apply, and runtime startup with mismatch handling. Items that could
not be exercised are listed in §5 with their cause; none is reported as a pass.

```sh
export STC_ETHERCAT_LIBRARY=$HOME/src/stc/target/wl7/libstc_io_ethercat.so
export STC_RUNTIME=$HOME/src/stc/target/debug/libstc_runtime.a
export LD_LIBRARY_PATH=/usr/local/etherlab/lib
export PATH=$HOME/src/stc/target/debug:$PATH
```

## Retest on 2026-12-13

The working tree based on `3b565c74e` was built separately in `~/wl7-fix` on the same host.
The following results supersede the original findings in sections 1–4. The December 9 logs
and original project remain unchanged.

- **W-1 passed.** Saving a startup SDO with an explicit width, projecting, validating and
  building now succeeds. Changing the projected width causes the build to reject the drift.
- **W-2 passed for the available fixture.** The rebuilt ABI 2 shim found position 0, vendor
  `0x00000b95`, product `0x00010200`, revision 1. Live capture and diff matched 1 of 1 positions.
  IgH reported SM0 `0x1a00`, SM1 `0x1a01`
  and SM2 `0x1600, 0x1601`. These are the master's mapping records. They do not establish
  effective slave-side remapping.
- **SDO boundary.** The test supplied synthetic ESI metadata. Linker wrappers checked the
  arguments and forwarded the upload at `0x1000:00` and the Phase 4 vendor-ID echo at
  `0x1018:01` (bytes `95 0b 00 00`) to IgH. Both returned `-93`. The CLI exited 1 with
  `STC-E-IO-ETH-036`, the object, AL state and `Protocol not supported`. A controlled upload
  decoded `78 56 34 12` as 305419896. An intercepted download checked the same bytes and
  returned abort `0x06010002`, reported as `STC-E-IO-ETH-031`. Successful CoE transfers
  remain unverified on hardware. IgH 1.6.13 lacks an ecrt SDO Information entry point,
  so the dictionary falls back to ESI with `STC-W-IO-ETH-009`.
- **W-3 passed.** A copy of the project with revision 2 finished 100 cycles with
  `slave0.observed=isolated`, `slave0.input_stale=1` and
  `last_warning=STC-W-IO-ETH-004: device isolated`. The runtime test verifies that the
  transition emits once and the diagnostic remains visible on subsequent cycles.

To repeat the transfer test on this DIEWU fixture, run from the updated Linux checkout.

```sh
bash tools/ethercat/test_engineering.sh target/debug/stc \
  ~/stc-wl7-walkthrough/ethercat/engineering.json --phase4-download
```

Omit `--phase4-download` to intercept all downloads. The upload still goes to IgH.
## 1. Original results from 2026-12-09

| # | Step | Command | Result |
| --- | --- | --- | --- |
| 1 | Build from the branch | `cargo build -p stc-driver`; `stc --version` | pass (`stc 2.0.0`) |
| 2 | Inspect the device description | `stc ethercat esi inspect esi/diewu.xml` | pass |
| 3 | Validate an offline topology draft | `stc ethercat topology show --topology topology.json` | pass |
| 4 | Canonical save and validate the selected mode | `stc ethercat config save --config ...`; `stc ethercat config validate --config ...` | pass |
| 5 | Project the profile and cross-check it | `stc ethercat config project --out profiles/machine.toml`; `config validate --profile` | pass with an empty startup plan |
| 6 | Save an explicit startup value | `stc ethercat sdo save-startup ... --width 8` | width-required rejection and the save pass; **the projection cross-check then fails** (§4, W-1) |
| 7 | Compare desired with a recorded observation | `stc ethercat config diff --observed-config observed-config.json` | pass (`configuration matches`) |
| 8 | Enter, query and leave setup mode | `stc ethercat setup enter/status/leave --master 0` | pass |
| 9 | Live scan, live SDO browse/read | `stc ethercat topology scan`, `sdo list/read` | **fail closed with `STC-E-IO-ETH-043`** (§4, W-2) |
| 10 | Runtime startup with the saved configuration | `stc run --cycles 100 -v` | pass; slave operational |
| 11 | Runtime identity mismatch | revision 2 in the engineering file, rebuild, `stc run --cycles 100 -v` | pass; device isolated, cycles continue |

## 2. Original output from 2026-12-09

**ESI inspection (step 2).**

```text
source: esi/diewu.xml
vendor: #x00000b95 (DIEWU)
device: DIEWU 16I/16O (DIEWU EtherCAT-IO 16I/16O) vendor=#x00000b95 product=#x00010200 revision=#x00000001
  sync managers: 3   pdos: rx=2 tx=2
    rx 0x1a00 sm=0 ... entry 0x3101:1 bits=8 name=OUT0-7 type=USINT
    rx 0x1a01 sm=1 ... entry 0x3101:2 bits=8 name=OUT8-15 type=USINT
    tx 0x1600 sm=2 ... entry 0x3001:1 bits=8 name=IN0-7 type=USINT
    tx 0x1601 sm=2 ... entry 0x3001:2 bits=8 name=IN8-15 type=USINT
  dc: none declared
  coe: sdo-info=false pdo-assign=false pdo-config=false complete-access=false
```

**Offline topology draft (step 3).**

```text
topology: master 0, 1 device(s)
  position 0: diewu identity=#x00000b95/#x00010200/#x00000001
    serial: none  alias: none
valid: dense positions with exact identities
```

**Mode selection, canonical save, projection (steps 4-5).**

```text
saved ethercat/engineering.json
master: 0
position 0 (diewu): valid selected=digital esi-resolved=false
result: valid
projection: matches profiles/machine.toml
```

The projected profile carries `mode = "digital"`, the `syncs`/`pdos`/`entries` tree and eight
`pdo-channels` with explicit `bit` and `width` values. The engineering file stores the explicit DC
choice `free-run`.

**Explicit startup value (step 6).** Without `--width` the save is rejected and nothing is
persisted:

```text
error[STC-E-IO-ETH-025]: ... (an explicit startup SDO width); remedy: pass `--width <8|16|32>`
```

With `--width 8 --state preop --verify best-effort --timeout-ms 1000` the operation is saved as
`startup_0_0x1018_1`. The projection then contains the operation with `width = 8`, but the
cross-check reports the projection as different (W-1).

**Recorded-observation comparison (step 7).**

```text
master 0: configuration matches
  diewu position 0: match
    match        identity    expected: #x00000b95/#x00010200/#x00000001; observed: #x00000b95/#x00010200/#x00000001
    not applicable serial    expected: -; observed: -
    match        assignment  expected: rx sync manager 0: 0x1a00; observed: 0x1a00
    match        assignment  expected: tx sync manager 2: 0x1600; observed: 0x1600
    match        mapping     expected: PDO 0x1a00: 0x3101:1; observed: 0x3101:1 (8 bit)
    not applicable dc        expected: free-run; observed: -
```

**Setup mode and live commands (steps 8-9).**

```text
setup: active (session setup-128558-1796798833, pid 128558, master 0, ...)
setup: not active
error[STC-E-IO-ETH-043]: topology.scan failed (expected the `identity` capability, observed the
  engineering host does not provide it); remedy: run on a host with the ABI 2 shim installed (D-279)
error[STC-E-IO-ETH-043]: slave.pdos failed (expected the `pdo-read-back` capability, ...)
```

`setup enter`, `setup status` and `setup leave` work and do not run a cycle. The live commands
fail closed with the ABI 2 diagnostic, not with a wrong result.

**Runtime with the matching configuration (step 10).** `stc run --cycles 100 -v`:

```text
stc: status: io-backend ethercat devices=1 state=running exchanges=100 faults=1
  hash=0x7f92364c71931f5f198a29ef12b961edb7d24dd8b69318acf38447dab4126ba7
  last-fault=STC-W-IO-ETH-003: fieldbus is not operational
  domain.wc_state=2 domain.working_counter=3 input.stale=0
  master.recoveries=1 master.slaves_responding=1
  slave0.dc=free-run slave0.expected=configured slave0.failed=0
  slave0.input_stale=0 slave0.observed=operational slave0.startup=queued
```

The device reached OP with the engineering-driven configuration and the saved startup plan
queued. The one recorded fault is the first-cycle "fieldbus is not operational" state before the
slave reached OP; the run recovered and ended operational with `input.stale=0`.

**Runtime identity mismatch (step 11).** Revision 2 in the engineering file, then rebuild and
`stc run --cycles 100 -v`:

```text
stc: status: io-backend ethercat devices=1 state=running exchanges=100 faults=0
  hash=0x1fe4a3a52838a2ae8c8989f356c1556357c41ec8cd91ab7a0c69c3e1a9fcad17
  domain.wc_state=0 domain.working_counter=0 input.stale=1
  master.recoveries=0 master.slaves_responding=1
  slave0.dc=free-run slave0.expected=configured slave0.failed=1
  slave0.input_stale=1 slave0.observed=isolated slave0.startup=queued
```

The PLC ran its 100 cycles, the device stayed out of OP (PREOP after release), its inputs were
marked stale, no process data was exchanged (`working_counter=0`), and the hash changed with the
persisted identity. The HIL suite proves the zero-write property for the same case
(`hil_diewu_identity_mismatch_isolates_with_zero_writes`,
`hil_diewu_revision_mismatch_isolates`); the CLI run alone cannot show "zero writes".

## 3. Original bench limits from 2026-12-09

- Live SDO read/write, SDO Information, effective PDO read-back and a device-refused remap: the
  DIEWU has no CoE mailbox (`sdo_count=0`, `pdo-assign=false`, `pdo-config=false`). These remain
  mock/unit-tested only. No live transfer or refusal is claimed.
- DC read-back: the master does not expose it, so the runtime reports `unverified`, never
  `match`; the device declares no DC and runs free-run.
- Partial chain, present non-OP forwarding, downstream shift and excess slave: one slave only;
  these are mock/simulator evidence.
- Startup SDO application and verification on hardware: no mailbox, so the plan can only be
  queued. The build-side startup path is blocked by W-1.

## 4. Original findings from 2026-12-09

These were found during this walkthrough. They are recorded here so the owner can decide whether
to fix them in WL-7 or accept them as documented limits. The PR must not claim the affected
surface.

**W-1 — the startup projection cross-check drops `width`, so any configuration with a startup
operation fails `config validate --profile` and `stc build`.** Reproduction: save a startup
operation with `--width 8`, run `config project --out profiles/machine.toml`, then
`config validate --profile profiles/machine.toml`:

```text
result: valid
projection: differs from profiles/machine.toml
  diewu startup: expected [{ "index": 4120, ... "width": 8 }]
                 observed [{ "index": "0x1018", ... no width }]
```

`ProfileProjection` writes `width` (`crates/stc-runtime/src/ethercat/projection.rs`, startup
text and JSON), but the profile-side normalization in
`crates/stc-driver/src/ethercat.rs` (`profile_device_json`, startup table) omits `width` and
parses the index as a hex string, so the two sides can never agree for a non-empty plan. The
build uses the same comparison, so a configuration with a startup value cannot be built.
Severity: high — the saved startup plan is a WL-7 deliverable and D-274 makes the width
mandatory.

**W-2 — the engineering CLI is still bound to the mock host; live scan, live SDO browse/read/write,
live capture and PDO read-back are not available.** `crates/stc-driver/src/ethercat.rs` calls
`service.set_host(MockEngineeringHost::default())` with a comment that the ABI 2 shim binding is
Phase 7 work. No shim-backed engineering host exists (`set_host` takes `MockEngineeringHost`, not
a trait object). The runtime ABI 2 path is bound and passes the HIL tests, but the engineering
CLI commands fail closed with `STC-E-IO-ETH-043` on hardware. Phase 3-5 records state that live
paths land in Phase 7, and the Phase 9 walkthrough includes live scan and SDO browse/read/write.
Severity: high — it removes a planned, owner-visible part of the delivered workflow.

**W-3 — the per-device degraded warning is not visible from `stc run -v`.** The runtime sets
`BackendStatus.last_warning` to `STC-W-IO-ETH-004` on the isolation transition and the tests read
it there, but the EtherCAT `diagnostics()` map does not include a `last_warning` entry and the CLI
status line prints only `last-fault`. The per-cycle truth (`slave0.observed`, `slave0.input_stale`,
`input.stale`) is visible and correct. Severity: low; the plan says `stc run -v` reports the
runtime verification state and D-280 expects the transition warning to be observable.

## 5. Limits and non-claims

- Single host, one DIEWU slave, one IgH version, one kernel; not a portability claim.
- The walkthrough is manual evidence, not a CI result.
- No safety, fail-safe or hard-real-time claim is added. Degraded isolation is diagnostic
  behavior, and continuing cycles while a device is isolated does not make partial operation safe.
- The local ESI file is a bench artifact derived from the device's own SII data. It is not a
  vendor-published ESI and is not committed.
- `stc run` used the debug static runtime (`STC_RUNTIME`) because the walkthrough project was not
  built from a release package. That does not change the runtime code under test; the same commit
  and shim produced the results above.

## 6. Owner approval

| Field | Value |
| --- | --- |
| Reviewed by | _pending_ |
| Date | _pending_ |
| Result | _pending — approve, or list the items to fix first_ |

The PR stays unopened until this table is filled (workflow §8, plan Phase 9).
