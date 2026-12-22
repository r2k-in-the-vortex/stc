# Proving motion commands over repeated calls

[main.st](main.st) contains three independent function blocks. Each invocation
samples all inputs once. Its persistent locals and outputs become the next
call's state.

## Run the proofs

From this directory, with the repository's Lean toolchain and a current
`stc` on PATH, run the application checks first.

```sh
stc emit-lean main.st
lake --wfail build
```

[Contract.lean](Contract.lean) describes the cylinder requirements using the
generated interface types. [Specification.lean](Specification.lean) proves that
the generated `step` implements them. It also specifies the drive and dispenser. The default
build checks the application alone. To include optional compiler agreement,
regenerate the modules and run the second target.

```sh
stc emit-lean --with-hir main.st
lake --wfail build Motion CompilerVerification
```

[Agreement.lean](Agreement.lean) compares initial values and each transition
with the scalar HIR interpreter. It replaces the input slots on each call
and carries the remaining slots forward. Induction connects this comparison
to every finite input history. This example uses no temporaries in the
three blocks. Keep proofs outside `target/stc/lean`, which is regenerated.

## What the proofs say

- `Dispenser.all_histories` proves that after any number of calls, the
  remaining quantity is twice the number of unused doses. Start with three
  doses, subtract one per true request and stop at zero. Both the six-unit
  output and the two-unit local dose have nonzero ST initializers.
- `Cylinder.bounded_return` covers any reachable moving state. With elapsed
  count `k`, every sequence of further calls reaches Idle or the appropriate
  alarm in at most `100 - k` calls. The start call sets the count to zero.
- `Cylinder.exact_deadline` keeps the stroke active through call 99 and
  latches the direction's alarm on call 100 if there is no reset, cancel or
  target signal. The opposite switch and both starts are unrestricted.
  `Cylinder.completion` gives target feedback priority even on call 100.
  `Cylinder.latched` requires reset to clear the alarm.
- `Drive.interlocked` proves mutual exclusion from startup.
  `Drive.reversal_off` requires an off call when the opposite direction is
  requested. Stop and simultaneous requests also turn both commands off.

The bound assumes continued calls. It says nothing about task scheduling,
elapsed wall time, physical travel or whether an actuator obeys the commands.

## Reproduce the counterexamples

From the repository root, after building the debug compiler and test runtime,
run `python tools/ci/check_lean_motion.py`. It compares compiled instances and
generated Lean against the same expected outputs. It also generates two
temporary edits to [main.st](main.st).

| Edit | Input history | Observed violation |
| --- | --- | --- |
| Delay only the retract timeout by one call | Start retract, keep AtExtended high and AtRetracted low | RetractCmd stays on at call 100. The alarm arrives at 101. |
| Remove the simultaneous-request guard | With both outputs off, request both directions | Both commands turn on. |

The runner also covers success in both directions without reset, held starts,
cancellation, feedback on the deadline and both jammed strokes. A separate
[recorder](probes.st) checks record fields, CASE ranges and fallthrough, a pure
helper, partial record defaults, temporary initialization, unsigned subrange boundaries and a range trap.
Compiled tests cover these histories. They do not prove the LLVM backend.
