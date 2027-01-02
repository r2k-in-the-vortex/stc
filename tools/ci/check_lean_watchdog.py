"""Check the two-channel contract and replay ordinary FB calls on both backends."""
import subprocess
import tempfile
from pathlib import Path

from check_lean_emission import ROOT, STC, audit, compile_and_run

PROJECT = ROOT / "examples/verification/watchdog"


def run(*args, **kwargs):
    subprocess.run(args, cwd=PROJECT, check=True, **kwargs)


def proofs():
    run(STC, "emit-lean", "main.st")
    run("lake", "--wfail", "build")
    run(STC, "emit-lean", "--with-hir", "main.st")
    run("lake", "--wfail", "build", "Watchdog", "CompilerVerification")
    for namespace, names in [
        ("Channel", "startup implements stale timeout before_deadline duplicates recovery deadline"),
        ("Monitor", "startup implements history isolation"),
        ("CheckMonitor", "startup channelA channelB agreement histories"),
    ]:
        commands = ["import Agreement"] + [
            f"#print axioms {namespace}.{name}" for name in names.split()
        ]
        audit(PROJECT, "\n".join(commands) + "\n", namespace, set(names.split()))


def samples(mutant):
    # A repeats 2 after recovery. B starts later with a negative sequence,
    # receives an older packet, then receives fresh data on the deadline.
    yield (True, 1, False, 0), (True, True)
    yield (True, 2, True, -5), (False, True)
    yield (True, 2, True, -3), (False, False)
    yield (True, 2, True, -4), (False, False)
    yield (True, 2, False, 8), (not mutant, False)
    yield (True, 3, True, 0), (not mutant, False)
    yield (False, 4, False, 0), (not mutant, False)
    yield (True, 4, False, 0), (not mutant, False)
    yield (True, 5, False, 0), (False, True)


def batches():
    # A skipped instance retains Total=1. First omission uses 7. Then
    # each call adds the remembered amount plus a fresh temporary of 1.
    yield (False, True, True, 42), (1, False)
    yield (True, False, False, 0), (9, True)
    yield (True, True, True, 2), (15, True)
    yield (False, True, True, 99), (15, True)
    yield (True, False, True, 0), (21, True)
    yield (True, True, False, -5), (17, True)


def compare(directory, sources):
    expected, roots, declarations, body, lean = [], [], [], [], []
    for name, fields, rows in [
        ("CommunicationMonitor", ["AlarmA", "AlarmB"], samples(False)),
        ("FaultyMonitor", ["AlarmA", "AlarmB"], samples(True)),
        ("Station", ["Result", "Running"], batches()),
    ]:
        fb = "fb" + name
        declarations.append(f"{fb} : {name};")
        lean += [f"open Generated.P_{name.upper()} in", "#eval show IO Unit from do",
                 "  let mut st := init"]
        for args, values in rows:
            args = ", ".join(str(x).lower() for x in args)
            body.append(f"{fb}({args});")
            lean += [f"  match step st ⟨{args}⟩ with",
                     '  | .error _ => throw (IO.userError "unexpected trap")',
                     "  | .ok next => st := next"]
            for field, value in zip(fields, values):
                key = f"Y{len(expected)}"
                ty = "BOOL" if isinstance(value, bool) else "DINT"
                roots.append(f"{key} : {ty};")
                body.append(f"{key} := {fb}.{field};")
                expected.append(value)
                lean.append(f"  if (outputs st).{field} != {str(value).lower()} then"
                            f' throw (IO.userError "{name}.{field} at {key}")')
    program = "\n".join(["VAR_GLOBAL", *roots, "END_VAR", "PROGRAM Main VAR",
                         *declarations, "END_VAR", *body, "END_PROGRAM"])
    observed = compile_and_run(directory, program, sources=sources)
    for index, value in enumerate(expected):
        if int(observed[f"_ROOT::Y{index}"]) != value:
            raise RuntimeError(f"compiled Y{index} expected {value}, got {observed[f'_ROOT::Y{index}']}")
    return lean


def traps(directory, sources):
    checks = []
    for first, trap, lean in [("true", "DIV_ZERO", "divZero"), ("false", "OVERFLOW", "overflow")]:
        args = f"2147483647, 0, {first}"
        body = f"PROGRAM Main VAR fb : TrapOrder; END_VAR fb({args}); END_PROGRAM"
        compile_and_run(directory, body, trap=trap, sources=sources)
        checks += ["open Generated.P_TRAPORDER in",
                   f"example : step init ⟨{args}⟩ = .error .{lean} := by rfl"]
    return checks


def transfers(directory, sources):
    # Start above 16 bits so that a partial copy cannot look like sign extension.
    program = """VAR_GLOBAL A, B, C : DINT; M : WORD; END_VAR
PROGRAM Main VAR fb : SampleReceiver; END_VAR
    fb(10);
    A := fb.Wide; B := fb.Positive; M := fb.Mask; C := fb.Checked;
END_PROGRAM"""
    observed = compile_and_run(directory, program, sources=sources)
    for field, expected in {"A": -2, "B": 65535, "M": 255, "C": 10}.items():
        if int(observed[f"_ROOT::{field}"]) != expected:
            raise RuntimeError(f"wrong compiled transfer for {field}: {observed}")
    compile_and_run(directory, program.replace("fb(10)", "fb(11)"), trap="RANGE", sources=sources)
    # Check the entire encoded instance, including child input memory. A stuck
    # interpreter or exhausted fuel is distinct from the expected range trap.
    return ["""
namespace CheckTransfers
open Generated.P_SAMPLERECEIVER Verification.Semantics
def unit : Stc.Hir.HirUnit := ⟨[], helpers, hir, hir.span⟩
def replay (i : Inputs) : Option (Except Stc.Application.Trap (List Stc.Sem.Value)) :=
  let start := { Stc.Sem.initState unit 1 with frames := [
    { kind := .program, params := [], locals := encode init i, result := none,
      k := [], expect := none, loopCtx := Stc.Sem.LoopCtx.top }] }
  match runFuel unit 256 start with
  | .done c =>
    match c.focus, c.frames with
    | .halted, [f] => some (.ok f.locals)
    | .trapped t _, _ => some (.error t)
    | _, _ => none
  | _ => none
example : initial = encode init ⟨0⟩ := by rfl
example : (step init ⟨10⟩).map outputs = .ok ⟨-2, 65535, 255, 10⟩ := by rfl
example : replay ⟨10⟩ = some ((step init ⟨10⟩).map (encode · ⟨10⟩)) := by rfl
example : step init ⟨11⟩ = .error .range := by rfl
example : replay ⟨11⟩ = some (.error .range) := by rfl
end CheckTransfers
"""]


def main():
    proofs()
    with tempfile.TemporaryDirectory() as tmp:
        directory = Path(tmp)
        source = (PROJECT / "main.st").read_text(encoding="utf-8")
        mutant = directory / "fault.st"
        mutant.write_text(source.replace("Watchdog", "FaultyWatchdog")
                          .replace("CommunicationMonitor", "FaultyMonitor")
                          .replace("Sequence > LastAccepted", "Sequence >= LastAccepted"),
                          encoding="utf-8")
        sources = [PROJECT / "main.st", PROJECT / "probes.st", mutant]
        checks = compare(directory, sources) + traps(directory, sources) + transfers(directory, sources)
        run(STC, "emit-lean", "--with-hir", *sources)
        run("lake", "--wfail", "build", "Generated")
        imports = [f"import Generated.P_{name}" for name in
                   ["COMMUNICATIONMONITOR", "FAULTYMONITOR", "STATION", "TRAPORDER", "SAMPLERECEIVER"]]
        run("lake", "env", "lean", "--stdin", input="\n".join(imports + checks) + "\n",
            text=True, encoding="utf-8")
    run(STC, "emit-lean", "--with-hir", "main.st")


if __name__ == "__main__":
    main()
