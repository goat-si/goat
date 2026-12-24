---- MODULE ReplayRing ----
\* The latest events of a log, bounded by count and bytes. The ring keeps the events themselves, and a resume sends what it
\* kept, so the model can show whether a client ever gets a list with a hole.
\* Rust: crates/goat2-state-kernels/src/replay_ring.rs
EXTENDS Naturals, Sequences
CONSTANTS MaxSeq, MaxEpoch, Costs
VARIABLES frames, maxBytes, epoch, last, kept, sent, out,
          after \* the cursor of the last resume

bounds == <<frames, maxBytes>>
vars == <<bounds, epoch, last, kept, sent, out, after>>

RECURSIVE Bytes(_)
Bytes(events) == IF events = <<>> THEN 0 ELSE Head(events).cost + Bytes(Tail(events))
RECURSIVE Fit(_)
Fit(events) == IF Len(events) > frames \/ Bytes(events) > maxBytes THEN Fit(Tail(events)) ELSE events

InitWith(f, b, e, l) ==
  /\ frames = f /\ maxBytes = b /\ epoch = e /\ last = l
  /\ kept = <<>> /\ sent = <<>> /\ out = "ok" /\ after = 0

Push(seq, cost) ==
  /\ IF seq # last + 1 THEN out' = "not_consecutive" /\ UNCHANGED <<last, kept>>
     ELSE /\ last' = seq
          /\ out' = IF cost > maxBytes THEN "dropped" ELSE "kept"
          /\ kept' = Fit(Append(kept, [seq |-> seq, cost |-> cost]))
  /\ sent' = <<>> /\ UNCHANGED <<bounds, epoch, after>>

Resume(e, a) ==
  /\ out' = IF e # epoch THEN "epoch_changed"
             ELSE IF a > last THEN "invalid_cursor"
             ELSE IF last - a > Len(kept) THEN "too_far_behind"
             ELSE "resumed"
  /\ sent' = IF out' # "resumed" THEN <<>>
              ELSE LET tail == SubSeq(kept, Len(kept) - (last - a) + 1, Len(kept)) IN [i \in DOMAIN tail |-> tail[i].seq]
  /\ after' = a
  /\ UNCHANGED <<bounds, epoch, last, kept>>

BeginEpoch(e, l) ==
  /\ IF e <= epoch THEN out' = "epoch_reused" /\ UNCHANGED <<epoch, last, kept>>
     ELSE out' = "ok" /\ epoch' = e /\ last' = l /\ kept' = <<>>
  /\ sent' = <<>> /\ UNCHANGED <<bounds, after>>

Init == InitWith(3, 5, 1, 0)
Next ==
  \/ \E seq \in 1..MaxSeq, cost \in Costs : Push(seq, cost)
  \/ \E e \in 1..MaxEpoch, a \in 0..MaxSeq : Resume(e, a) \/ BeginEpoch(e, a)
Spec == Init /\ [][Next]_vars

Post == [epoch |-> epoch, last |-> last, bytes |-> Bytes(kept), costs |-> [i \in DOMAIN kept |-> kept[i].cost], sent |-> sent]

WithinBounds == Len(kept) <= frames /\ Bytes(kept) <= maxBytes
RunEndsAtLast == \A i \in DOMAIN kept : kept[i].seq = last - Len(kept) + i
NoSilentGap == out = "resumed" => Len(sent) = last - after /\ \A i \in DOMAIN sent : sent[i] = after + i
SequenceIsConsecutive == [][epoch' = epoch => last' \in {last, last + 1}]_vars
====
