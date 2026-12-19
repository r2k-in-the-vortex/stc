import Agreement
import Specification
import Generated.P_FAULTY
import Generated.P_GUARDED
import Generated.P_ADJUST
import Generated.P_TOGGLE

open Generated

-- A concrete witness distinguishes the mutation from the required result.
example : P_FAULTY.run 2147483647 = .error .overflow := by rfl
example : P_FAULTY.core 2147483647 = some (.error .overflow) := by rfl
example : Scaling.specification 2147483647 = 10000 := by decide
example : P_SCALE.run 2147483648 = .error .range := by rfl
example : P_ADJUST.run (-2147483648) = .error .overflow := by rfl

-- The harness supplies the actual observations from an LLVM-compiled scan.
-- Each assertion is checked by the Lean kernel, including the fuelled run.
#print axioms Scaling.correct
#print axioms Scaling.agreement
#print axioms Scaling.monotone
#print axioms Scaling.bounds
#print axioms Scaling.error_bound
#print axioms Scaling.endpoints
