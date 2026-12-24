---- MODULE ReplayRingTrace ----
\* Replays a recorded trace (module TraceData, written by scripts/check-formal-models.ts): every line must be a step the
\* model allows, with the same answer and state. TLC reports a deadlock at the last line that fits.
EXTENDS ReplayRing, TraceData, Sequences
VARIABLE line

TraceInit ==
  /\ line = 1
  /\ InitWith(Trace[1].args.frames, Trace[1].args.maxBytes, Trace[1].args.epoch, Trace[1].args.last)
  /\ out = Trace[1].out
  /\ Post = Trace[1].post

Step(e) ==
  \/ e.action = "push" /\ Push(e.args.seq, e.args.cost)
  \/ e.action = "resume" /\ Resume(e.args.epoch, e.args.after)
  \/ e.action = "begin_epoch" /\ BeginEpoch(e.args.epoch, e.args.last)

TraceNext ==
  \/ /\ line < Len(Trace)
     /\ line' = line + 1
     /\ Step(Trace[line + 1])
     /\ out' = Trace[line + 1].out
     /\ Post' = Trace[line + 1].post
  \/ line = Len(Trace) /\ UNCHANGED <<line, vars>>

TraceSpec == TraceInit /\ [][TraceNext]_<<line, vars>>
====
