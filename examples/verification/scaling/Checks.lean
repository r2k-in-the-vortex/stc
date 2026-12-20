import Specification

-- Application checks need only Scale. Agreement and probe POUs are optional
-- compiler checks, supplied by tools/ci/check_lean_emission.py.
example : Scaling.specification 2147483647 = 10000 := by decide
example : Generated.P_SCALE.run 2147483648 = .error .range := by rfl

#print axioms Scaling.correct
#print axioms Scaling.monotone
#print axioms Scaling.bounds
#print axioms Scaling.error_bound
#print axioms Scaling.endpoints
