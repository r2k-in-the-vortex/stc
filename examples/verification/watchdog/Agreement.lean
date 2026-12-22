/- Optional compiler check. Only Specification.lean is required by default. -/
import Specification
import Lean.Elab.Tactic.Basic

namespace CheckMonitor
open Generated.P_COMMUNICATIONMONITOR Stc.Sem Verification.Semantics
abbrev Instance := Generated.P_COMMUNICATIONMONITOR.State
abbrev Machine := Stc.Sem.State
def unit : Stc.Hir.HirUnit := ⟨[], helpers, hir, hir.span⟩

def start (st : Instance) (i : Inputs) : Machine :=
  { initState unit 1 with frames := [
    { kind := .program, params := [], locals := encode st i, result := none,
      k := [], expect := none, loopCtx := LoopCtx.top }] }

def middle (st : Instance) (i : Inputs) : Machine :=
  { start st i with focus := .stmts (hir.body.drop 4) LoopCtx.top }

def finish (st : Instance) (i : Inputs) : Machine :=
  { start st i with focus := .halted, cycles := 1, cyclesLeft := 0 }

theorem startup : initial = encode init ⟨false,0,false,0⟩ := by rfl

-- Stop at the second channel's first input write or the halted state.
def boundary (c : Machine) : Bool :=
  match c.focus, c.frames with
  | .stmts ss _, [f] => f.k.isEmpty && ss.length == 4
  | _, _ => false

def advance (stop : Bool) : Nat → Machine → Machine
  | 0, c => c
  | n+1, c =>
    if stop && boundary c then c else
    match Stc.Sem.step unit c with
    | .step next => advance stop n next
    | _ => c

theorem reaches (stop : Bool) (n : Nat) (c : Machine) : Steps unit c (advance stop n c) := by
  induction n generalizing c with
  | zero => exact .refl _
  | succ n ih =>
    rw [advance]
    split
    · exact .refl _
    · cases h : Stc.Sem.step unit c with
      | step next => exact .step h (ih next)
      | halt | stuck => exact .refl _

-- The first 22 steps of a received sample with a predecessor end at the
-- signed comparison. Expose only that value before splitting on its result.
def compared (c : Machine) (v : Bool) : Machine :=
  match c.frames with
  | f :: rest => {c with frames := { f with k := f.k.tail } :: rest,
                         focus := .value ⟨.bool, boolPayload v⟩}
  | [] => c

def afterA (st : Instance) (i : Inputs) : Instance :=
  let a := Channel.transition st.ChannelA (Monitor.left i)
  {st with ChannelA := a, ChannelA'inputs := Monitor.left i, AlarmA := a.Alarm}

def afterB (st : Instance) (i : Inputs) : Instance :=
  let b := Channel.transition st.ChannelB (Monitor.right i)
  {st with ChannelB := b, ChannelB'inputs := Monitor.right i, AlarmB := b.Alarm}

-- As in the motion example, ask the kernel to check definitional equality
-- directly rather than unfolding bit operations in the elaborator.
open Lean Meta Elab Tactic in
elab "checkMachine" : tactic => withMainContext do
  let goal ← getMainGoal
  let some (_, _, rhs) := (← whnf (← goal.getType)).eq? | throwError "expected equality"
  goal.assign (← mkEqRefl rhs)
  replaceMainGoal []

set_option maxRecDepth 8192
set_option maxHeartbeats 6000000

theorem channelA (st : Instance) (i : Inputs) :
    advance true 80 (start st i) = middle (afterA st i) i := by
  obtain ⟨aa,bb,⟨alarm,seen,last,good,once,twice⟩,u,other,v⟩ := st
  obtain ⟨r,x,p,q⟩ := i
  cases r
  · cases twice <;> checkMachine
  cases seen
  · cases good <;> checkMachine
  let c := advance true 21 (start ⟨aa,bb,⟨alarm,true,last,good,once,twice⟩,u,other,v⟩ ⟨true,x,p,q⟩)
  have eq : advance true 80 (start ⟨aa,bb,⟨alarm,true,last,good,once,twice⟩,u,other,v⟩ ⟨true,x,p,q⟩) =
      advance true 58 (compared c (decide (last < x))) := by checkMachine
  rw [eq]
  simp only [afterA, Channel.transition, Monitor.left]
  by_cases h : last < x <;> simp [h]
  · cases good <;> checkMachine
  · cases twice <;> checkMachine

theorem channelB (st : Instance) (i : Inputs) :
    advance false 80 (middle st i) = finish (afterB st i) i := by
  obtain ⟨aa,bb,other,u,⟨alarm,seen,last,good,once,twice⟩,v⟩ := st
  obtain ⟨p,q,r,x⟩ := i
  cases r
  · cases twice <;> checkMachine
  cases seen
  · cases good <;> checkMachine
  let c := advance false 21 (middle ⟨aa,bb,other,u,⟨alarm,true,last,good,once,twice⟩,v⟩ ⟨p,q,true,x⟩)
  have eq : advance false 80 (middle ⟨aa,bb,other,u,⟨alarm,true,last,good,once,twice⟩,v⟩ ⟨p,q,true,x⟩) =
      advance false 58 (compared c (decide (last < x))) := by checkMachine
  rw [eq]
  simp only [afterB, Channel.transition, Monitor.right]
  by_cases h : last < x <;> simp [h]
  · cases good <;> checkMachine
  · cases twice <;> checkMachine

private theorem chain {x y z : Machine} (xy : Steps unit x y) (yz : Steps unit y z) :
    Steps unit x z := by
  induction xy with
  | refl => exact yz
  | step h _ ih => exact .step h (ih yz)

theorem agreement (a b : Monitor.Memory) (i : Inputs) (ha : Channel.Valid a.1)
    (hb : Channel.Valid b.1) (hi : Monitor.legal i) :
    ∃ result fuel,
      Generated.P_COMMUNICATIONMONITOR.step (Monitor.pair a b) i = .ok result ∧
      runFuel unit fuel (start (Monitor.pair a b) i) = .done (finish result i) := by
  let st := Monitor.pair a b
  refine ⟨afterB (afterA st i) i, ?_⟩
  have first := reaches true 80 (start st i)
  rw [channelA] at first
  have second := reaches false 80 (middle (afterA st i) i)
  rw [channelB] at second
  obtain ⟨fuel, done⟩ := interpreter_complete (chain first second) (by rfl)
  refine ⟨fuel, ?_, done⟩
  rw [Monitor.implements a b i ha hb hi]
  simp only [st, afterB, afterA, Monitor.pair, Channel.matches_model]
  rfl

-- Use the full resulting instance, including both channels' input slots,
-- as the source of persistent slots for the next invocation.
inductive Calls : Instance → List Inputs → Instance → Prop where
  | nil (st) : Calls st [] st
  | cons {st i next xs last} (fuel : Nat)
      (run : runFuel unit fuel (start st i) = .done (finish next i))
      (tail : Calls next xs last) : Calls st (i :: xs) last

theorem histories (xs : List Inputs) (ok : ∀ i ∈ xs, Monitor.legal i) :
    ∃ last, Stc.Application.trace Generated.P_COMMUNICATIONMONITOR.step init xs = .ok last ∧
      Calls init xs last := by
  suffices ∀ a b : Monitor.Memory, Channel.Valid a.1 → Channel.Valid b.1 →
      ∃ last, Stc.Application.trace Generated.P_COMMUNICATIONMONITOR.step (Monitor.pair a b) xs =
        .ok last ∧ Calls (Monitor.pair a b) xs last from this Monitor.empty Monitor.empty rfl rfl
  induction xs with
  | nil => intro a b _ _; exact ⟨_, rfl, .nil _⟩
  | cons i xs ih =>
    intro a b ha hb
    have hi := ok i (by simp)
    obtain ⟨result, fuel, direct, run⟩ := agreement a b i ha hb hi
    rw [Monitor.implements a b i ha hb hi] at direct
    cases direct
    obtain ⟨last, h, tail⟩ := ih (fun j hj => ok j (by simp [hj]))
      (Monitor.update a (Monitor.left i)) (Monitor.update b (Monitor.right i))
      (Channel.preserves _ _ ha hi.1) (Channel.preserves _ _ hb hi.2)
    refine ⟨last, ?_, .cons fuel run tail⟩
    rw [Stc.Application.trace, Monitor.implements a b i ha hb hi]
    exact h

end CheckMonitor
