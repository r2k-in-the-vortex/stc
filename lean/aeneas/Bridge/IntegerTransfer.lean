/- D-306. Compose the extracted elementary integer classifier with the checked
exact conversion model. No claim about HIR traversal, aliasing or LLVM. -/
import StcGenerated.IntegerTransfer.Model
import Stc.Exact.Transfer
import Bridge.Exact.WideSoundness

namespace Stc.Bridge.IntegerTransfer

open Aeneas Aeneas.Std Stc.Bridge.Exact

/-- Use the generated classifier in the same source/destination order as HIR. -/
def classify (src dst : exact.IntType) : Result integer_transfer.Conversion :=
  integer_transfer.classify src.width src.signed dst.width dst.signed

/-- A cast-free store or an admitted implicit conversion. -/
def admitted (src dst : exact.IntType) : Prop :=
  match (classify src dst).match with
  | .ok .Exact | .ok .Implicit => True
  | _ => False

/-- This includes the entire 8-by-8 ST matrix. The proof works for every
integer width above one, with no enumeration of source values. -/
theorem classifier_iff (src dst : exact.IntType)
    (hs : 1 < src.width.val) (hd : 1 < dst.width.val) :
    admitted src dst ↔ (decodeIntType src).losslessLayout (decodeIntType dst) := by
  have srcNZ : src.width ≠ 0#u8 := by intro h; simp [h] at hs
  have dstNZ : dst.width ≠ 0#u8 := by intro h; simp [h] at hd
  have widthEq : dst.width = src.width ↔ src.width.val = dst.width.val :=
    ⟨fun h => by rw [h], fun h => UScalar.eq_of_val_eq h.symm⟩
  have wider : dst.width > src.width ↔ src.width.val < dst.width.val :=
    UScalar.lt_equiv src.width dst.width
  cases ss : src.signed <;> cases ds : dst.signed <;>
    simp [admitted, classify, integer_transfer.classify, srcNZ, dstNZ, ss, ds,
      widthEq, wider, Stc.Exact.IntType.losslessLayout, decodeIntType, IntTypeEncoding.toExact] <;>
    split_ifs <;> simp_all

/-- Every admitted source integer is representable with the same mathematical
value after conversion. -/
theorem implicit_preserves (src dst : exact.IntType) (v : Int)
    (hs : 1 < src.width.val) (hd : 1 < dst.width.val)
    (ha : admitted src dst) (hv : (decodeIntType src).fits v = true) :
    (decodeIntType src).convert (decodeIntType dst) v = .ok v ∧
      (decodeIntType dst).fits v = true :=
  Stc.Exact.IntType.transfer_preserves hs hd ((classifier_iff src dst hs hd).mp ha) hv

/-- The extracted Exact case permits a bit-preserving copy. A destination
subrange is still a separate guard, even when the layouts are identical. -/
theorem direct_store (src dst : exact.IntType) (v lo hi : Int)
    (hs : 1 < src.width.val) (hd : 1 < dst.width.val)
    (he : (classify src dst).match = .ok .Exact) (hv : (decodeIntType src).fits v = true) :
    (decodeIntType src).toBits v = (decodeIntType dst).toBits v ∧
    Stc.Exact.IntType.checkSubrange lo hi ((decodeIntType src).convert (decodeIntType dst) v) =
      if lo ≤ v ∧ v ≤ hi then .ok v else .error .range := by
  have eq : decodeIntType src = decodeIntType dst := by
    unfold classify integer_transfer.classify at he
    split_ifs at he <;> simp_all [decodeIntType, IntTypeEncoding.toExact]
  exact ⟨by rw [eq], Stc.Exact.IntType.transfer_subrange lo hi hs hd (.inl eq) hv⟩

/-- Composition with the existing Aeneas refinement of exact.rs, under its
original trust assumptions. -/
theorem generated_preserves (src dst : exact.IntType) (v : Std.I128)
    (hs : 1 < src.width.val) (hd : 1 < dst.width.val)
    (ws : WellFormed src) (wd : WellFormed dst)
    (ha : admitted src dst) (hv : (decodeIntType src).fits v.val = true) :
    ResultRefinesExact (exact.convert src dst v) (.ok v.val) ∧
      (decodeIntType dst).fits v.val = true := by
  obtain ⟨same, fits⟩ := implicit_preserves src dst v.val hs hd ha hv
  exact ⟨same ▸ convert_refines src dst v ws wd, fits⟩

end Stc.Bridge.IntegerTransfer
