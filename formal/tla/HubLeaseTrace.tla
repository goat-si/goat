---- MODULE HubLeaseTrace ----
\* Replays a recorded trace (module TraceData, written by scripts/check-formal-models.ts): every line must be a step the
\* model allows, with the same answer and state. TLC reports a deadlock at the last line that fits.
EXTENDS HubLease, TraceData, Sequences
VARIABLE line

TraceInit ==
  /\ line = 1
  /\ Init
  /\ out = Trace[1].out
  /\ Post = Trace[1].post

Step(e) ==
  /\ UNCHANGED <<primary, acts, timer>>
  /\ \/ /\ e.action = "acquire"
        /\ Acquire(e.args.now, e.args.fence, e.args.machine, e.args.ttl, e.args.wall, e.args.waitedFence, e.args.waited,
                   e.args.primary, e.args.eligible)
     \/ /\ e.action = "check"
        /\ clock' = Max(clock, e.args.now) /\ UNCHANGED lease
        /\ e.args.left = TimeLeft(lease, clock', e.args.machine, e.args.fence, e.args.margin, e.args.wall)
        /\ out' = IF e.args.left > 0 THEN "live" ELSE "not_live"
     \/ e.action = "term_grace" /\ TermGrace(e.args.now)
     \/ e.action = "set_primary" /\ SetPrimary(e.args.machine)

TraceNext ==
  \/ /\ line < Len(Trace)
     /\ line' = line + 1
     /\ Step(Trace[line + 1])
     /\ out' = Trace[line + 1].out
     /\ Post' = Trace[line + 1].post
  \/ line = Len(Trace) /\ UNCHANGED <<line, vars>>

TraceSpec == TraceInit /\ [][TraceNext]_<<line, vars>>
====
