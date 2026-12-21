/- Repeated invocations with explicit inputs. A trap ends the trace. -/
import Stc.Application

namespace Stc.Application

variable {S I : Type}

/-- Run exactly the supplied calls in order. There is no implicit scan or clock. -/
def trace (step : S → I → Except Trap S) (s : S) : List I → Except Trap S
  | [] => .ok s
  | i :: rest => (step s i).bind fun next => trace step next rest

theorem trace_append (step : S → I → Except Trap S) (s : S) (xs ys : List I) :
    trace step s (xs ++ ys) = (trace step s xs).bind (fun mid => trace step mid ys) := by
  induction xs generalizing s with
  | nil => rfl
  | cons i rest ih =>
    rw [List.cons_append, trace, trace]
    cases step s i with
    | error t => rfl
    | ok next => exact ih next

/-- A state is reachable only at the end of a successful prefix. -/
def Reachable (step : S → I → Except Trap S) (start s : S) : Prop :=
  ∃ inputs, trace step start inputs = .ok s

theorem trace_invariant {step : S → I → Except Trap S} {P : S → Prop}
    (preserve : ∀ s i, P s → ∃ next, step s i = .ok next ∧ P next)
    {s : S} (h : P s) (inputs : List I) :
    ∃ last, trace step s inputs = .ok last ∧ P last := by
  induction inputs generalizing s with
  | nil => exact ⟨s, rfl, h⟩
  | cons i rest ih =>
    obtain ⟨next, ok, hp⟩ := preserve s i h
    rw [trace, ok]
    exact ih hp

/-- Lift per-call interpreter agreement to all finite histories, including
the first trap. None represents a stuck or exhausted reference machine. -/
def referenceTrace (step : S → I → Option (Except Trap S)) (s : S) :
    List I → Option (Except Trap S)
  | [] => some (.ok s)
  | i :: rest => match step s i with
    | none => none
    | some (.error t) => some (.error t)
    | some (.ok next) => referenceTrace step next rest

theorem trace_agreement {R : Type} (encode : S → R) {step : S → I → Except Trap S}
    {refStep : R → I → Option (Except Trap R)} {P : S → Prop}
    (agree : ∀ s i, P s → refStep (encode s) i = some ((step s i).map encode))
    (preserve : ∀ s i next, P s → step s i = .ok next → P next)
    {s : S} (h : P s) (inputs : List I) :
    referenceTrace refStep (encode s) inputs = some ((trace step s inputs).map encode) := by
  induction inputs generalizing s with
  | nil => rfl
  | cons i rest ih =>
    rw [referenceTrace, trace, agree s i h]
    cases he : step s i with
    | error t => rfl
    | ok next => exact ih (preserve s i next h he)

end Stc.Application
