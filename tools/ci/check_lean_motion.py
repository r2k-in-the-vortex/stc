"""Compare generated Lean with successive calls on compiled FB instances."""
import subprocess
import tempfile
from pathlib import Path

from check_lean_emission import ROOT, STC, audit, compile_and_run

PROJECT = ROOT / "examples/verification/motion"


def run(*args):
    subprocess.run(args, cwd=PROJECT, check=True)


def cylinder(late):
    # Bits in declaration order. Entry is separate from the 100 motion calls.
    yield 1, "100100", "1000"
    yield 1, "101000", "0000"
    yield 1, "100000", "0000"  # held through completion
    yield 1, "011000", "0100"
    yield 1, "000100", "0000"
    yield 1, "110000", "0000"
    yield 1, "000000", "0000"
    yield 1, "101000", "0000"  # already there
    yield 1, "010000", "0100"
    yield 1, "100001", "0000"
    yield 1, "100000", "0000"  # no queued request
    for retract in (True, False):
        start = "011000" if retract else "100100"
        jam = "001000" if retract else "000100"
        busy = "0100" if retract else "1000"
        fault = "0001" if retract else "0010"
        opposite = "101000" if retract else "010100"
        for feedback in (False, True):
            yield 1, "000010", "0000"
            yield 1, start, busy
            yield 99, jam, busy
            if feedback:
                yield 1, "001100", "0000"
            else:
                yield 1, jam, busy if late and retract else fault
                yield 1, opposite, fault
                yield 1, "000001", fault


def drive(broken):
    for inputs, outputs in [
        ("100", "10"), ("010", "00"), ("010", "01"), ("100", "00"),
        ("100", "10"), ("101", "00"), ("110", "11" if broken else "00"),
    ]:
        yield 1, inputs, outputs


def compare(directory, sources):
    declarations, statements, expected, checks = [], [], [], []
    for name, samples, args, fields in [
        ("Cylinder", cylinder(False), "StartExtend StartRetract AtExtended AtRetracted RESET Cancel",
         "ExtendCmd RetractCmd ExtensionFault RetractionFault"),
        ("LateCylinder", cylinder(True), "StartExtend StartRetract AtExtended AtRetracted RESET Cancel",
         "ExtendCmd RetractCmd ExtensionFault RetractionFault"),
        ("ReversingDrive", drive(False), "Forward Reverse Stop", "ForwardCmd ReverseCmd"),
        ("BadDrive", drive(True), "Forward Reverse Stop", "ForwardCmd ReverseCmd"),
    ]:
        instance = "fb" + name
        declarations.append(f"{instance} : {name};")
        checks.extend([f"open Generated.P_{name.upper()} in", "#eval show IO Unit from do",
                       "  let mut st := init"])
        for n, bits, result in samples:
            values = ["true" if bit == "1" else "false" for bit in bits]
            params = ", ".join(f"{key} := {v}" for key, v in zip(args.split(), values))
            statements.append(f"FOR j := 1 TO {n} DO {instance}({params}); END_FOR;")
            checks.extend([f"  for _ in [:({n} : Nat)] do",
                           f"    match step st ⟨{', '.join(values)}⟩ with",
                           "    | .error _ => throw (IO.userError \"unexpected trap\")",
                           "    | .ok next => st := next"])
            for field, bit in zip(fields.split(), result):
                statements.append(f"Y{len(expected)} := {instance}.{field};")
                expected.append(bit == "1")
                checks.append(f"  if (outputs st).{field} != {str(expected[-1]).lower()} then"
                              f' throw (IO.userError "{name} {field} Y{len(expected)-1}")')
    roots = [f"Y{i} : BOOL;" for i in range(len(expected))]
    body = "\n".join(["VAR_GLOBAL", *roots, "END_VAR", "PROGRAM Main VAR j : DINT;",
                      *declarations, "END_VAR", *statements, "END_PROGRAM"])
    observed = compile_and_run(directory, body, sources=sources)
    for i, value in enumerate(expected):
        if observed[f"_ROOT::Y{i}"] != value:
            raise RuntimeError(f"compiled FB mismatch at Y{i}, expected {value}")
    return checks


def dispenser(directory, sources):
    # Read the instance before any call, then pause mid-batch and over-request.
    checks = ["open Generated.P_DISPENSER in", "example : (do", "  let mut st := init"]
    roots, statements = [], []
    samples = [(None, 6), (True, 4), (False, 4), (True, 2), (True, 0), (True, 0)]
    for index, (request, remaining) in enumerate(samples):
        if request is not None:
            statements.append(f"fb(Dispense := {request});")
            checks.append(f"  st ← step st ⟨{str(request).lower()}⟩")
        roots.append(f"Y{index} : DINT;")
        statements.append(f"Y{index} := fb.Remaining;")
        checks.append(f"  if (outputs st).Remaining != {remaining} then throw .range")
    body = "\n".join(["VAR_GLOBAL", *roots, "END_VAR", "PROGRAM Main VAR fb : Dispenser; END_VAR",
                      *statements, "END_PROGRAM"])
    observed = compile_and_run(directory, body, sources=sources)
    for index, (_, remaining) in enumerate(samples):
        if int(observed[f"_ROOT::Y{index}"]) != remaining:
            raise RuntimeError(f"dispenser mismatch at Y{index}, expected {remaining}")
    checks.append("  return st) = Except.ok ⟨0, 2⟩ := by rfl")
    return checks


def recorder(directory, sources):
    # A record input, retained record output, a reinitialized temporary and
    # inclusive CASE endpoints. The subrange crosses the USINT sign bit.
    statements, checks, roots = [], ["open Generated.P_RECORDER in", "example : (do",
                                      "  let mut st := init"], []
    # Explicit FALSE overrides TRUE while the omitted signed member inherits -7.
    roots.extend(["Y0 : DINT;", "Y1 : BOOL;"])
    statements.extend(["Y0 := fb.Saved.Code;", "Y1 := fb.Saved.Active;"])
    checks.append("  if st.Saved.Code != -7 || st.Saved.Active then throw .range")
    expected = [-7, False]
    for code, raw, saved, active, count in [
        (1, 0, 2, True, 8), (3, 127, 6, True, 16), (5, 128, 10, True, 24),
        (6, 200, 10, True, 32), (8, 129, 10, False, 40), (0, 1, 10, False, 41),
    ]:
        statements.extend([f"item.Code := {code};", "item.Active := TRUE;",
                           f"fb(Reading := item, Raw := USINT#{raw});"])
        checks.append(f"  st ← step st ⟨⟨{code}, true⟩, {raw}⟩")
        for field, ty, value in [("Saved.Code", "DINT", saved), ("Saved.Active", "BOOL", active),
                                 ("Level", "USINT", raw), ("Count", "DINT", count)]:
            roots.append(f"Y{len(expected)} : {ty};")
            statements.append(f"Y{len(expected)} := fb.{field};")
            expected.append(value)
            checks.append(f"  if st.{field} != {str(value).lower()} then throw .range")
    decl = "PROGRAM Main VAR fb : Recorder; item : Sample; END_VAR"
    body = "\n".join(["VAR_GLOBAL", *roots, "END_VAR", decl, *statements, "END_PROGRAM"])
    observed = compile_and_run(directory, body, sources=sources)
    for i, value in enumerate(expected):
        if int(observed[f"_ROOT::Y{i}"]) != value:
            raise RuntimeError(f"recorder mismatch at Y{i}, expected {value}")
    compile_and_run(directory, f"{decl} fb(Reading := item, Raw := USINT#201); END_PROGRAM",
                    trap="RANGE", sources=sources)
    checks.extend(["  return st) = Except.ok ⟨⟨10, false⟩, 1, 41⟩ := by rfl",
                   "open Generated.P_RECORDER in",
                   "example : step init ⟨⟨0, false⟩, 201⟩ = .error .range := by rfl"])
    return checks


def proofs():
    run(STC, "emit-lean", "main.st")
    run("lake", "--wfail", "build")
    run(STC, "emit-lean", "--with-hir", "main.st")
    run("lake", "--wfail", "build", "Motion", "CompilerVerification")
    for namespace, names in [
        ("Cylinder", "initial implements all_histories reachable_valid interlocked completion "
                     "latched progress bounded_return exact_deadline"),
        ("Drive", "implements interlocked reversal reversal_off"),
        ("Dispenser", "initial implements all_histories"),
        ("MotionCheck.Meter", "startup agreement histories"),
        ("MotionCheck.Axis", "startup agreement histories"),
        ("MotionCheck.Motor", "startup agreement histories"),
    ]:
        commands = ["import Agreement"] + [
            f"#print axioms {namespace}.{name}" for name in names.split()
        ]
        audit(PROJECT, "\n".join(commands) + "\n", namespace, set(names.split()))


def main():
    proofs()
    with tempfile.TemporaryDirectory() as tmp:
        directory = Path(tmp)
        text = (PROJECT / "main.st").read_text(encoding="utf-8")
        mutants = directory / "mutations.st"
        controllers = text.split("END_TYPE", 1)[1].split("FUNCTION_BLOCK Dispenser", 1)[0]
        changed = controllers.replace("BLOCK Cylinder", "BLOCK LateCylinder")
        changed = changed.replace("BLOCK ReversingDrive", "BLOCK BadDrive")
        changed = changed.replace(">= 99 THEN\n                    Mode := RetractAlarm",
                                  ">= 100 THEN\n                    Mode := RetractAlarm")
        mutants.write_text(changed.replace(" OR (Forward AND Reverse)", ""), encoding="utf-8")
        sources = [PROJECT / "main.st", PROJECT / "probes.st", mutants]
        checks = compare(directory, sources) + recorder(directory, sources)
        checks += dispenser(directory, sources)
        run(STC, "emit-lean", "--with-hir", *sources)
        run("lake", "--wfail", "build", "Generated")
        imports = [f"import Generated.P_{name}" for name in
                   ["CYLINDER", "LATECYLINDER", "REVERSINGDRIVE", "BADDRIVE", "RECORDER", "DISPENSER"]]
        subprocess.run(["lake", "env", "lean", "--stdin"], cwd=PROJECT, check=True,
                       input="\n".join(imports + checks) + "\n", text=True, encoding="utf-8")

    # Leave only the documented example in the editor after a successful run.
    run(STC, "emit-lean", "--with-hir", "main.st")


if __name__ == "__main__":
    main()
