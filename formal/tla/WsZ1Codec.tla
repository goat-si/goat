---- MODULE WsZ1Codec ----
\* The Z1 frame header and the size limit on what a frame decodes to, against a decoder that produces any amount.
\* Rust: crates/goat2-state-kernels/src/ws_z1_codec.rs
EXTENDS Naturals
CONSTANTS ModelCap
VARIABLES cap, phase, declared, produced, out,
          leaked \* a frame that may not be compressed was compressed

frame == <<phase, declared, produced>>
vars == <<cap, frame, out, leaked>>
HeaderLen == 8
Min(a, b) == IF a < b THEN a ELSE b

InitWith(c) ==
  /\ cap = c /\ phase = "idle" /\ declared = 0 /\ produced = 0 /\ out = "ok" /\ leaked = FALSE

ParseVerdict(mode, max, size, magic, tag, flags, length) ==
  IF size < HeaderLen THEN (IF mode = "off" /\ magic THEN "not_negotiated" ELSE "truncated")
  ELSE IF ~magic THEN "invalid_header"
  ELSE IF mode = "off" THEN "not_negotiated"
  ELSE IF flags # 0 \/ tag > 2 THEN "invalid_header"
  ELSE IF tag = 2 /\ mode = "raw" THEN "not_negotiated"
  ELSE IF length > Min(max, cap) THEN "too_large"
  ELSE IF tag = 0 /\ size - HeaderLen # length THEN "invalid_header"
  ELSE "ok"

Parse(mode, max, size, magic, tag, flags, length) ==
  /\ out' = ParseVerdict(mode, max, size, magic, tag, flags, length)
  /\ phase' = IF out' = "ok" /\ tag # 0 THEN "decoding" ELSE "idle"
  /\ declared' = IF out' = "ok" THEN length ELSE 0
  /\ produced' = 0
  /\ UNCHANGED <<cap, leaked>>

Encode(length) ==
  /\ out' = IF length > cap THEN "too_large" ELSE "ok"
  /\ UNCHANGED <<cap, frame, leaked>>

Chunk(n) ==
  /\ phase # "idle"
  /\ IF phase = "failed" \/ produced + n > declared
       THEN out' = "bad_compression" /\ phase' = "failed" /\ UNCHANGED produced
       ELSE out' = "accepted" /\ produced' = produced + n /\ UNCHANGED phase
  /\ UNCHANGED <<cap, declared, leaked>>

Finish ==
  /\ phase # "idle"
  /\ IF phase = "failed" \/ produced # declared
       THEN out' = "bad_compression" /\ phase' = "failed"
       ELSE out' = "complete" /\ phase' = "idle"
  /\ UNCHANGED <<cap, declared, produced, leaked>>

Outbound(mode, compressible, raw, packed) ==
  /\ out' = IF mode # "off" /\ compressible /\ raw >= (IF mode = "raw" THEN 512 ELSE 64) /\ raw <= cap
                 /\ packed + HeaderLen < raw
              THEN (IF mode = "raw" THEN "zstd_raw" ELSE "zstd_dict") ELSE "plain"
  /\ leaked' = (leaked \/ (~compressible /\ out' # "plain"))
  /\ UNCHANGED <<cap, frame>>

Modes == {"off", "raw", "dict"}
Init == InitWith(ModelCap)
Next ==
  \/ \E mode \in Modes, max \in {2, ModelCap + 5}, size \in {2, 8, 10}, magic \in BOOLEAN, tag \in 0..3, flags \in 0..1,
        length \in {0, 1, 2, 3, ModelCap, ModelCap + 1} :
       Parse(mode, max, size, magic, tag, flags, length)
  \/ \E n \in {0, 1, 2, 3, ModelCap + 1} : Chunk(n)
  \/ Finish
  \/ \E length \in {ModelCap, ModelCap + 1} : Encode(length)
  \/ \E mode \in Modes, c \in BOOLEAN, raw \in {63, 64, 511, 512, ModelCap, ModelCap + 1}, packed \in {0, 55, 56, 503, 504} :
       Outbound(mode, c, raw, packed)
Spec == Init /\ [][Next]_vars

Post == [phase |-> phase, declared |-> declared, produced |-> produced]

OutputWithinDeclared == produced <= declared
DeclaredWithinCap == declared <= cap
CompleteIsExact == out = "complete" => produced = declared
NoForbiddenCompression == ~leaked
FailureIsFinal == [][(phase = "failed" /\ phase' # "failed") => out' # "complete" /\ produced' = 0]_vars
====
