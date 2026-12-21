/- Optional compiler verification. Emit with --with-hir first.
The default Lake target checks Specification alone. -/
import Generated.P_SCALESENSOR
import Facts

namespace Sensor

open Generated Generated.P_SCALESENSOR Stc.Application Stc.Sem Verification.Semantics

set_option maxRecDepth 8192
set_option maxHeartbeats 3000000

-- Reduce the actual interpreter between checked scalar operations.
private def advance (unit : Stc.Hir.HirUnit) : Nat → State → State
  | 0, c => c
  | n+1, c => match step unit c with
    | .step next => advance unit n next
    | _ => c

private def pop (c : State) : State :=
  match c.frames with
  | f :: fr => {c with frames := {f with k := f.k.tail} :: fr}
  | [] => c

private def finish (isCall : Bool) (c : State) (r : Except Stc.Application.Trap Value) : Outcome :=
  match r with
  | .error t => .step {(if isCall then pop c else c) with focus := .trapped t s}
  | .ok v => .step {pop c with focus := .value v}

private def resume (isCall : Bool) (unit : Stc.Hir.HirUnit) (fuel : Nat) (c : State)
    (r : Except Stc.Application.Trap Value) :=
  observe (match finish isCall c r with
    | .step next => runFuel unit fuel next
    | .halt => .done c
    | .stuck => .stuck c)

private def delivered (c : State) (v : Value) := {pop c with focus := .value v}

-- Each change checks the number of machine steps and the function table
-- against the emitted HIR. No mathematical specification is imported.
theorem agreement (x : Int) (hx : dint.fits x = true) : core x = some (run x) := by
  let unit := composedHarness hir helpers x
  let n := Stc.Exact.limit 0 x 4095
  have h : 0 ≤ n ∧ n ≤ 4095 := clipped x
  have hr := result_ok (n * 10000 / 4095) (by omega)
  simp only [core, runComposed, hx, ite_true]
  let a := advance unit 17 (initState unit 1)
  change resume true unit 238 a (evalStd .limit [⟨d, 0⟩, ⟨d, x⟩, ⟨d, 4095⟩]) = _
  rw [clamp_ok]
  let b := advance unit 5 (delivered a ⟨d, n⟩)
  change resume false unit 232 b (evalCast d u n) = _
  rw [narrow_ok n h]
  let c := advance unit 7 (delivered b ⟨u, n⟩)
  change resume false unit 224 c (evalCast u w n) = _
  rw [widen_ok n h]
  let e := advance unit 2 (delivered c ⟨w, n⟩)
  change resume false unit 221 e ((w.layout.mul n 10000).map (Value.ofInt w)) = _
  rw [product_ok n h]
  let f := advance unit 2 (delivered e ⟨w, n * 10000⟩)
  change resume false unit 218 f ((w.layout.div (n * 10000) 4095).map (Value.ofInt w)) = _
  rw [quotient_ok n h]
  let g := delivered f ⟨w, n * 10000 / 4095⟩
  change resume false unit 217 g (evalCast w d (n * 10000 / 4095)) = _
  rw [hr]
  change some (Except.ok (n * 10000 / 4095)) = some (run x)
  unfold n at h hr ⊢
  simp only [run, P_CLAMPRAW.run, P_CONVERTCOUNTS.run, input, hx, ite_true, standard,
    clamp_ok, Stc.Application.cast, narrow_ok _ h, checkInput, count_fits _ h,
    widen_ok _ h, product_ok _ h, quotient_ok _ h, hr, Except.map, bind, Except.bind,
    pure, Except.pure]

end Sensor
