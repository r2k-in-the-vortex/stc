/- Requirements for sampled commands, independent of the interpreter.
The generated modules supply only the interface types used below. -/
import Generated.P_CYLINDER
import Generated.P_REVERSINGDRIVE
import Stc.Trace

namespace Cylinder

open Generated.P_CYLINDER

inductive Stroke where
  | extend | retract
deriving DecidableEq

def moving : Stroke → CylinderMode
  | .extend => .Extending
  | .retract => .Retracting

def fault : Stroke → CylinderMode
  | .extend => .ExtendAlarm
  | .retract => .RetractAlarm

def target (i : Inputs) : Stroke → Bool
  | .extend => i.AtExtended
  | .retract => i.AtRetracted

/-- Write the commands from the new mode and sample both request levels,
including on ignored, cancelled and reset calls. -/
def result (i : Inputs) (m : CylinderMode) (k : Int) : State :=
  { Mode := m, Elapsed := k, PrevExtend := i.StartExtend, PrevRetract := i.StartRetract
    ExtendCmd := decide (m = .Extending), RetractCmd := decide (m = .Retracting)
    ExtensionFault := decide (m = .ExtendAlarm), RetractionFault := decide (m = .RetractAlarm) }

/-- A stroke has a budget of 100 further invocations. -/
def travel (dir : Stroke) (k : Int) (i : Inputs) : State :=
  if i.Cancel || target i dir then result i .Idle k
  else if k + 1 ≥ 100 then result i (fault dir) k
  else result i (moving dir) (k + 1)

def next (s : State) (i : Inputs) : State :=
  if i.RESET then result i .Idle 0
  else match s.Mode with
  | .Idle =>
    if i.Cancel then result i .Idle s.Elapsed
    else if i.StartExtend && !i.StartRetract && !s.PrevExtend && !i.AtExtended then
      result i .Extending 0
    else if i.StartRetract && !i.StartExtend && !s.PrevRetract && !i.AtRetracted then
      result i .Retracting 0
    else result i .Idle s.Elapsed
  | .Extending => travel .extend s.Elapsed i
  | .Retracting => travel .retract s.Elapsed i
  | .ExtendAlarm => result i .ExtendAlarm s.Elapsed
  | .RetractAlarm => result i .RetractAlarm s.Elapsed

def Valid (s : State) : Prop :=
  0 ≤ s.Elapsed ∧ s.Elapsed < 100 ∧
  s.ExtendCmd = decide (s.Mode = .Extending) ∧
  s.RetractCmd = decide (s.Mode = .Retracting) ∧
  s.ExtensionFault = decide (s.Mode = .ExtendAlarm) ∧
  s.RetractionFault = decide (s.Mode = .RetractAlarm)

theorem valid_next (s : State) (i : Inputs) (h : Valid s) : Valid (next s i) := by
  obtain ⟨hl, hh, _⟩ := h
  unfold next
  split
  · simp [Valid, result]
  cases s.Mode <;> simp only [travel] <;> (repeat' split) <;>
    simp [Valid, result, moving, fault] <;> omega

theorem travel_rule {s : State} (dir : Stroke) (hm : s.Mode = moving dir) (i : Inputs) :
    next s i = if i.RESET then result i .Idle 0 else travel dir s.Elapsed i := by
  unfold next
  rw [hm]
  cases dir <;> rfl

/-- The target switch wins even on call 100. Neither command stays on. -/
theorem completion {s : State} (dir : Stroke) (hm : s.Mode = moving dir) (i : Inputs)
    (hit : target i dir = true) :
    (next s i).Mode = .Idle ∧ (next s i).ExtendCmd = false ∧
      (next s i).RetractCmd = false := by
  rw [travel_rule dir hm]
  split <;> simp [result, travel, hit]

theorem latched {s : State} (dir : Stroke) (hm : s.Mode = fault dir) (i : Inputs)
    (hr : i.RESET = false) :
    (next s i).Mode = fault dir ∧ (next s i).ExtendCmd = false ∧
      (next s i).RetractCmd = false := by
  cases dir <;> simp [next, hr, hm, fault, result]

/-- Every uninterrupted call still in motion consumes exactly one unit. -/
theorem progress {s : State} (dir : Stroke) (hm : s.Mode = moving dir) (i : Inputs) :
    (next s i).Mode = .Idle ∨ (next s i).Mode = fault dir ∨
      ((next s i).Mode = moving dir ∧ (next s i).Elapsed = s.Elapsed + 1 ∧
       (next s i).Elapsed < 100) := by
  rw [travel_rule dir hm]
  unfold travel
  repeat' split
  all_goals simp [result] <;> omega

/-- A history supplies a fresh sample at each invocation. -/
def afterCalls (s : State) (inputs : Nat → Inputs) : Nat → State
  | 0 => s
  | n+1 => next (afterCalls s inputs n) (inputs n)

theorem finite_return {s : State} (dir : Stroke) (hm : s.Mode = moving dir)
    (hv : Valid s) (inputs : Nat → Inputs) :
    ∃ n : Nat, 0 < n ∧ (n : Int) ≤ 100 - s.Elapsed ∧
      ((afterCalls s inputs n).Mode = .Idle ∨ (afterCalls s inputs n).Mode = fault dir) := by
  have aux (n : Nat) :
      (∃ j, 0 < j ∧ j ≤ n ∧ ((afterCalls s inputs j).Mode = .Idle ∨
        (afterCalls s inputs j).Mode = fault dir)) ∨
      ((afterCalls s inputs n).Mode = moving dir ∧
       (afterCalls s inputs n).Elapsed = s.Elapsed + n ∧ (afterCalls s inputs n).Elapsed < 100) := by
    induction n with
    | zero => exact .inr ⟨hm, by simp [afterCalls], hv.2.1⟩
    | succ n ih =>
      rcases ih with ⟨j, hj, hle, done⟩ | ⟨m, k, _⟩
      · exact .inl ⟨j, hj, by omega, done⟩
      rcases progress dir m (inputs n) with endIdle | alarm | ⟨hmove, hcount, hlt⟩
      · exact .inl ⟨n+1, by omega, Nat.le_refl _, .inl endIdle⟩
      · exact .inl ⟨n+1, by omega, Nat.le_refl _, .inr alarm⟩
      · exact .inr ⟨hmove, by rw [afterCalls, hcount, k]; omega, hlt⟩
  rcases aux (100 - s.Elapsed).toNat with ⟨n, hn, hle, done⟩ | ⟨_, heq, hlt⟩
  · exact ⟨n, hn, by have := hv.2.1; omega, done⟩
  · omega

/-- Only the target switch matters. In particular the opposite switch and
repeated start requests are unrestricted. -/
theorem timeout {s : State} (dir : Stroke) (hm : s.Mode = moving dir)
    (hz : s.Elapsed = 0) (inputs : Nat → Inputs)
    (missing : ∀ n, n < 100 → (inputs n).RESET = false ∧ (inputs n).Cancel = false ∧
      target (inputs n) dir = false) :
    (∀ n, n < 100 → (afterCalls s inputs n).Mode = moving dir) ∧
      (afterCalls s inputs 100).Mode = fault dir := by
  have aux (n : Nat) (hn : n < 100) :
      (afterCalls s inputs n).Mode = moving dir ∧ (afterCalls s inputs n).Elapsed = n := by
    induction n with
    | zero => exact ⟨hm, hz⟩
    | succ n ih =>
      obtain ⟨m, k⟩ := ih (by omega)
      obtain ⟨hr, hc, ht⟩ := missing n (by omega)
      rw [afterCalls, travel_rule dir m]
      simp [hr, travel, hc, ht, k, show ¬ ((n : Int) + 1 ≥ 100) by omega, result]
  refine ⟨fun n hn => (aux n hn).1, ?_⟩
  obtain ⟨m, k⟩ := aux 99 (by decide)
  obtain ⟨hr, hc, ht⟩ := missing 99 (by decide)
  rw [afterCalls, travel_rule dir m]
  simp [hr, travel, hc, ht, k, result]

end Cylinder
