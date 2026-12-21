# Proving a composed sensor conversion

An analog input produces a signed DINT reading. The required output is
hundredths of a percent. Saturate the input at 0 and 4095, multiply by
10000, then divide by 4095 with truncation. No DINT input may trap.

[ScaleSensor](main.st) calls two helpers. `ClampRaw` limits the reading.
`ConvertCounts` receives a UINT and widens it to UDINT before multiplying.
The largest product is 40,950,000. The final quotient fits a DINT.

## Application proof

Run from the repository root with the pinned Rust and Lean toolchains.
The example has its own generated tree so it can coexist with the
[original scaler](../scaling/README.md).

```sh
cargo build --locked -p stc-driver --bin stc
cd examples/verification/sensor
../../../target/debug/stc verify --coverage main.st mutation.st probes.st
../../../target/debug/stc emit-lean --pou ScaleSensor main.st
lake build
```

Check that emission succeeds before building. The manifest in
`target/stc/lean/` lists the two helpers and then the selected root.
Open [Specification.lean](Specification.lean). The theorem `Sensor.correct`
proves that `run` returns the mathematical result for every valid DINT.
[Facts.lean](Facts.lean) supplies the bounds for the intermediate operations.
After editing any ST helper, regenerate and rebuild.

## Optional compiler verification

From the same example directory, generate the linked HIR as well.

```sh
../../../target/debug/stc emit-lean --with-hir --pou ScaleSensor main.st
lake build CompilerVerification
```

[Agreement.lean](Agreement.lean) proves that the reference interpreter
executes the generated root and its helpers within 256 steps and returns
the direct Lean result for all DINT inputs. This proof depends on the
machine's step counts. It is independent of the mathematical specification.
The default application build needs no agreement proof.

## Catching a width error

[NarrowProduct](mutation.st) widens the product too late. At count 6 both
functions return 14. At count 7 the correct output is 17, but 70,000 exceeds
the UINT maximum of 65,535 and the mutation traps with `OVERFLOW`.

Run the compiler checks from the repository root with a system Clang.

```sh
cargo build --locked -p stc-runtime --target-dir target/test-runtime
python tools/ci/check_lean_sensor.py
```

The checks inspect the LLVM multiplication widths, change a helper and
observe its caller, audit proof dependencies and compare compiled scans
with Lean. [Additional probes](probes.st) exercise selector arguments,
conversions and named calls. In `Reordered(0)` the first supplied argument
divides by zero before the other argument can overflow. These concrete
checks do not prove the compiler or executable correct for all inputs.
