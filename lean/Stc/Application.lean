/-
Scalar support for ST application proofs. The public carrier is mathematical
Int. Inputs are range checked, and arithmetic uses the reference semantics.
-/
import Verification.Semantics.Interpreter

namespace Stc.Application

abbrev Trap := Stc.Exact.Trap
def dint : Stc.Exact.IntType := ⟨32, true⟩

def input (x : Int) : Except Trap Int :=
  if dint.fits x then .ok x else .error .range

abbrev add := dint.add
abbrev sub := dint.sub
abbrev mul := dint.mul
abbrev div := dint.div
abbrev neg := dint.neg

open Stc.Hir Stc.Sem Verification.Semantics

/-- Invoke the actual function as a call expression in a one-cycle program.
The result cell is the sole program local. -/
def harness (fn : Stc.Hir.Function) (x : Int) : HirUnit :=
  let s := fn.span
  let ty := Ty.int 32 true
  let call := Expr.call (.function 0 s) [.literal ⟨ty, x⟩ s] s
  let program : Program := ⟨"HARNESS", [⟨"Y", ty, none, s⟩],
    [.assign ⟨.local 0, s⟩ call s], s⟩
  ⟨[], [fn], program, s⟩

/-- Fuel exhaustion, a stuck machine or an unexpected final state yields
`none`. An ST trap is a distinct, observable result. -/
def observe : RunResult → Option (Except Trap Int)
  | .done c =>
    match c.focus, c.frames with
    | .trapped t _, _ => some (.error t)
    | .halted, [frame] =>
      match frame.locals with
      | [⟨.int 32 true, y⟩] => some (.ok y)
      | _ => none
    | _, _ => none
  | _ => none

def runDInt (fn : Stc.Hir.Function) (x : Int) (fuel : Nat := 256) :
    Option (Except Trap Int) :=
  if dint.fits x then observe (stcSem (harness fn x) fuel 1)
  else some (.error .range)

end Stc.Application
