---- MODULE WsZ1CodecTrace ----
\* Replays a recorded trace (module TraceData, written by scripts/check-formal-models.ts): every line must be a step the
\* model allows, with the same answer and state. TLC reports a deadlock at the last line that fits.
EXTENDS WsZ1Codec, TraceData, Sequences
VARIABLE line

TraceInit ==
  /\ line = 1
  /\ InitWith(Trace[1].args.cap)
  /\ out = Trace[1].out
  /\ Post = Trace[1].post

Step(e) ==
  \/ /\ e.action = "parse"
     /\ Parse(e.args.mode, e.args.max, e.args.size, e.args.magic, e.args.tag, e.args.flags, e.args.declared)
  \/ e.action = "encode" /\ Encode(e.args.len)
  \/ e.action = "chunk" /\ Chunk(e.args.n)
  \/ e.action = "finish" /\ Finish
  \/ e.action = "outbound" /\ Outbound(e.args.mode, e.args.compressible, e.args.raw, e.args.packed)

TraceNext ==
  \/ /\ line < Len(Trace)
     /\ line' = line + 1
     /\ Step(Trace[line + 1])
     /\ out' = Trace[line + 1].out
     /\ Post' = Trace[line + 1].post
  \/ line = Len(Trace) /\ UNCHANGED <<line, vars>>

TraceSpec == TraceInit /\ [][TraceNext]_<<line, vars>>
====
