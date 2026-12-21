"""Check composed Lean functions against the executable and the core interpreter."""
from pathlib import Path
import re
import subprocess
import tempfile

from check_lean_emission import ROOT, STC, audit, compile_and_run

PROJECT = ROOT / "examples/verification/sensor"
TRAPS = {"OVERFLOW": "overflow", "DIV_ZERO": "divZero", "RANGE": "range"}


def run(*args):
    subprocess.run(args, cwd=PROJECT, check=True)


def check_helper_edit(directory):
    # Only the helper changes. Lake must rebuild the imported root even though
    # the root's ST and direct Lean definition are byte-for-byte unchanged.
    root = PROJECT / "target/stc/lean/Generated/P_SCALESENSOR.lean"
    before = root.read_bytes()
    edited = directory / "edited.st"
    original = (PROJECT / "main.st").read_text(encoding="utf-8")
    edited.write_text(original.replace("UDINT#10000", "UDINT#11000"), encoding="utf-8")
    run(STC, "emit-lean", "--pou", "ScaleSensor", edited)
    if root.read_bytes() != before:
        raise RuntimeError("changing a helper unexpectedly changed the root definition")
    run("lake", "--wfail", "build", "Generated.P_SCALESENSOR")
    subprocess.run(["lake", "env", "lean", "--stdin"], cwd=PROJECT, check=True,
                   input="import Generated.P_SCALESENSOR\n"
                         "example : Generated.P_SCALESENSOR.run 7 = .ok 18 := by rfl\n",
                   text=True)


def probes(directory):
    # Each sample specifies the ST input and output types as well as the value.
    samples = []
    for name, values in {
        "ScaleSensor": [-2147483648, -1, 0, 1, 6, 7, 2048, 4095, 4096, 2147483647],
        "Reordered": [1, 3], "Choice": [-1, 0, 1, 2, 9],
        "SelectValue": [2], "SelectIndex": [1],
        "ReversedBounds": [1, 6, 11], "Magnitude": [-100, -7, 1],
        "Remainder": [3, -3], "WrapSign": [-1, 123],
    }.items():
        samples.extend((name, "DINT", "DINT", x) for x in values)
    samples.extend(("GuardedRatio", "DINT", "BOOL", x) for x in [0, 2, 10])
    samples.extend(("SmallCount", "DINT", "UINT", x) for x in [0, 65535])
    samples.append(("NarrowProduct", "UINT", "DINT", 6))
    bodies = []
    for ty in ("SINT", "INT", "DINT", "LINT", "USINT", "UINT", "UDINT", "ULINT",
               "BYTE", "WORD", "DWORD", "LWORD"):
        name = "Probe" + ty
        expr = (f"((NOT x) AND {ty}#15) OR (x XOR {ty}#7)" if ty.endswith(("BYTE", "WORD"))
                else f"((x + {ty}#3) * {ty}#2 - {ty}#1) MOD {ty}#8")
        bodies.append(f"FUNCTION {name} : {ty} VAR_INPUT x : {ty}; END_VAR "
                      f"{name} := {expr}; END_FUNCTION")
        samples.append((name, ty, ty, 11))
    path = directory / "widths.st"
    path.write_text("\n".join(bodies), encoding="utf-8")
    return samples, path


def compare(directory, sources, samples):
    statements, outputs = [], []
    for i, (fn, arg, ty, x) in enumerate(samples):
        outputs.append(f"Y{i} : {ty};")
        statements.append(f"Y{i} := {fn}({arg}#{x});")
    scan = "\n".join(["VAR_GLOBAL", *outputs, "END_VAR", "PROGRAM Main",
                      *statements, "END_PROGRAM"])
    observed = compile_and_run(directory, scan, sources=sources)
    ir = (directory / "probe.ll").read_text(encoding="utf-8")
    for width in (16, 32):
        if not re.search(rf"call .*@llvm\.umul\.with\.overflow\.i{width}\(.*i{width} 10000\)", ir):
            raise RuntimeError(f"missing checked i{width} sensor product")
    assertions = []

    def check(fn, x, value, core):
        name = f"Generated.P_{fn.upper()}"
        assertions.append(f"example : {name}.run ({x}) = {value} := by rfl")
        if core:
            assertions.append(f"example : {name}.core ({x}) = some ({value}) := by rfl")

    for i, (fn, arg, ty, x) in enumerate(samples):
        y = observed[f"_ROOT::Y{i}"]
        value = str(y).lower() if isinstance(y, bool) else str(int(y))
        check(fn, x, f".ok ({value})", arg == ty == "DINT")
    for fn, arg, x, ty, trap in [
        ("NarrowProduct", "UINT", 7, "DINT", "OVERFLOW"),
        ("Reordered", "DINT", 0, "DINT", "DIV_ZERO"),
        ("Magnitude", "DINT", -2147483648, "DINT", "OVERFLOW"),
        ("Remainder", "DINT", -1, "DINT", "OVERFLOW"),
        ("Remainder", "DINT", 0, "DINT", "DIV_ZERO"),
        ("SmallCount", "DINT", 65536, "UINT", "RANGE"),
        ("SelectValue", "DINT", 0, "DINT", "DIV_ZERO"),
        ("SelectIndex", "DINT", 0, "DINT", "DIV_ZERO"),
    ]:
        body = f"PROGRAM Main VAR y : {ty}; END_VAR y := {fn}({arg}#{x}); END_PROGRAM"
        compile_and_run(directory, body, trap=trap, sources=sources)
        check(fn, x, f".error .{TRAPS[trap]}", arg == ty == "DINT")
    return assertions


def main():
    run(STC, "emit-lean", "--pou", "ScaleSensor", "main.st")
    run("lake", "--wfail", "build")
    with tempfile.TemporaryDirectory() as tmp:
        directory = Path(tmp)
        check_helper_edit(directory)
        samples, widths = probes(directory)
        sources = [PROJECT / n for n in ("main.st", "mutation.st", "probes.st")] + [widths]
        run(STC, "emit-lean", "--with-hir", *sources)
        run("lake", "--wfail", "build", "Sensor", "CompilerVerification", "Generated")
        checks = compare(directory, sources, samples)
        imports = sorted({f"import Generated.P_{fn.upper()}" for fn, *_ in samples})
        names = {"correct", "convert_correct", "agreement"}
        audit(PROJECT, "\n".join(["import Specification", "import Agreement", *imports,
              *(f"#print axioms Sensor.{name}" for name in sorted(names)), *checks]),
              "Sensor", names)
        print(f"{len(checks)} sensor comparisons with compiled ST passed")


if __name__ == "__main__":
    main()
