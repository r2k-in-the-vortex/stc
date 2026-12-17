/-
FUNCTION Disagree : BOOL
VAR_INPUT a, b : BOOL; END_VAR
Disagree := a XOR b;
END_FUNCTION
-/
import Verification.Semantics.Interpreter

namespace ProofSketch
open Stc.Hir Stc.Sem Verification.Semantics

-- Hand-written specification and Boolean wrapper.
def spec (a b : Bool) : Bool := decide (a ≠ b)

-- Direct emission.
def disagree (a b : Bool) : Bool := a ^^ b

theorem direct_correct (a b : Bool) : disagree a b = spec a b := by
  cases a <;> cases b <;> rfl

-- HIR emission with source locations elided.
def s : Stc.Syntax.Span := ⟨⟨0⟩, 0, 0⟩

def fn : Stc.Hir.Function :=
  ⟨"DISAGREE", some .bool, [⟨"A", .bool, s⟩, ⟨"B", .bool, s⟩], [],
    [.assign ⟨.result, s⟩
      (.binary .xor (.var (.param 0) s) (.var (.param 1) s) s) s], s⟩

-- Reusable one-cycle harness for binary Boolean functions.
def lit (b : Bool) : Expr := .literal ⟨.bool, if b then 1 else 0⟩ s

def run (f : Stc.Hir.Function) (a b : Bool) : Option Bool :=
  let call := Expr.call (.function 0 s) [lit a, lit b] s
  let p : Program := ⟨"TEST", [⟨"Y", .bool, none, s⟩],
    [.assign ⟨.local 0, s⟩ call s], s⟩
  match stcSem ⟨[], [f], p, s⟩ 64 1 with
  | .done c =>
    match c.focus, c.frames with
    | .halted, [frame] =>
      match frame.locals with
      | [⟨.bool, 0⟩] => some false
      | [⟨.bool, 1⟩] => some true
      | _ => none
    | _, _ => none
  | _ => none

theorem hir_correct (a b : Bool) : run fn a b = some (spec a b) := by
  cases a <;> cases b <;> rfl

theorem agree (a b : Bool) : run fn a b = some (disagree a b) := by
  rw [direct_correct, hir_correct]

end ProofSketch
