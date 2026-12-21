"""Check the Phase 1a showcase against generated Lean and compiled ST scans."""

import json
import os
from pathlib import Path
import re
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
PROJECT = ROOT / "examples/verification/scaling"
STC = ROOT / "target/debug" / ("stc.exe" if os.name == "nt" else "stc")
RUNTIME = ROOT / "target/test-runtime/debug" / (
    "stc_runtime.lib" if os.name == "nt" else "libstc_runtime.a"
)
SOURCES = [PROJECT / "main.st", PROJECT / "probes.st"]
VECTORS = {
    "Scale": [(-2147483648,), (-1,), (0,), (1,), (2048,), (4094,), (4095,),
              (4096,), (2147483647,)],
    "Guarded": [(0, True), (0, False), (2, True), (11, True)],
    "Toggle": [(a, b) for a in [True, False] for b in [True, False]],
    "Adjust": [(-4,), (0,), (5,), (6,)],
}


def compile_and_run(directory, body, trap=None, sources=SOURCES):
    source = directory / "scan.st"
    source.write_text(body, encoding="utf-8")
    args = [STC, "build", *sources, source, "--name", "probe", "--emit=ir,exe",
            "--out-dir", directory, "--runtime", RUNTIME]
    if os.environ.get("STC_CLANG"):
        args.extend(["--clang", os.environ["STC_CLANG"]])
    subprocess.run(args, cwd=directory, check=True)
    exe = directory / ("probe.exe" if os.name == "nt" else "probe")
    snapshot = directory / "snapshot.json"
    result = subprocess.run([exe, "--cycles", "1", "--snapshot", snapshot],
                            cwd=directory, capture_output=True, text=True)
    if trap:
        if result.returncode != 4 or not re.search(
                rf'stc: runtime trap: "?{trap}\b', result.stderr):
            raise RuntimeError(f"expected {trap}, got {result.returncode}: {result.stderr}")
        print(f"Compiled witness trapped {trap} as expected")
        return {}
    if result.returncode:
        raise RuntimeError(result.stderr)
    data = json.loads(snapshot.read_text(encoding="utf-8"))
    if data["cycles"] != 1:
        raise RuntimeError("expected a single completed scan")
    return {root["key"]: root["value"] for root in data["roots"] if root["consistent"]}


def comparisons(directory):
    samples = [(fn, args) for fn, inputs in VECTORS.items() for args in inputs]
    declarations, statements = [], []
    for i, (fn, args) in enumerate(samples):
        ty = "BOOL" if fn in ("Guarded", "Toggle") else "DINT"
        params = ", ".join(str(x).upper() if isinstance(x, bool) else f"DINT#{x}"
                           for x in args)
        declarations.append(f"Y{i} : {ty};")
        statements.append(f"Y{i} := {fn}({params});")
    source = "\n".join(["VAR_GLOBAL", *declarations, "END_VAR", "PROGRAM Main",
                        *statements, "END_PROGRAM"])
    observations = compile_and_run(directory, source)
    checks = []
    for i, (fn, args) in enumerate(samples):
        result = observations[f"_ROOT::Y{i}"]
        literal = str(result).lower() if isinstance(result, bool) else str(int(result))
        params = " ".join(f"({str(x).lower()})" for x in args)
        name = f"P_{fn.upper()}"
        checks.append(f"example : {name}.run {params} = .ok ({literal}) := by rfl")
        if fn in ("Scale", "Adjust"):
            checks.append(f"example : {name}.core {params} = some (.ok ({literal})) := by rfl")
    return "\n".join(checks)


def audit(project, source, namespace, expected):
    result = subprocess.run(["lake", "env", "lean", "--stdin"], cwd=project,
                            input=source, text=True,
                            encoding="utf-8", stdout=subprocess.PIPE)
    print(result.stdout)
    result.check_returncode()
    permitted = {"propext", "Classical.choice", "Quot.sound"}
    for name, dependencies in re.findall(
        rf"'{namespace}\.(\w+)' (?:depends on axioms: \[([^\]]*)\]|does not depend on any axioms)",
        result.stdout,
    ):
        extra = set(dependencies.split(", ")) - permitted - {""}
        if extra:
            raise RuntimeError(f"unreviewed axioms in {name}: {extra}")
        expected.discard(name)
    if expected:
        raise RuntimeError(f"missing theorem audits: {expected}")


def main():
    # Reproduce the application walkthrough without any optional modules.
    subprocess.run([STC, "emit-lean", "--pou", "Scale", SOURCES[0], PROJECT / "driver.st"],
                   cwd=ROOT, check=True)
    subprocess.run(["lake", "build"], cwd=PROJECT, check=True)
    subprocess.run(["lake", "env", "lean", "Checks.lean"], cwd=PROJECT, check=True)

    # Compiler verification additionally exercises the interpreter and probes.
    subprocess.run([STC, "emit-lean", "--with-hir", *SOURCES, PROJECT / "driver.st"],
                   cwd=ROOT, check=True)
    subprocess.run(["lake", "build", "Scaling", "CompilerVerification", "Generated"], cwd=PROJECT, check=True)
    with tempfile.TemporaryDirectory() as tmp:
        directory = Path(tmp)
        checks = comparisons(directory)
        compile_and_run(directory, "PROGRAM Main\nVAR y : DINT; END_VAR\n"
                        "y := Faulty(DINT#2147483647);\nEND_PROGRAM\n", trap="OVERFLOW")
        imports = "import Agreement\n" + "".join(
            f"import Generated.P_{fn.upper()}\n" for fn in [*VECTORS, "Faulty"]
        )
        prelude = imports + (PROJECT / "Checks.lean").read_text(encoding="utf-8")
        prelude += """
open Generated
#print axioms Scaling.agreement
example : P_FAULTY.run 2147483647 = .error .overflow := by rfl
example : P_FAULTY.core 2147483647 = some (.error .overflow) := by rfl
example : P_ADJUST.run (-2147483648) = .error .overflow := by rfl
"""
        audit(PROJECT, prelude + "\n" + checks, "Scaling",
              {"correct", "agreement", "bounds", "endpoints", "monotone", "error_bound"})
        print(f"{len(checks.splitlines())} comparisons with compiled ST passed")


if __name__ == "__main__":
    main()
