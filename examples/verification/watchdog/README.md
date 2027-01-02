# Two independent communication watchdogs

[CommunicationMonitor](main.st) calls one Watchdog per channel. The driver
supplies a received flag and a signed DINT sequence number for each call.
The proof assumes one sender session per channel, without wrap or restart.
It makes no assumption that a new packet arrives.

## Requirement

Start in alarm. The first received packet is fresh, even if its sequence is
negative. Thereafter only a strictly greater sequence is fresh. A missing,
duplicate or older packet leaves the last accepted number unchanged.

- Clear the alarm on the second consecutive fresh call.
- Break a recovery streak on any stale call.
- Raise the alarm on the third consecutive stale call. A fresh packet on
  that call keeps a healthy channel healthy.
- Changing either input stream must leave the other channel's state intact.

The bound counts **watchdog invocations**. A skipped instance makes no
progress. Two calls during one scan count twice. No elapsed-time or
driver-delivery guarantee follows from this contract.

## Check the application

Run from this directory with the repository toolchain and a current
`stc` on PATH.

```sh
stc verify --coverage main.st driver.st
stc emit-lean main.st
lake --wfail build
```

[driver.st](driver.st) reads a global in CommunicationHandler. The exclusion
propagates through DriverMonitor to Supervisory. The independent monitor
and its Watchdog dependency remain eligible.

[Specification.lean](Specification.lean) counts streaks using natural numbers.
The ST implementation remembers only the flags needed to reach the two
thresholds. `Channel.implements` proves one invocation realizes the counter
model. `Channel.timeout`, `deadline` and `recovery` give the thresholds.
`Monitor.isolation` proves the result for every finite history of DINT samples
by computing each channel from its own projection of that history. The state
includes the last supplied inputs, even when the alarm outputs are identical.

## Optional compiler agreement

The default build checks the specification alone. To also check the scalar
HIR interpreter, regenerate the reference definitions and build both targets.

```sh
stc emit-lean --with-hir main.st
lake --wfail build Watchdog CompilerVerification
```

[Agreement.lean](Agreement.lean) splits the generated scalar program at
the second channel's first input write. It checks both segments against
the reference machine, including output copies, then composes them.
`CheckMonitor.histories` relates the direct trace to completed interpreter
runs over the same stored values. Interpreter steps measure proof execution,
not PLC time.

## Reproduce the fault

From the repository root with the debug compiler and test runtime built,
run `python tools/ci/check_lean_watchdog.py`. It changes `>` to `>=` in a
temporary copy. With a packet received every call, a frozen sequence now
passes the defective freshness test.

| Sequence | 1 | 2 | 2 | 2 | 2 |
| --- | --- | --- | --- | --- | --- |
| Alarm | On | Off | Off | Off | On |
| Alarm after mutation | On | Off | Off | Off | Off |

The runner compares both versions against expected outputs in compiled ST
and generated Lean. [Additional probes](probes.st) exercise a grandchild,
skipped and repeated calls, omitted inputs, fresh temporaries, output
negation and trap order. Native comparisons cover only the sampled traces.

## Checking output conversions

The same runner checks `SampleReceiver` in [probes.st](probes.st) against
the native executable, the generated `step` and the optional HIR interpreter.
Copying INT −2 to a DINT seeded with 65536 must replace all four bytes.
A partial two-byte write would leave 131070. The other outputs widen UINT
65535 to DINT and BYTE 255 to WORD. The last output widens INT into a
constrained DINT. At 10 the test compares the complete encoded state,
including the child's retained input. At 11 all three paths report a range
trap. The Lean result does not describe storage after a trap.
