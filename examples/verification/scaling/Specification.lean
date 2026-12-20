/- Default application proof against the generated run definition.
Agreement is optional and belongs to compiler verification. -/
import Generated.P_SCALE

open Generated.P_SCALE Stc.Application

namespace Scaling

def specification (x : Int) : Int :=
  min 4095 (max 0 x) * 10000 / 4095

theorem bounds (x : Int) :
    0 ≤ specification x ∧ specification x ≤ 10000 := by
  unfold specification
  omega

theorem endpoints : specification 0 = 0 ∧ specification 4095 = 10000 := by
  decide

theorem monotone (x y : Int) (h : x ≤ y) : specification x ≤ specification y := by
  unfold specification
  omega

/-- The residual is measured in units of 1/4095 of one output count.
Multiplying through by the positive denominator avoids rounding the spec. -/
theorem error_bound (x : Int) :
    let n := min 4095 (max 0 x) * 10000
    0 ≤ n - 4095 * specification x ∧ n - 4095 * specification x < 4095 := by
  unfold specification
  omega

private theorem calculation (x : Int) (hl : 0 ≤ x) (hh : x ≤ 4095) :
    Stc.Application.mul x 10000 = .ok (x * 10000) := by
  have hf : dint.fits (x * 10000) = true := by
    simp only [Stc.Exact.IntType.fits, decide_eq_true_eq]
    change -2147483648 ≤ x * 10000 ∧ x * 10000 ≤ 2147483647
    omega
  simp [mul, Stc.Exact.IntType.mul, Stc.Exact.IntType.checked, hf]

theorem correct (x : Int) (hx : dint.fits x = true) :
    run x = .ok (specification x) := by
  simp only [run, input, hx, ite_true, bind, Except.bind, pure, Except.pure,
    decide_eq_true_eq, gt_iff_lt]
  split
  · have h : specification x = 0 := by unfold specification; omega
    rw [h]
    rfl
  split
  · have h : specification x = 10000 := by unfold specification; omega
    rw [h]
    rfl
  rw [calculation x (by omega) (by omega)]
  have h : (x * 10000).tdiv 4095 = specification x := by
    rw [Int.tdiv_eq_ediv_of_nonneg (by omega)]
    unfold specification
    omega
  simp [Stc.Application.div, Stc.Exact.IntType.div, h]

end Scaling
