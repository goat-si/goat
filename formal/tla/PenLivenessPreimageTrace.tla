---- MODULE PenLivenessPreimageTrace ----
\* Replays a recorded trace (module TraceData, written by scripts/check-formal-models.ts): every line must be a step the
\* model allows, with the same answer and state. TLC reports a deadlock at the last line that fits.
EXTENDS PenLivenessPreimage, TraceData, Sequences
VARIABLE line

TraceInit ==
  /\ line = 1
  /\ InitWith(Trace[1].args.timeout, Trace[1].args.stall)
  /\ out = Trace[1].out
  /\ Post = Trace[1].post

Step(e) ==
  \/ e.action = "probe" /\ Probe(e.args.mono, e.args.wall)
  \/ e.action = "pong" /\ Pong(e.args.mono, e.args.wall)
  \/ e.action = "tick" /\ Tick(e.args.mono, e.args.wall)
  \/ e.action = "authenticate" /\ Authenticate(e.args.presented)
  \/ e.action = "release" /\ Release

TraceNext ==
  \/ /\ line < Len(Trace)
     /\ line' = line + 1
     /\ Step(Trace[line + 1])
     /\ out' = Trace[line + 1].out
     /\ Post' = Trace[line + 1].post
  \/ line = Len(Trace) /\ UNCHANGED <<line, vars>>

TraceSpec == TraceInit /\ [][TraceNext]_<<line, vars>>
====
