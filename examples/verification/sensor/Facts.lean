/- Scalar range facts used by the application proof and optional compiler proof.
These lemmas concern checked ST operations and do not assume either translation. -/
import Stc.Application

namespace Sensor

open Stc.Hir Stc.Sem Stc.Exact

abbrev d : Ty := .int 32 true
abbrev u : Ty := .int 16 false
abbrev w : Ty := .int 32 false

theorem clipped (x : Int) :
    0 ≤ limit 0 x 4095 ∧ limit 0 x 4095 ≤ 4095 := by
  unfold limit
  split <;> simp <;> omega

theorem clamp_ok (x : Int) :
    evalStd .limit [⟨d, 0⟩, ⟨d, x⟩, ⟨d, 4095⟩] =
      .ok ⟨d, limit 0 x 4095⟩ := by
  have h : d.layout.fits (limit 0 x 4095) = true := by
    rw [IntType.fits_iff]
    change -2147483648 ≤ _ ∧ _ ≤ 2147483647
    have := clipped x
    omega
  simp only [evalStd, IntType.checked, h, ite_true]
  rfl

theorem count_fits (n : Int) (h : 0 ≤ n ∧ n ≤ 4095) :
    u.layout.fits n = true := by
  rw [IntType.fits_iff]
  change 0 ≤ n ∧ n ≤ 65535
  omega

theorem narrow_ok (n : Int) (h : 0 ≤ n ∧ n ≤ 4095) :
    evalCast d u n = .ok ⟨u, n⟩ := by
  have hc : d.layout.convert u.layout n = .ok n := by
    change (if u.layout.fits n then Except.ok n else Except.error Trap.range) = _
    rw [count_fits n h]
    rfl
  simp only [evalCast, hc, count_fits n h, ite_true]
  rfl

theorem widen_ok (n : Int) (h : 0 ≤ n ∧ n ≤ 4095) :
    evalCast u w n = .ok ⟨w, n⟩ := by
  have hf : w.layout.fits n = true := by
    rw [IntType.fits_iff]
    change 0 ≤ n ∧ n ≤ 4294967295
    omega
  have hc : u.layout.convert w.layout n = .ok n := by rfl
  simp only [evalCast, hc, hf, ite_true]
  rfl

theorem product_ok (n : Int) (h : 0 ≤ n ∧ n ≤ 4095) :
    w.layout.mul n 10000 = .ok (n * 10000) := by
  rw [IntType.mul, IntType.checked_ok, IntType.fits_iff]
  change (0 ≤ _ ∧ _ ≤ 4294967295) ∧ _
  omega

theorem quotient_ok (n : Int) (h : 0 ≤ n ∧ n ≤ 4095) :
    w.layout.div (n * 10000) 4095 = .ok (n * 10000 / 4095) := by
  have hn : 0 ≤ n * 10000 := by omega
  rw [← Int.tdiv_eq_ediv_of_nonneg hn]
  rfl

theorem result_ok (q : Int) (h : 0 ≤ q ∧ q ≤ 10000) :
    evalCast w d q = .ok ⟨d, q⟩ := by
  have hc : w.layout.convert d.layout q = .ok q := by
    change Except.ok (if q ≥ (2147483648 : Int) then q - 4294967296 else q) = _
    rw [ite_eq_right (by omega)]
  have hf : d.layout.fits q = true := by
    rw [IntType.fits_iff]
    change -2147483648 ≤ q ∧ q ≤ 2147483647
    omega
  simp only [evalCast, hc, hf, ite_true]
  rfl

end Sensor
