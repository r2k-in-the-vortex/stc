/- Default application proofs. Optional compiler agreement is in Agreement.lean. -/
import Contract
import Generated.P_DISPENSER

namespace Cylinder

open Generated.P_CYLINDER Stc.Application

theorem initial : Valid init := by unfold Valid; decide

set_option maxHeartbeats 2500000 in
theorem implements (s : State) (i : Inputs) (hv : Valid s) :
    step s i = .ok (next s i) := by
  have hf : input s.Elapsed = .ok s.Elapsed := by
    have hh : dint.fits s.Elapsed = true := by
      rw [Stc.Exact.IntType.fits_iff]
      change -2147483648 ≤ s.Elapsed ∧ s.Elapsed ≤ 2147483647
      have hlo := hv.1
      have hhi := hv.2.1
      omega
    simp [input, hh]
  have ha : add s.Elapsed 1 = .ok (s.Elapsed + 1) := by
    rw [Stc.Exact.IntType.add_ok, Stc.Exact.IntType.fits_iff]
    change (-2147483648 ≤ _ ∧ _ ≤ 2147483647) ∧ _
    have hlo := hv.1
    have hhi := hv.2.1
    omega
  obtain ⟨a,b,c,e,m,k,p,q⟩ := s
  obtain ⟨x,y,z,t,r,l⟩ := i
  change input k = _ at hf
  change add k 1 = _ at ha
  have equiv : k + 1 ≥ 100 ↔ k ≥ 99 := by omega
  simp only [step, next, travel, equiv, hf, ha]
  cases r
  · cases m
    · cases l
      · cases x <;> cases y <;> cases p <;> cases q <;> cases z <;> cases t <;> rfl
      · rfl
    · cases l <;> cases z <;> by_cases h : k ≥ 99 <;> simp [CylinderMode.tag, h, result, target, moving, fault, bind, Except.bind, pure, Except.pure] <;> rfl
    · cases l <;> cases t <;> by_cases h : k ≥ 99 <;> simp [CylinderMode.tag, h, result, target, moving, fault, bind, Except.bind, pure, Except.pure] <;> rfl
    · rfl
    · rfl
  · rfl

theorem all_histories (inputs : List Inputs) :
    ∃ last, trace step init inputs = .ok last ∧ Valid last := by
  exact trace_invariant (fun s i h => ⟨_, implements s i h, valid_next s i h⟩) initial inputs

theorem reachable_valid {s : State} (hr : Reachable step init s) : Valid s := by
  obtain ⟨xs, hs⟩ := hr
  obtain ⟨last, he, hv⟩ := all_histories xs
  rw [hs] at he
  cases he
  exact hv

theorem interlocked {s : State} (hr : Reachable step init s) :
    ¬ (s.ExtendCmd = true ∧ s.RetractCmd = true) := by
  obtain ⟨_, _, he, hr, _⟩ := reachable_valid hr
  rw [he, hr]
  cases s.Mode <;> decide

def firstCalls (inputs : Nat → Inputs) : Nat → List Inputs
  | 0 => []
  | n+1 => firstCalls inputs n ++ [inputs n]

theorem prefix_correct {s : State} (hv : Valid s) (inputs : Nat → Inputs) (n : Nat) :
    trace step s (firstCalls inputs n) = .ok (afterCalls s inputs n) ∧
      Valid (afterCalls s inputs n) := by
  induction n with
  | zero => exact ⟨rfl, hv⟩
  | succ n ih =>
    rw [firstCalls, trace_append, ih.1, afterCalls]
    exact ⟨by simp [trace, Except.bind, implements _ _ ih.2], valid_next _ _ ih.2⟩

theorem bounded_return {s : State} (hr : Reachable step init s)
    (dir : Stroke) (hm : s.Mode = moving dir) (inputs : Nat → Inputs) :
    ∃ (n : Nat) (last : State), 0 < n ∧ (n : Int) ≤ 100 - s.Elapsed ∧
      trace step s (firstCalls inputs n) = .ok last ∧
      (last.Mode = .Idle ∨ last.Mode = fault dir) := by
  have hv := reachable_valid hr
  obtain ⟨n, hn, bound, done⟩ := finite_return dir hm hv inputs
  exact ⟨n, _, hn, bound, (prefix_correct hv inputs n).1, done⟩

/-- The actual generated step stays in motion up to the deadline, then alarms. -/
theorem exact_deadline {s : State} (hr : Reachable step init s) (dir : Stroke)
    (hm : s.Mode = moving dir) (hz : s.Elapsed = 0) (inputs : Nat → Inputs)
    (missing : ∀ n, n < 100 → (inputs n).RESET = false ∧ (inputs n).Cancel = false ∧
      target (inputs n) dir = false) :
    (∀ n, n < 100 → ∃ last, trace step s (firstCalls inputs n) = .ok last ∧
      last.Mode = moving dir) ∧
    (∃ last, trace step s (firstCalls inputs 100) = .ok last ∧ last.Mode = fault dir) := by
  have hv := reachable_valid hr
  obtain ⟨before, atLimit⟩ := timeout dir hm hz inputs missing
  exact ⟨fun n hn => ⟨_, (prefix_correct hv inputs n).1, before n hn⟩,
    ⟨_, (prefix_correct hv inputs 100).1, atLimit⟩⟩

end Cylinder

namespace Drive
open Generated.P_REVERSINGDRIVE Stc.Application

def off : State := ⟨false, false⟩

def command (s : State) (i : Inputs) : State :=
  if i.Stop || (i.Forward && i.Reverse) then off
  else ⟨i.Forward && !s.ReverseCmd, i.Reverse && !s.ForwardCmd⟩

theorem implements (s : State) (i : Inputs) : step s i = .ok (command s i) := by
  obtain ⟨f,r⟩ := s
  obtain ⟨x,y,z⟩ := i
  cases f <;> cases r <;> cases x <;> cases y <;> cases z <;> rfl

def Safe (s : State) : Prop := ¬ (s.ForwardCmd = true ∧ s.ReverseCmd = true)

theorem interlocked (xs : List Inputs) :
    ∃ last, trace step init xs = .ok last ∧ Safe last := by
  apply trace_invariant _ (show Safe init from by unfold Safe; decide)
  intro s i _
  refine ⟨_, implements s i, ?_⟩
  unfold command
  split
  · unfold Safe; decide
  · simp [Safe] at *
    grind

theorem reversal (s : State) (i : Inputs) :
    (s.ForwardCmd = true → (command s i).ReverseCmd = false) ∧
    (s.ReverseCmd = true → (command s i).ForwardCmd = false) := by
  unfold command
  split <;> simp [off] <;> grind

theorem reversal_off (s : State) (i : Inputs)
    (reverse : (s.ForwardCmd = true ∧ i.Reverse = true) ∨
      (s.ReverseCmd = true ∧ i.Forward = true)) : step s i = .ok off := by
  rw [implements]
  unfold command
  split
  · rfl
  · simp [off]
    grind

end Drive

namespace Dispenser
open Generated.P_DISPENSER Stc.Application

-- Count whole doses mathematically. Natural subtraction saturates at zero.
def stock (n : Nat) : State := ⟨Int.ofNat (2 * n), 2⟩

theorem initial : init = stock 3 := by rfl

theorem implements (n : Nat) (h : n ≤ 3) (i : Inputs) :
    step (stock n) i = .ok (stock (n - i.Dispense.toNat)) := by
  obtain ⟨b⟩ := i
  have casesN : n = 0 ∨ n = 1 ∨ n = 2 ∨ n = 3 := by omega
  rcases casesN with rfl | rfl | rfl | rfl <;> cases b <;> rfl

theorem all_histories (xs : List Inputs) :
    trace step init xs = .ok (stock (3 - xs.countP Inputs.Dispense)) := by
  rw [initial]
  suffices ∀ n : Nat, n ≤ 3 →
      trace step (stock n) xs = .ok (stock (n - xs.countP Inputs.Dispense)) from this 3 (by decide)
  induction xs with
  | nil => intro n _; rfl
  | cons i xs ih =>
    intro n hn
    rw [trace, implements n hn i]
    change trace step (stock _) xs = _
    rw [ih _ (by omega), List.countP_cons]
    cases i.Dispense <;> simp [Nat.sub_sub, Nat.add_comm]

end Dispenser
