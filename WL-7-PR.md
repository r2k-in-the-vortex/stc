# WL-7 pull request — body draft

Draft for owner review. Await walkthrough approval and fresh CI. Base `v3.0.0-planning`, head `WL-7`. Working
document; delete it after the PR body is copied to GitHub.

Title: **WL-7: EtherCAT engineering workflow and per-device runtime isolation**

---

## Summary

WL-7 adds an EtherCAT engineering subsystem to `stc`: a bounded ESI reader, an
engineer-selected desired configuration (topology, named mode bundles, PDO selection and
declared-entry remap, channel exposure, ordered typed startup SDOs, explicit DC choice), offline
validation and profile projection, a CLI over the same API, and a runtime that applies the saved
configuration and isolates devices that do not match or fail while healthy devices and PLC cycles
continue.

The plan and its 28 Phase 0 decisions (D-259–D-280) are in `WL-7-Plan.md`; the branch review and
per-phase records are in the same file. This PR is against `v3.0.0-planning`, not `main`.

## What changed

**ESI and capabilities.** Bounded `quick-xml` reader (version 1.2 only, local-only corpus), typed
capability model, deterministic library search and identity resolution. No external resources,
no vendor ESI files committed.

**Engineering model and CLI.** Desired topology with dense positions and exact
vendor/product/revision plus optional serial/alias instance checks; named per-device mode bundles
with declared-entry remap and constraint facts; per-mode channel exposure; ordered startup plan
with explicit index/subindex, typed value, explicit 8/16/32-bit wire width, state, retry/timeout
and `none`/`best-effort`/`required` verification; explicit DC selection with factor-resolved
values or `free-run`; canonical `stc-ethercat-config/1` persistence; the compiler-facing profile
projection and its cross-check; observed/desired comparison with `match`/`different`/
`unverified`/`not applicable`.

Commands: `stc ethercat esi list|search|inspect`, `topology show|scan|diff|capture`,
`slave inspect|pdos`, `sdo list|inspect|read|write|save-startup`,
`config show|validate|diff|capture|save|project`, `setup enter|leave|status`.

**Compiler.** Build-time validation of the persisted engineering configuration, the
`width` startup key and `STC-E-PROJECT-009`, retired-key rejection (`startup-timeout`), and
Q26 hash coverage of every persisted input.

**Runtime and shim.** ABI 2 is the only supported shim ABI (ABI 1 rejected with
`STC-E-IO-ETH-001`, no dual loader). Position-authoritative identity preflight before any write
(identity/revision mismatch means zero writes), ordered startup SDOs, native PDO configuration,
explicit DC apply, per-device isolation with held and stale inputs, a fixed process image, and
status layout 2 `slave<N>.input_stale` with global `input.stale` as a summary. Degraded
diagnostics emit on transitions only. Master open/activation failure stays fatal; PLC cycles
start after activation even when configured slaves are missing.

**Docs and gates.** Architecture, CLI/manifest, I/O, decisions, conformance and runbook updates;
traceability and host-audit allowlists updated; `lean/verification-status.toml` unchanged (no
theorem changes, D-268).

## Verification evidence

- Phase 7 CI on `ebe4fff` before the walkthrough fixes: [run 47249326697](https://github.com/r2k-in-the-vortex/stc/actions/runs/47249326697),
  **45/45 jobs green** (Windows, Ubuntu x64 and ARM, both macOS hosts, coverage, EtherCAT shim,
  docs, traceability, clippy, packages). The earlier red run
  [47246197649](https://github.com/r2k-in-the-vortex/stc/actions/runs/47246197649) failed only on
  our own persistence test that still called `sdo save-startup` without the D-274 `--width`; the
  test was fixed in `ebe4fff`.
- Local gates: `cargo fmt --all --check`, `git diff --check`, `check_docs.py` (29 docs, 802
  links), `cargo xtask traceability --check`, `cargo xtask host-audit --check`.
- Bench host `ecat-host` (kernel `6.12.115-ecat-rt`, IgH 1.6.13, DIEWU 16I/16O): runtime lib
  suite 589 passed, 1 ignored, including the three HIL tests
  (`hil_diewu_configures_and_runs_cycles`, `hil_diewu_identity_mismatch_isolates_with_zero_writes`,
  `hil_diewu_revision_mismatch_isolates`); clippy `-D warnings` clean; shim handshake test and 27
  integration binaries green; `stc-manifest` green.
- Manual walkthrough on the same bench: `WL-7-Walkthrough.md`. Runtime with the saved
  engineering configuration reached OP (`slave0.observed=operational`, `input.stale=0`); with a
  changed revision the device was isolated (`slave0.observed=isolated`, `slave0.failed=1`,
  `input.stale=1`, `working_counter=0`) while 100 PLC cycles completed.
- The `stc-driver` test `release_embedding_archive_is_debug_free` passes in CI. It fails only on
  the bench host because that host's `llvm-objcopy` 18.1.3 rewrites the `ring` `curve25519.o`
  member into an object GNU `ld` rejects; GNU `objcopy --strip-debug` strips it linkably. That is
  an M6.5 toolchain gap, not a WL-7 result.

## Exclusions and known limitations

- The DIEWU lacks CoE. IgH rejected the live upload and download with error 93. Successful
  transfers, effective remap and online dictionary contents still need a capable fixture.
  Master-side PDO mapping records are available through the engineering shim.
- One slave only: partial chain, present non-OP forwarding, downstream shift and excess slave are
  simulator/mock evidence.
- DC read-back is not exposed by the master; the runtime reports `unverified`, never `match`.
- A device absent at activation stays offline until restart or cold download; hot-connect groups
  and runtime reconfiguration are out of scope. Reconnect applies only to configured devices.
- No remote engineering transport, daemon or UX (D-259); no safety, fail-safe or hard-real-time
  claim. Degraded isolation is diagnostic behavior, not a safe partial-operation mode.
- `stc files`/UI work, arbitrary object-dictionary mapping, and strict mode remain out of scope.

## Walkthrough fixes retested on 2026-12-13

- Startup profile checks normalize the index and verify width. Build and drift tests passed.
- Linux engineering commands use the rebuilt ABI 2 shim. Live scan, PDO queries and real
  upload/download failure handling passed on the DIEWU. See the walkthrough retest for
  transfer arguments, synthetic metadata and the limits of this evidence.
- Verbose status retained the isolation warning after 100 cycles on a revision mismatch.
## Review checklist

- [ ] Walkthrough approved (`WL-7-Walkthrough.md` §6).
- [x] W-1, W-2 and W-3 fixed and retested within the fixture limits.
- [ ] PR body updated to match the final diff and CI run.
- [ ] Merge left to the owner; branch not deleted by the agent.
