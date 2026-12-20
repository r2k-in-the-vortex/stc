/- Optional compiler verification. Emit with --with-hir before building this proof.
The default application build checks only Specification. -/
import Generated.P_SCALE

open Generated.P_SCALE Stc.Application Stc.Sem Verification.Semantics

namespace Scaling

set_option maxRecDepth 4096
set_option maxHeartbeats 1000000

/-- Expose an intermediate state by reduction. Each `change` below must be
accepted by the kernel against the original fuelled run, including fuel usage. -/
private def advance (u : Stc.Hir.HirUnit) : Nat → State → State
  | 0, c => c
  | n+1, c => match step u c with
    | .step next => advance u n next
    | _ => c

private abbrev unitFor (x : Int) := harness hir x

private def atTest (u : Stc.Hir.HirUnit) (st : State) (fuel : Nat) (b : Bool) :=
  observe (runFuel u fuel {st with focus := .value ⟨.bool, boolPayload b⟩})

/-- Expose just the result of the current binary operation so the proof can
split on success or a trap. This reduces to the binaryR arm of stepValue. -/
private def completeOp (c : State) (result : Except Stc.Application.Trap Int) : Outcome :=
  match c.frames with
  | f :: fr =>
    match f.k with
    | cont :: rest =>
      match result.map (Value.ofInt (.int 32 true)) with
      | .error trap => .step { c with focus := .trapped trap cont.span }
      | .ok w => .step { c with focus := .value w, frames := { f with k := rest } :: fr }
    | _ => .stuck
  | _ => .stuck

private def atOp (u : Stc.Hir.HirUnit) (c : State) (fuel : Nat) (result : Except Stc.Application.Trap Int) :=
  observe (match completeOp c result with
    | .step c' => runFuel u fuel c'
    | .halt => .done c
    | .stuck => .stuck c)

theorem agreement (x : Int) (hx : dint.fits x = true) : core x = some (run x) := by
  simp only [core, runDInt, hx, ite_true, run, input, bind, Except.bind, pure, Except.pure]
  let u := unitFor x
  -- At steps 10 and 16 the interpreter has evaluated the two comparisons.
  let first := advance u 10 (initState u 1)
  change atTest u first 246 (decide (x < 0)) = _
  by_cases hl : x < 0
  · simp only [hl, decide_true, ite_true]
    rfl
  simp only [hl, decide_false, Bool.false_eq_true, ite_false]
  let afterFirst := {first with focus := Focus.value ⟨.bool, 0⟩}
  let second := advance u 6 afterFirst
  change atTest u second 240 (decide (4095 < x)) = _
  by_cases hh : 4095 < x
  · simp only [hh, decide_true, ite_true]
    rfl
  simp only [hh, decide_false, Bool.false_eq_true, ite_false]
  let afterSecond := {second with focus := Focus.value ⟨.bool, 0⟩}
  -- In the unclamped branch, share each checked result between both models.
  -- Splitting on the results avoids assuming overflow or division is safe.
  let product := advance u 13 afterSecond
  change atOp u product 226 (mul x 10000) = _
  cases mul x 10000 with
  | error t => rfl
  | ok y =>
    let next := match completeOp product (.ok y) with
      | .step c => c
      | _ => product
    let quotient := advance u 2 next
    change atOp u quotient 223 (Stc.Application.div y 4095) = _
    simp only []
    cases Stc.Application.div y 4095 <;> rfl

end Scaling
