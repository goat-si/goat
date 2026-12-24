---- MODULE WorktreePathGuardTrace ----
\* Replays a recorded trace (module TraceData, written by scripts/check-formal-models.ts): every line must be a step the
\* model allows, with the same answer and state. TLC reports a deadlock at the last line that fits.
EXTENDS WorktreePathGuard, TraceData, Sequences
VARIABLE line

TraceInit ==
  /\ line = 1
  /\ Init
  /\ Trace[1].out = out
  /\ Post = Trace[1].post

Step(e) ==
  \/ e.action = "relative" /\ Relative(e.args.lead, e.args.backslash, e.args.kinds)
  \/ e.action = "managed" /\ Managed(e.args.absolute, e.args.rootNames, e.args.candidateNames)

TraceNext ==
  \/ /\ line < Len(Trace)
     /\ line' = line + 1
     /\ Step(Trace[line + 1])
     /\ out' = Trace[line + 1].out
     /\ Post' = Trace[line + 1].post
  \/ line = Len(Trace) /\ UNCHANGED <<line, vars>>

TraceSpec == TraceInit /\ [][TraceNext]_<<line, vars>>
====
