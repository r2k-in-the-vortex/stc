# Proving a PLC analog scaler

[Scale](main.st) accepts a signed 32-bit ADC count. It clamps the input to
0 through 4095, multiplies by 10000 and divides by 4095 using integer
truncation. A full-scale reading of 4095 produces 10000. The intermediate
product cannot exceed 40950000.

## Run from the repository root

Use the pinned Rust and Lean toolchains. The following commands need no Mathlib.

```sh
cargo build --locked -p stc-driver --bin stc
target/debug/stc verify --coverage examples/verification/scaling/main.st examples/verification/scaling/driver.st
target/debug/stc emit-lean --pou Scale examples/verification/scaling/main.st examples/verification/scaling/driver.st
cd examples/verification/scaling
lake build
```

The driver reads a global. Its caller inherits that exclusion. Scale remains
eligible even though the program that calls it is outside the supported subset.
The compiler replaces its generated tree under `target/stc/lean/`. Keep proofs
here, outside that tree. After editing ST, regenerate before invoking Lake.
Stop on any emission error because the previous successful output can remain.

The default build proves only [Specification.lean](Specification.lean) against
the generated `run`. Lean quotes ST names such as `«raw»` and `«bounded»`.
[Checks.lean](Checks.lean) can be opened in VS Code with this same output.
It imports the specification and needs no compiler probes.

## Optional compiler verification

To work on [Agreement.lean](Agreement.lean), run from the repository root

```sh
target/debug/stc emit-lean --with-hir --pou Scale examples/verification/scaling/main.st examples/verification/scaling/driver.st
cd examples/verification/scaling
lake build CompilerVerification
```

This adds `hir` and `core` to the generated module. Regenerating without
`--with-hir` removes them. The agreement file needs this option whenever
you open it in the editor. The application proof works in either mode.

Lake does not run STC. If `Agreement.lean` reports an unknown `hir` or
`core`, repeat the emission above and check that it succeeded before
rebuilding. Lake can replay warnings from the shared semantics library.
Use `lake --log-level=error build CompilerVerification` to show errors only.

## What the proofs establish

- [Specification.lean](Specification.lean) states the clamped integer formula
  independently. For every representable DINT, the generated function succeeds
  with that result. Separate theorems establish endpoints, monotonicity, bounds
  and an error below one output count relative to the clamped rational formula.
- [Agreement.lean](Agreement.lean) checks that the generated core function
  terminates in the one-cycle interpreter harness with the same result as the
  direct definition. It relies on the generated shape and the reference
  machine's step counts. A change in lowering may require updating those proof
  steps even if the mathematical specification is unchanged.
- Neither theorem proves the Rust translator or the final binary correct.
  Both generated forms depend on STC's typed HIR. The runtime checks below
  compare concrete executions separately.

## Reproduce the compiled comparisons

From the repository root with a system Clang installed, run

```sh
cargo build --locked -p stc-runtime --target-dir target/test-runtime
python tools/ci/check_lean_emission.py
```

The script first checks the default build and editor checks. It then emits
the scaler with reference HIR and [probe functions](probes.st), builds the
proofs, audits their axioms, and checks the Lean results against one scan of
a compiled test program. Set `STC_CLANG` to the system Clang path if necessary.
The probe named Faulty moves multiplication ahead of clamping. On 2147483647
it traps with OVERFLOW in both models and the executable. The specification
still requires 10000. This witness catches a defect that checking only the
normal ADC range would miss.
