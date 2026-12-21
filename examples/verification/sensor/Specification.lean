/- Default application proof. Compiler agreement is optional and built separately. -/
import Generated.P_SCALESENSOR
import Facts

namespace Sensor

open Generated Stc.Application

/-- Saturate the 12-bit reading and truncate to hundredths of a percent. -/
def specification (raw : Int) : Int :=
  min 4095 (max 0 raw) * 10000 / 4095

theorem convert_correct (n : Int) (h : 0 ≤ n ∧ n ≤ 4095) :
    P_CONVERTCOUNTS.run n = .ok (n * 10000 / 4095) := by
  have hr := result_ok (n * 10000 / 4095) (by omega)
  simp only [P_CONVERTCOUNTS.run, checkInput, count_fits n h, ite_true,
    Stc.Application.cast, widen_ok n h, product_ok n h, quotient_ok n h, hr,
    Except.map, bind, Except.bind, pure, Except.pure]

theorem correct (raw : Int) (hx : dint.fits raw = true) :
    P_SCALESENSOR.run raw = .ok (specification raw) := by
  have h := clipped raw
  have he : Stc.Exact.limit 0 raw 4095 = min 4095 (max 0 raw) := by
    simp only [Stc.Exact.limit]
    split
    · omega
    split <;> omega
  simp only [P_SCALESENSOR.run, P_CLAMPRAW.run, input, hx, ite_true, standard,
    clamp_ok, Stc.Application.cast, narrow_ok _ h, Except.map, bind, Except.bind,
    pure, Except.pure, convert_correct _ h]
  rw [he]
  rfl

end Sensor
