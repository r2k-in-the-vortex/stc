/- Value preservation for implicit integer transfers (D-306). -/
import Stc.Exact.Conv

namespace Stc.Exact.IntType

/-- The mathematical condition proved for the extracted classifier in
`Bridge.IntegerTransfer`. A signed source can only widen to a signed target. -/
def losslessLayout (src dst : IntType) : Prop :=
  src = dst ∨ (src.width < dst.width ∧ (src.signed = false ∨ dst.signed = true))

/-- The exact conversion succeeds with the same mathematical integer, and
that integer is representable in the destination base type. Excludes BOOL. -/
theorem transfer_preserves {src dst : IntType} {v : Int}
    (hsrc : 1 < src.width) (hdst : 1 < dst.width)
    (h : src.losslessLayout dst) (hv : src.fits v = true) :
    src.convert dst v = .ok v ∧ dst.fits v = true := by
  have hbool : dst.width ≠ 1 := by omega
  have same : src.convert dst v = .ok v := by
    rcases h with rfl | ⟨hw, hs⟩
    · exact convert_same_signedness hbool rfl rfl
    by_cases neg : v < 0
    · rcases hs with hu | hd
      · exact convert_widen_value hbool hw (.inl hu)
      cases hsigned : src.signed with
      | false => exact convert_widen_value hbool hw (.inl hsigned)
      | true => exact convert_widen_signed hbool hw hsigned hd neg
    · exact convert_widen_value hbool hw (.inr (by omega))
  exact ⟨same, convert_ok_fits (by omega) (by omega) hv same⟩

/-- Model the separate destination guard. An identity conversion does not
discharge a subrange constraint. -/
def checkSubrange (lo hi : Int) : Res → Res
  | .ok v => if lo ≤ v ∧ v ≤ hi then .ok v else .error .range
  | .error e => .error e

/-- The only new failure after a lossless transfer is the destination guard. -/
theorem transfer_subrange {src dst : IntType} {v : Int} (lo hi : Int)
    (hsrc : 1 < src.width) (hdst : 1 < dst.width)
    (h : src.losslessLayout dst) (hv : src.fits v = true) :
    checkSubrange lo hi (src.convert dst v) =
      if lo ≤ v ∧ v ≤ hi then .ok v else .error .range := by
  rw [(transfer_preserves hsrc hdst h hv).1]
  rfl

end Stc.Exact.IntType
