/-
FUNCTION_BLOCK RisingEdge
VAR_INPUT signal : BOOL; END_VAR
VAR_OUTPUT pulse : BOOL; END_VAR
VAR previous : BOOL := FALSE; END_VAR
pulse := signal AND NOT previous;
previous := signal;
END_FUNCTION_BLOCK
-/
namespace EdgeSketch

-- Hand model of one instance. Every call supplies signal and overwrites pulse.
structure State where
  previous : Bool := false
  pulse : Bool := false

def step (s : State) (signal : Bool) : State :=
  let pulse := signal && !s.previous
  { previous := signal, pulse := pulse }

def afterCalls (history : List Bool) : State :=
  history.foldl step {}

-- The specification only sees the input history.
theorem remembers_last (history : List Bool) :
    (afterCalls history).previous = history.getLast?.getD false := by
  suffices h : ∀ s : State, (history.foldl step s).previous =
      history.getLast?.getD s.previous from h {}
  induction history with
  | nil => intro s; rfl
  | cons x xs ih =>
    intro s
    rw [List.foldl_cons, ih]
    cases xs <;> rfl

theorem pulse_iff (history : List Bool) (x : Bool) :
    (step (afterCalls history) x).pulse = true ↔
      x = true ∧ history.getLast?.getD false = false := by
  simp [step, remembers_last]

end EdgeSketch
