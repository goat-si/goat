---- MODULE PenLivenessPreimage ----
\* When a Pen link counts as dead, and who may take over a bound uplink.
\* Rust: crates/goat2-state-kernels/src/pen_liveness_preimage.rs
EXTENDS Naturals
CONSTANTS MaxTime, Commitments
VARIABLES timeout, stall, anchored, unanswered, mono, wall, live, bound, out,
          probedAt \* the monotonic time of the probe that anchored the clock

settings == <<timeout, stall>>
clock == <<anchored, unanswered, mono, wall, probedAt>>
slot == <<live, bound>>
vars == <<settings, clock, slot, out>>

Since(now, last) == IF now > last THEN now - last ELSE 0
Paused(m, w) == Since(m, mono) >= stall \/ Since(w, wall) >= stall

InitWith(t, s) ==
  /\ timeout = t /\ stall = s
  /\ anchored = FALSE /\ unanswered = 0 /\ mono = 0 /\ wall = 0 /\ probedAt = 0
  /\ live = FALSE /\ bound = "" /\ out = "ok"

Probe(m, w) ==
  /\ out' = "ok"
  /\ IF anchored
       THEN UNCHANGED clock
       ELSE anchored' = TRUE /\ unanswered' = 0 /\ mono' = m /\ wall' = w /\ probedAt' = m
  /\ UNCHANGED <<settings, slot>>

Pong(m, w) ==
  /\ out' = "ok"
  /\ anchored' = FALSE /\ unanswered' = 0 /\ mono' = m /\ wall' = w
  /\ UNCHANGED <<settings, slot, probedAt>>

Tick(m, w) ==
  LET counted == unanswered + Since(m, mono) IN
  /\ mono' = m /\ wall' = w
  /\ IF ~anchored THEN out' = "alive" /\ UNCHANGED unanswered
     ELSE IF Paused(m, w) THEN out' = "stalled" /\ UNCHANGED unanswered
     ELSE /\ unanswered' = counted
          /\ out' = IF counted >= timeout THEN "dead" ELSE "alive"
  /\ UNCHANGED <<settings, slot, anchored, probedAt>>

\* p = "" is an uplink without a commitment.
Authenticate(p) ==
  /\ IF bound # "" /\ bound # p
       THEN out' = "refused" /\ UNCHANGED slot
       ELSE /\ out' = IF live THEN "replaced" ELSE "first"
            /\ live' = TRUE /\ bound' = p
  /\ UNCHANGED <<settings, clock>>

Release ==
  /\ out' = "ok" /\ live' = FALSE /\ bound' = ""
  /\ UNCHANGED <<settings, clock>>

Init == InitWith(3, 2)
Next ==
  \/ \E m \in mono..MaxTime, w \in 0..MaxTime : Probe(m, w) \/ Pong(m, w) \/ Tick(m, w)
  \/ \E p \in Commitments \cup {""} : Authenticate(p)
  \/ Release
Spec == Init /\ [][Next]_vars

\* The state a trace line records.
Post == [anchored |-> anchored, unanswered |-> unanswered, mono |-> mono, wall |-> wall, live |-> live, bound |-> bound]

DeadNeedsFullTimeout == out = "dead" => anchored /\ unanswered >= timeout
CountIsRealTime == anchored => unanswered <= mono - probedAt
StallIsNotDeath ==
  [][(anchored /\ anchored' /\ (Since(mono', mono) >= stall \/ Since(wall', wall) >= stall))
       => out' = "stalled" /\ unanswered' = unanswered]_vars
AnchorIsKept == [][(anchored /\ anchored') => unanswered' >= unanswered /\ probedAt' = probedAt]_vars
NoEvictionWithoutPreimage == [][(bound # "" /\ out' \in {"first", "replaced"}) => bound' = bound]_vars
====
