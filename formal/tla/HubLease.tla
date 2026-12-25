---- MODULE HubLease ----
\* One Hub at a time. The lease runs on the record clock, which may jump ahead or lag. A holder acts on a confirmation for
\* that long in real time. The model keeps both and checks that two machines never act at once, with answers lost on the way
\* and wait timers left over from older leases.
\* Rust: crates/goat2-state-kernels/src/hub_lease.rs
EXTENDS Integers, TLC
CONSTANTS Machines, Primaries, Ttls, MaxClock, MaxFence
VARIABLES clock, lease, out,
          primary, \* the primary machine, "" for none
          acts,    \* real time each machine may still act on its last confirmations
          timer    \* the wait each machine timed, and the fence it timed it against

kernel == <<clock, lease>>
vars == <<kernel, out, primary, acts, timer>>

MaxTtl == 600000
MaxSkew == 2000
Max(a, b) == IF a > b THEN a ELSE b
Min(a, b) == IF a < b THEN a ELSE b
Abs(n) == IF n < 0 THEN -n ELSE n

None == [held |-> FALSE, holder |-> "", seq |-> 0, fence |-> 0, ttl |-> 0, wait |-> 0, expires |-> 0,
         handBack |-> "", pending |-> "", pendingSince |-> 0]
Live(l, now) == l.held /\ now < l.expires

\* The answer to machine m and the lease after it, at record time now. wf and w: the fence and length of its wait.
AcquireResult(l, now, f, m, ttl, wall, wf, w, isPrimary, eligible) ==
  LET own == l.holder = m
      Answer(next, o) == [lease |-> next, out |-> o]
      Grant(wait) ==
        IF l.held /\ f <= l.fence THEN Answer(l, "stale_fence")
        ELSE Answer([held |-> TRUE, holder |-> m, seq |-> l.seq + 1, fence |-> f, ttl |-> ttl, wait |-> wait,
                     expires |-> now + ttl, handBack |-> "", pending |-> "", pendingSince |-> 0], "granted")
  IN IF ~eligible THEN Answer(l, "ineligible")
     ELSE IF ttl < 1 \/ ttl > MaxTtl THEN Answer(l, "bad_ttl")
     ELSE IF Abs(wall - now) > MaxSkew THEN Answer(l, "clock_skew")
     ELSE IF ~l.held THEN Grant(ttl)
     ELSE IF Live(l, now) /\ ~own
       THEN Answer(IF isPrimary /\ l.handBack = "" THEN [l EXCEPT !.handBack = m] ELSE l, "held")
     ELSE IF Live(l, now)
       THEN Answer(IF l.handBack # "" THEN l
                   ELSE [l EXCEPT !.ttl = ttl, !.wait = Max(@, ttl), !.expires = Max(@, now + ttl)], "renewed")
     ELSE IF l.handBack \notin {"", m} /\ now < l.expires + 2 * l.wait THEN Answer(l, "held")
     ELSE IF own THEN Grant(Max(l.wait, ttl))
     ELSE IF l.pending = m
       THEN IF wf = l.fence /\ w >= l.wait THEN Grant(ttl) ELSE Answer(l, "held")
     ELSE IF l.pending # "" /\ wall < l.pendingSince + 2 * l.wait THEN Answer(l, "held")
     ELSE Answer([l EXCEPT !.pending = m, !.pendingSince = wall], "held")

\* How long m may act on fence f, 0 for not at all.
TimeLeft(l, now, m, f, margin, wall) ==
  IF l.held /\ l.holder = m /\ l.fence = f /\ Abs(wall - now) <= MaxSkew
    THEN Max(0, l.expires - now - margin) ELSE 0

Acquire(now, f, m, ttl, wall, wf, w, isPrimary, eligible) ==
  LET t == Max(clock, now)
      r == AcquireResult(lease, t, f, m, ttl, wall, wf, w, isPrimary, eligible)
  IN clock' = t /\ lease' = r.lease /\ out' = r.out

TermGrace(now) ==
  LET t == Max(clock, now) IN
  /\ clock' = t
  /\ lease' = IF Live(lease, clock) THEN [lease EXCEPT !.expires = Max(@, t + lease.ttl)] ELSE lease
  /\ out' = "ok"

SetPrimary(m) ==
  /\ lease' = IF lease.handBack = m THEN lease ELSE [lease EXCEPT !.handBack = ""]
  /\ out' = "ok" /\ UNCHANGED clock

\* The model around the kernel.
LongestTtl == CHOOSE t \in Ttls : \A u \in Ttls : u <= t

\* m asks with whatever it has timed. A lost answer leaves its old timer running.
Ask(m, ttl, lost) ==
  /\ Acquire(clock, lease.fence + 1, m, ttl, clock, timer[m].fence, timer[m].ms, m = primary, TRUE)
  /\ timer' = IF ~lost /\ out' = "held" /\ lease'.pending = m /\ timer[m].fence # lease.fence
                THEN [timer EXCEPT ![m] = [fence |-> lease.fence, ms |-> 0]] ELSE timer
  /\ UNCHANGED <<primary, acts>>

Confirm(m) ==
  /\ acts' = [acts EXCEPT ![m] = Max(@, TimeLeft(lease, clock, m, lease.fence, 0, clock))]
  /\ out' = "ok" /\ UNCHANGED <<kernel, primary, timer>>

\* One unit of real time. The record clock may stand still or run ahead.
Time ==
  /\ clock' \in clock..MaxClock
  /\ acts' = [m \in Machines |-> Max(0, acts[m] - 1)]
  /\ timer' = [m \in Machines |-> [timer[m] EXCEPT !.ms = Min(LongestTtl, @ + 1)]]
  /\ out' = "ok" /\ UNCHANGED <<lease, primary>>

\* The record clock jumps while no real time passes.
Jump ==
  /\ clock' \in (clock + 1)..MaxClock
  /\ out' = "ok" /\ UNCHANGED <<lease, primary, acts, timer>>

Init ==
  /\ clock = 0 /\ lease = None /\ out = "ok" /\ primary = ""
  /\ acts = [m \in Machines |-> 0]
  /\ timer = [m \in Machines |-> [fence |-> 0, ms |-> 0]]

Next ==
  \/ \E m \in Machines, ttl \in Ttls, lost \in BOOLEAN : Ask(m, ttl, lost)
  \/ \E m \in Machines : Confirm(m)
  \/ Time \/ Jump
  \/ \E now \in clock..MaxClock : TermGrace(now) /\ UNCHANGED <<primary, acts, timer>>
  \/ \E m \in Primaries : SetPrimary(m) /\ primary' = m /\ UNCHANGED <<acts, timer>>
Spec == Init /\ [][Next]_vars
Bounded == lease.fence <= MaxFence

Post == [clock |-> clock] @@ lease

OneActsAtATime == \A m, n \in Machines : m # n => acts[m] = 0 \/ acts[n] = 0
TimeLeftWithinWait == lease.expires - clock <= lease.wait
NoGrantWhileLive == [][out' = "granted" => ~Live(lease, clock')]_vars
TakeoverWaits ==
  [][(out' = "granted" /\ lease.held /\ lease'.holder # lease.holder) =>
       /\ lease.pending = lease'.holder
       /\ timer[lease'.holder].fence = lease.fence /\ timer[lease'.holder].ms >= lease.wait]_vars
FenceGrows ==
  [][lease'.fence >= lease.fence /\ (out' = "granted" => lease'.fence > lease.fence /\ lease'.seq = lease.seq + 1)]_vars
RenewalKeepsLease ==
  [][out' = "renewed" => lease'.fence = lease.fence /\ lease'.holder = lease.holder /\ lease'.expires >= lease.expires]_vars
CheckNeedsLiveLease == [][\A m \in Machines : acts'[m] > acts[m] => lease.holder = m /\ Live(lease, clock)]_vars
====
