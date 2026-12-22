/- Optional compiler checks. Generate with --with-hir before building
CompilerVerification. The default target checks the application alone. -/
import Specification
import Lean.Elab.Tactic.Basic

namespace MotionCheck
open Stc.Application Stc.Sem Verification.Semantics

set_option maxRecDepth 8192
set_option maxHeartbeats 4000000

abbrev Slots := List Value

def start (u : Stc.Hir.HirUnit) (slots : Slots) : Stc.Sem.State :=
  { initState u 1 with frames := [
    { kind := .program, params := [], locals := slots, result := none,
      k := [], expect := none, loopCtx := LoopCtx.top }] }

def observeSlots : RunResult → Option (Except Stc.Application.Trap Slots)
  | .done c =>
    match c.focus, c.frames with
    | .trapped t _, _ => some (.error t)
    | .halted, [frame] => some (.ok frame.locals)
    | _, _ => none
  | _ => none

def run (u : Stc.Hir.HirUnit) (slots : Slots) :=
  observeSlots (runFuel u 256 (start u slots))

-- Each call overwrites every input. Carry only the persistent slots forward.
def call (u : Stc.Hir.HirUnit) (args persistent : Slots) :=
  (run u (args ++ persistent)).map (fun r => r.map (List.drop args.length))

namespace Motor
open Generated.P_REVERSINGDRIVE
def unit : Stc.Hir.HirUnit := ⟨[], helpers, hir, hir.span⟩
def store (st : Generated.P_REVERSINGDRIVE.State) := (encode st ⟨false,false,false⟩).drop 3
def refStep (slots : Slots) (i : Inputs) := call unit ((encode init i).take 3) slots

theorem startup : initial = encode init ⟨false,false,false⟩ := by rfl

theorem agreement (st : Generated.P_REVERSINGDRIVE.State) (i : Inputs) :
    refStep (store st) i = some ((Generated.P_REVERSINGDRIVE.step st i).map store) := by
  obtain ⟨f,r⟩ := st
  obtain ⟨x,y,z⟩ := i
  cases f <;> cases r <;> cases x <;> cases y <;> cases z <;> rfl

theorem histories (xs : List Inputs) :
    referenceTrace refStep (initial.drop 3) xs =
      some ((trace Generated.P_REVERSINGDRIVE.step init xs).map store) :=
  trace_agreement (refStep := refStep) (step := Generated.P_REVERSINGDRIVE.step) (s := init) store
    (P := fun _ => True) (fun s i _ => agreement s i)
    (by intros; trivial) trivial xs
end Motor

namespace Meter
open Generated.P_DISPENSER Dispenser
abbrev Instance := Generated.P_DISPENSER.State
def unit : Stc.Hir.HirUnit := ⟨[], helpers, hir, hir.span⟩
def store (st : Instance) := (encode st ⟨false⟩).drop 1
def refStep (slots : Slots) (i : Inputs) := call unit ((encode init i).take 1) slots

theorem startup : Generated.P_DISPENSER.initial = encode (stock 3) ⟨false⟩ := by rfl

theorem agreement (n : Nat) (h : n ≤ 3) (i : Inputs) :
    refStep (store (stock n)) i = some ((Generated.P_DISPENSER.step (stock n) i).map store) := by
  obtain ⟨b⟩ := i
  have casesN : n = 0 ∨ n = 1 ∨ n = 2 ∨ n = 3 := by omega
  rcases casesN with rfl | rfl | rfl | rfl <;> cases b <;> rfl

theorem histories (xs : List Inputs) :
    referenceTrace refStep (Generated.P_DISPENSER.initial.drop 1) xs =
      some ((trace Generated.P_DISPENSER.step init xs).map store) := by
  apply trace_agreement (refStep := refStep) (step := Generated.P_DISPENSER.step)
    (s := init) store (P := fun s => ∃ n ≤ 3, s = stock n) _ _ ⟨3, by decide, rfl⟩ xs
  · rintro _ i ⟨n,h,rfl⟩
    exact agreement n h i
  · rintro _ i next ⟨n,h,rfl⟩ he
    rw [implements n h i] at he
    exact ⟨_, Nat.le_trans (Nat.sub_le _ _) h, (Except.ok.inj he).symm⟩
end Meter

private def advance (unit : Stc.Hir.HirUnit) : Nat → State → State
  | 0, c => c
  | n+1, c => match step unit c with
    | .step next => advance unit n next
    | _ => c

private def pop (c : State) : State :=
  match c.frames with
  | f :: fr => {c with frames := {f with k := f.k.tail} :: fr}
  | [] => c

private def finish (c : State) (r : Except Stc.Application.Trap Value) : Outcome :=
  match r with
  | .error t => .step {c with focus := .trapped t Generated.P_CYLINDER.s}
  | .ok v => .step {pop c with focus := .value v}

private def resume (unit : Stc.Hir.HirUnit) (fuel : Nat) (c : State)
    (r : Except Stc.Application.Trap Value) :=
  observeSlots (match finish c r with
    | .step next => runFuel unit fuel next
    | .halt => .done c
    | .stuck => .stuck c)

private def delivered (c : State) (v : Value) := {pop c with focus := .value v}

namespace Axis
open Generated.P_CYLINDER
abbrev Instance := Generated.P_CYLINDER.State
def unit : Stc.Hir.HirUnit := ⟨[], helpers, hir, hir.span⟩
def store (st : Instance) := (encode st ⟨false,false,false,false,false,false⟩).drop 6
def refStep (slots : Slots) (i : Inputs) := call unit ((encode init i).take 6) slots

theorem startup : initial = encode init ⟨false,false,false,false,false,false⟩ := by rfl

private theorem zero_or : bitOrVal .bool 0 0 = 0 := by decide +kernel

-- With neither cancellation nor feedback, both directions take the same
-- sequence of interpreter steps through the guard, comparison and addition.
private theorem stroke (dir : Cylinder.Stroke) (a b c e p q x y other : Bool) (k : Int)
    (ha : dint.add k 1 = .ok (k+1)) :
    let st : Instance := ⟨a,b,c,e,Cylinder.moving dir,k,p,q⟩
    let i : Inputs := match dir with
      | .extend => ⟨x,y,false,other,false,false⟩
      | .retract => ⟨x,y,other,false,false,false⟩
    refStep (store st) i = some (.ok (store (Cylinder.next st i))) := by
  cases dir <;> intro st i
  all_goals
    let a₀ := advance unit 11 (start unit (encode st i))
    have h12 : Stc.Sem.step unit a₀ = .step (delivered a₀ ⟨.bool, 0⟩) := by
      rw [← zero_or]
      rfl
    change (observeSlots (runFuel unit 245 a₀)).map
      (fun r => r.map (List.drop 6)) = _
    rw [runFuel, h12]
    let u := advance unit 5 (delivered a₀ ⟨.bool, 0⟩)
    change (resume unit 238 u (.ok ⟨.bool, boolPayload (decide (99 ≤ k))⟩)).map
      (fun r => r.map (List.drop 6)) = _
    have equiv : k + 1 ≥ 100 ↔ 99 ≤ k := by omega
    by_cases h : 99 ≤ k
    · rw [decide_eq_true h]
      simp only [st, i, Cylinder.moving, Cylinder.next, Cylinder.travel, Cylinder.target, equiv, h, ite_true]
      rfl
    · rw [decide_eq_false h]
      let v := advance unit 6 (delivered u ⟨.bool, 0⟩)
      change (resume unit 231 v ((dint.add k 1).map (Value.ofInt (.int 32 true)))).map
        (fun r => r.map (List.drop 6)) = _
      rw [ha]
      simp only [st, i, Cylinder.moving, Cylinder.next, Cylinder.travel, Cylinder.target, equiv, h, ite_false]
      rfl

-- The elaborator can get stuck reducing bitwise operations in an open frame.
-- Supply Eq.refl of the expected result. The kernel must still reduce the
-- interpreter to that result or it rejects the declaration.
open Lean Meta Elab Tactic in
elab "checkSlots" : tactic => withMainContext do
  let goal ← getMainGoal
  let some (_, _, rhs) := (← whnf (← goal.getType)).eq? | throwError "expected equality"
  goal.assign (← mkEqRefl rhs)
  replaceMainGoal []

theorem agreement (st : Instance) (i : Inputs) (hv : Cylinder.Valid st) :
    refStep (store st) i = some ((Generated.P_CYLINDER.step st i).map store) := by
  rw [Cylinder.implements _ _ hv]
  have ha : dint.add st.Elapsed 1 = .ok (st.Elapsed + 1) := by
    rw [Stc.Exact.IntType.add_ok, Stc.Exact.IntType.fits_iff]
    change (-2147483648 ≤ _ ∧ _ ≤ 2147483647) ∧ _
    have hlo := hv.1
    have hhi := hv.2.1
    omega
  obtain ⟨a,b,c,e,m,k,p,q⟩ := st
  obtain ⟨x,y,z,t,r,l⟩ := i
  cases r
  · cases m
    · cases l
      · cases x <;> cases y
        · checkSlots
        · cases q <;> cases t <;> checkSlots
        · cases p <;> cases z <;> checkSlots
        · checkSlots
      · checkSlots
    · cases l
      · cases z
        · exact stroke .extend a b c e p q x y t k ha
        · checkSlots
      · checkSlots
    · cases l
      · cases t
        · exact stroke .retract a b c e p q x y z k ha
        · checkSlots
      · checkSlots
    · checkSlots
    · checkSlots
  · checkSlots

theorem histories (xs : List Inputs) :
    referenceTrace refStep (initial.drop 6) xs =
      some ((trace Generated.P_CYLINDER.step init xs).map store) := by
  apply trace_agreement (refStep := refStep) (step := Generated.P_CYLINDER.step)
    (s := init) store agreement _ Cylinder.initial xs
  intro st i next hv he
  rw [Cylinder.implements st i hv] at he
  cases he
  exact Cylinder.valid_next _ _ hv

end Axis
end MotionCheck
