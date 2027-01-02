# Screen cell child protocol

One child serves one thread. It writes `{"t":"hello","version":1}` and expects
`{"t":"boot","version":1}` before processing cells. Every input and output is
one UTF-8 JSON object followed by a newline, at most 1 MiB before the newline.
Invalid or oversized input is refused. The host must read output while writing
input, enforce its own watchdog and terminate the child when the thread ends.
After runtime setup and successful isolation it writes `{"t":"ready","version":1}`;
the host must wait for that frame before starting a cell deadline. If isolation
fails it emits a `fatal` frame and exits.

A cell is `{"t":"cell","mode":"screen"|"code","runId":"...","turnId":"...",
"cellId":"...","code":"...","reset":false,"limits":{},"deadlineMs":123}` (`mode`
defaults to `"screen"`). The deadline is an absolute Unix epoch time in
milliseconds. The optional `reset` recreates the runtime before a non-expired
cell. Limits are optional positive lowering-only ceilings no higher than the
mode's defaults, except a Screen Mode `cellWallMs`, which may also rise to 120000
for slow physical phones:
- Screen Mode (`mode: "screen"`, default): `sourceBytes` 65536, `heapBytes`
  16777216, `stackBytes` 262144, `cellWallMs` 30000 (up to 120000), `callsPerCell` 64,
  `pendingCalls` 4, `argBytes` 65536, `returnBytes` 65536, and `consoleBytes`
  16384 (64 lines).
- Code Mode (`mode: "code"`): `sourceBytes` 65536, `heapBytes` 16777216,
  `stackBytes` 262144, `cellWallMs` 30000, `callsPerCell` 128, `pendingCalls`
  32 (with up to 32 concurrent calls per `goat.parallel` batch, atomically
  pre-admitted before any frame is sent), `argBytes` 65536, `returnBytes`
  524288 (512 KiB), and `consoleBytes` 65536 (64 KiB, 256 lines).
Host-owned `treeBytes`, `imageBytes`, `journalEntries` and `activeChildren`
limits are validated here and must be enforced by the host adapters. Each
synchronous JS
execution slice is additionally bounded to 60 ms of thread CPU time by the
QuickJS interrupt handler (while asynchronous host-call waits remain bounded by
the cell deadline), and `WebAssembly`, `Atomics`, and `SharedArrayBuffer` are
deleted from both the guest and trusted `globalThis` before any guest code runs.
Running `goat2-screen-cell --selftest` isolates the process like a real cell,
exercises those sandbox invariants inside and exits 0 with a JSON report on
stdout. On Windows only the host can build the sandbox, so "checks.isolation" is
"host_only" there.

Before `ready` every cell also proves its isolation: no descriptor beyond the
standard streams (numbers 3 to 1023), no socket or connection, and no shared
memory. Only the refusal the sandbox itself gives counts. On Windows the cell
reads back its token, job, mitigations, environment and inheritable handles.
A gap is a `fatal` frame that names the step "self-check".

While a cell runs, the child writes `{"t":"call","runId":"...","turnId":"...",
"cellId":"...","callId":1,"method":"...","args":[],"deadlineMs":123}`;
`targetRef` is also present for target calls. Call IDs increase for the life of
the child, including across resets. The host replies with `{"t":"reply",
"cellId":"...","callId":1,"result":...}` or an `error` in place of `result`.
Wrong-cell and unknown-call replies are ignored. Host result and error payloads
are bounded by the cell's `returnBytes` limit. A batch of actions admitted
atomically occupies one pending place until all of its replies arrive.

The prelude runs with frozen intrinsics in a private QuickJS realm. Binding
references come from host replies retained by the Rust child, rather than from
serialized guest arguments; at most 4096 bindings of 2048 bytes each are kept
per runtime. A reset clears them. The host must still validate target authority
when it implements the screen adapters.

Each cell ends with `{"t":"result","cellId":"...","status":"...",...}`.
Statuses are `completed`, `failed`, `deadline`, `resource_exhausted`, and
`output_limit`. `value` is absent for JavaScript `undefined` and is JSON null
for JavaScript null. `valueTruncated` and `consoleTruncated` mark the respective
limits; `console` is the per-cell captured output. Outstanding host calls are
reported in `unawaitedCallIds` and require reset. A suspended guest promise or
queued job also requires reset: no later cell may resume it. A stalled host
output pipe is bounded by the cell deadline; if a frame was only partly written,
the child exits and the host must discard that incomplete frame.

`hostErrors` contains bounded host-originated error receipts, even when guest
code catches one. `hostErrorsTruncated` says some receipts were omitted, and
`hostErrorsMayHaveLanded` conservatively reports a started or uncertain effect,
including omitted receipts. The cell's `error` describes the terminal failure;
an earlier caught refusal does not replace a later error or deadline.

`screen.values` accepts bounded JSON snapshots. Stored objects and arrays are
frozen; replace a value to change it. This prevents later nested writes from
bypassing the byte limit. `screen.state` remains mutable across cells.

See [the isolation gap](../../docs/gaps/screen-cell-isolation.md) for platform
controls and limitations. The host starts this executable through the supervisor in
`crates/goat2-host-screen/src/screen/supervisor/`.
