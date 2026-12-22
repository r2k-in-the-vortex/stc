/- Default application proof. Agreement.lean is optional and uses --with-hir. -/
import Generated.P_WATCHDOG
import Generated.P_COMMUNICATIONMONITOR
import Stc.Trace

namespace Channel
open Generated.P_WATCHDOG Stc.Application

-- Independent specification: count unbounded streaks, not PLC flag combinations.
structure Model where
  last : Option Int := none
  good : Nat := 0
  missed : Nat := 0
  alarm : Bool := true

def fresh (m : Model) (i : Inputs) : Bool :=
  i.Received && m.last.all (· < i.Sequence)

def next (m : Model) (i : Inputs) : Model :=
  if fresh m i then
    ⟨some i.Sequence, m.good + 1, 0, if m.good + 1 ≥ 2 then false else m.alarm⟩
  else
    ⟨m.last, 0, m.missed + 1, if m.missed + 1 ≥ 3 then true else m.alarm⟩

def image (m : Model) : State :=
  ⟨m.alarm, m.last.isSome, m.last.getD 0, decide (m.good ≥ 1),
    decide (m.missed ≥ 1), decide (m.missed ≥ 2)⟩

def Valid (m : Model) := dint.fits (m.last.getD 0) = true
def Legal (i : Inputs) := dint.fits i.Sequence = true

theorem startup : init = image {} := by rfl

theorem preserves (m : Model) (i : Inputs) (h : Valid m) (hi : Legal i) :
    Valid (next m i) := by
  unfold next
  split
  · exact hi
  · exact h

-- Separate Boolean control flow from the DINT comparison for the optional proof.
def transition (s : State) (i : Inputs) : State :=
  if i.Received && (!s.Seen || decide (s.LastAccepted < i.Sequence)) then
    ⟨if s.Fresh then false else s.Alarm, true, i.Sequence, true, false, false⟩
  else
    ⟨if s.MissedTwice then true else s.Alarm, s.Seen, s.LastAccepted, false, true, s.MissedOnce⟩

theorem checked (s : State) (i : Inputs) (h : dint.fits s.LastAccepted = true) (hi : Legal i) :
    step s i = .ok (transition s i) := by
  have a : input s.LastAccepted = .ok s.LastAccepted := by simp [input, h]
  have b : input i.Sequence = .ok i.Sequence := by unfold Legal at hi; simp [input, hi]
  simp only [step, a, b, transition, gt_iff_lt, bind, Except.bind, pure, Except.pure]
  cases i.Received <;> cases s.Seen <;> cases s.Fresh <;> cases s.MissedTwice <;>
    cases decide (s.LastAccepted < i.Sequence) <;> rfl

theorem matches_model (m : Model) (i : Inputs) :
    transition (image m) i = image (next m i) := by
  have guard : (i.Received && (!(image m).Seen || decide ((image m).LastAccepted < i.Sequence))) =
      fresh m i := by
    unfold image fresh
    cases m.last <;> rfl
  unfold transition next
  rw [guard]
  split <;> simp [image, Nat.succ_le_succ_iff]

theorem implements (m : Model) (i : Inputs) (h : Valid m) (hi : Legal i) :
    step (image m) i = .ok (image (next m i)) := by
  rw [checked (image m) i h hi, matches_model]

theorem stale (m : Model) (i : Inputs) (h : fresh m i = false) :
    (next m i).last = m.last ∧ (next m i).good = 0 ∧
    (next m i).missed = m.missed + 1 := by simp [next, h]

theorem timeout (m : Model) (a b c : Inputs)
    (ha : fresh m a = false) (hb : fresh m b = false) (hc : fresh m c = false) :
    (next (next (next m a) b) c).alarm = true := by
  simp [next, fresh] at *
  grind

theorem before_deadline (m : Model) (i : Inputs) (healthy : m.alarm = false)
    (misses : m.missed < 2) : (next m i).alarm = false := by
  have early : ¬ m.missed + 1 ≥ 3 := by omega
  unfold next
  split <;> simp_all

theorem duplicates (m : Model) (i : Inputs) (last : m.last = some n)
    (old : i.Sequence ≤ n) : fresh m i = false := by
  simp [fresh, last, old]

theorem recovery (m : Model) (a b : Inputs) (alarm : m.alarm = true) (reset : m.good = 0)
    (ha : fresh m a = true) (hb : fresh (next m a) b = true) :
    (next m a).alarm = true ∧ (next (next m a) b).alarm = false := by
  conv => rhs; lhs; rw [next]; simp only [hb, ite_true]
  simp [next, ha, reset, alarm]

theorem deadline (m : Model) (i : Inputs) (healthy : m.alarm = false)
    (misses : m.missed = 2) :
    (next m i).alarm = !fresh m i := by
  unfold next
  cases fresh m i <;> simp [healthy, misses]

end Channel

namespace Monitor
open Generated.P_COMMUNICATIONMONITOR Stc.Application

abbrev Sample := Generated.P_WATCHDOG.Inputs
abbrev Memory := Channel.Model × Sample
def empty : Memory := ({}, ⟨false, 0⟩)
def update (m : Memory) (i : Sample) : Memory := (Channel.next m.1 i, i)
def left (i : Inputs) : Sample := ⟨i.ReceivedA, i.SequenceA⟩
def right (i : Inputs) : Sample := ⟨i.ReceivedB, i.SequenceB⟩
def legal (i : Inputs) := Channel.Legal (left i) ∧ Channel.Legal (right i)

def pair (a b : Memory) : State :=
  ⟨a.1.alarm, b.1.alarm, Channel.image a.1, a.2, Channel.image b.1, b.2⟩

theorem startup : init = pair empty empty := by rfl

theorem implements (a b : Memory) (i : Inputs) (ha : Channel.Valid a.1)
    (hb : Channel.Valid b.1) (hi : legal i) :
    step (pair a b) i = .ok (pair (update a (left i)) (update b (right i))) := by
  have x : input i.SequenceA = .ok i.SequenceA := by
    have h : dint.fits i.SequenceA = true := hi.1
    simp [input, h]
  have y : input i.SequenceB = .ok i.SequenceB := by
    have h : dint.fits i.SequenceB = true := hi.2
    simp [input, h]
  simp only [step, pair, x, y, bind, Except.bind, pure, Except.pure]
  have A := Channel.implements _ _ ha hi.1
  have B := Channel.implements _ _ hb hi.2
  unfold left at A
  unfold right at B
  rw [A]
  simp only
  rw [B]
  rfl

theorem history (xs : List Inputs) (ok : ∀ i ∈ xs, legal i) (a b : Memory)
    (ha : Channel.Valid a.1) (hb : Channel.Valid b.1) :
    trace step (pair a b) xs =
      .ok (pair ((xs.map left).foldl update a) ((xs.map right).foldl update b)) := by
  induction xs generalizing a b with
  | nil => rfl
  | cons i xs ih =>
    have hi := ok i (by simp)
    rw [trace, implements _ _ _ ha hb hi]
    exact ih (fun j hj => ok j (by simp [hj])) _ _
      (Channel.preserves _ _ ha hi.1) (Channel.preserves _ _ hb hi.2)

-- Each complete channel state, including the remembered input, depends
-- only on that channel's projection of the input history.
theorem isolation (xs : List Inputs) (ok : ∀ i ∈ xs, legal i) :
    trace step init xs =
      .ok (pair ((xs.map left).foldl update empty) ((xs.map right).foldl update empty)) :=
  history xs ok empty empty rfl rfl

end Monitor
