# Live v2 on the phone: tunnel route, host parity and why it stays opt-in

## Scope

Base `c83838b348de97fa5347fa48980bcabb3d487162` (PR 1 to PR 5 of the Live overhaul: #6164, #6165, #6166, #6167, #6168).
#6168 left Live v2 on the phone behind `EXPO_PUBLIC_LIVE_V2=1` with four items open: the speech tunnel route, the
bot tab target form, the phase label after a snapshot, and a paired run against a v2 host. This slice closes them
and touches `apps/mobile` only. It set out to turn v2 on by default as well; that part is held (see Decisions). Class C2, with the paired-phone route check and wire parity treated as C4.

## What changed

- `apps/mobile/src/connection/penHttpTunnel.ts`: `isPenSpeechPath` accepts the three speech socket routes of the
  host, each ending in one session id of the host's own alphabet (`crates/goat2-host-speech/src/speech/relay/mod.rs`,
  `is_valid_session_id`): `/ws/speech/<id>`, `/ws/speech/live/<id>`, `/ws/speech/live/v2/<id>`. A query, an encoded
  byte, a further segment or a dot segment is refused before any dial. The v2 discovery and start requests need no
  change: they use the tunnel's ordinary HTTP path check, and a test now holds both paths.
- `apps/mobile/src/features/voice-input/liveV2.ts`:
  - The target is `thread:<thread>`, or `bot:<bot>:thread:<thread>` for a bot call, so the host binds the tab on
    screen (`crates/goat2-host-mcp-dispatch/src/live_actions/scope.rs`). `bot:<bot>` is produced only without a
    thread id. A component that cannot be named yields no reference; it is never widened.
  - The label comes from reducer state (`liveV2StatePhase`): the last accepted phase frame, or after a snapshot
    what the snapshot restored. A frame the reducer did not take changes nothing. Nothing is published before the
    media document reports `connected`, because the host sends a snapshot as soon as the socket attaches. The
    person's words win over an older idle or cut phase (the Codex transport sends them as captions only), and
    "stopped" is shown for 1.2 s, as on the v1 route. A reducer tick re-reads the label through `LiveV2Host.watch`.
  - What the host says on purpose (`closed`, a non-recoverable `error`) is final, whatever its code. Only a silent
    drop of a connected session (socket or media) may be retried by the caller. `scope_changed` ends the session
    with the drop message; the person's "Reconnect" starts a fresh session. The phone never sends `select_scope`:
    a target switch stops the conversation and the next one is a new session.
  - A phone without WebRTC says so before any offer; only then does the caller continue to composable speech.
  - A snapshot restores the playing generation as the host's socket does. The generation the person stopped stays
    silent even when it is named again.
  - Decoder bounds follow `crates/goat2-contracts/src/live_voice_v2.rs`: opaque ids of 1 to 256 characters, text
    and titles up to 8192, 64 links and actions, u32 counters, a 256 KiB encoded frame, the caption rules of
    `validate_payload`. The session id alone keeps the tunnel alphabet, because it becomes a socket path.
- `apps/mobile/src/features/voice-input/liveConversation.ts`: only a 200 that reads as a usable v2 descriptor
  selects v2. Any other discovery answer keeps the v1 routes after the call is checked again.

## Host facts checked at the base

| Fact | Source |
|---|---|
| Discovery is its own route with flattened features | `crates/goat2-host-speech/src/speech/realtime/http.rs` (`capabilities`), `crates/goat2-contracts/src/live_voice_v2.rs` (`LiveV2Capabilities`) |
| The phone route needs `orchestration:operate` and `orchestration:read` | `crates/goat2-host-ws/src/ws/phone_live_voice.rs` (`live_allowed`) |
| A refused start answers `LiveV2Status`; success is 201 | `http.rs` (`error_response`, `start_http`) |
| There is no v2 HTTP stop; the `stop` control ends the session | `crates/goat2-host-speech/src/speech/realtime/v2.rs` (three paths, `control`) |
| `select_scope` on Gemini, or a subscription gap on any transport, ends with `scope_changed` | `v2.rs` (`select_scope`, `drive`) |
| A snapshot is sent on attach and for every notice | `realtime/ws.rs` (`write_socket`), `realtime/events.rs` (`publish`) |

## Decisions and limits

- Discovery fallback: a phone that the host does not offer v2 to (a host before #6165 answers 404; a pairing
  without `orchestration:read` gets a bare 403) uses the v1 routes exactly as before this slice. Nothing was offered
  or started at that point, and the host checks every v1 request itself. A request that cannot be sent is not a
  fallback: the call ends as unreachable.
- After a snapshot the reducer holds no phase, so "thinking" cannot be told from "listening" until the next
  phase frame.
- The default stays off (owner decision, 2026-12-17, on this lane's decision request). The landed v2 Codex path
  starts with no thread context (`v2.rs`, `initial_items: vec![]`, a fresh ephemeral Codex thread in
  `crates/goat2-engine-codex/src/realtime.rs`), while the v1 route sends the title and the last eight messages
  (`apps/mobile/src/features/voice-input/liveRtc.ts`). `LiveV2Start` has no context field, so the phone cannot
  supply it, and the exact-head review rated a default-on phone P1 for that loss. `liveV2Enabled()` is therefore
  still `EXPO_PUBLIC_LIVE_V2 === "1"`: unset, no v2 request is made. Follow-up: once the host builds the context
  of a v2 start from the resolved target, the flip is that one line and its two tests.

## Evidence

Red on the base: the new tunnel test fails at `penHttpTunnel.ts:677` with "Invalid speech path" for
`/ws/speech/live/v2/<id>`; green after.

Final code (the commit that adds this line):

- `pnpm --filter @goat/mobile test penHttpTunnel liveV2 liveConversation liveSpeech liveRtc LiveOrb liveMediaBridge startupModuleGraph`: 8 files, 276 tests, 0 failed.
- `pnpm --filter @goat/mobile typecheck`, `pnpm lint:oxlint`: exit 0.
- Nineteen source mutations (one per rule above) each fail at least one test.

Paired run at `2fa21a3f254387f0a85060b9b98c285c7bb391a8`, where the code still had v2 on without the switch (the
path a build with `EXPO_PUBLIC_LIVE_V2=1` takes now). The run of the final head, with and without the switch, is
recorded on the pull request. Release Hermes build of the Dev variant on the shared `GOAT Dev iPhone` simulator (erased
first), paired by `scripts/mobile-paired-e2e.ts` to a scratch `goat2-host` built from this checkout
(`cargo build -p goat2-host -p goat2-acp-mcp-bridge`). The host has no request log, so the route is shown by what
only the v2 host does:

- The scratch host answers `GET /api/speech/live/v2/capabilities` with `transports: ["codex_webrtc"]` (read on its
  loopback port; the harness leaves a system PATH and the host restores the login shell's, which finds `codex`).
- From the seeded thread "Fix flaky pairing retry", the Live button and the disclosure lead to "Connecting…" and
  then "Listening". Mute shows "Muted" and "Turn the mic on to talk.", Unmute returns to "Listening" with no
  "Connecting…" between, End shows "Call ended" with "Call again".
- With that thread archived on the host (an owner command over the host socket), "Call again" ends in "This phone
  isn't allowed to use voice on that computer.". Only the v2 start resolves the target and refuses an archived
  thread (`scope.rs`, `archived_at`) with a coded `not_allowed`; the v1 start takes any non-empty thread id
  (`crates/goat2-host-speech/src/speech/realtime/mod.rs`). Had the phone fallen back to v1 it would have connected.
  So discovery and the start travelled the v2 routes over the paired tunnel, and "Listening" on the unarchived
  thread means the start was accepted, the socket `/ws/speech/live/v2/<id>` opened and media connected: the phone
  shows "Listening" in a v2 session only after all three. With the thread restored the call reaches "Listening" again.
- JS_ERROR_EVENTS=0: no line matching an unhandled JS exception, RCTFatal, invariant violation, TypeError or
  ReferenceError in the 70,380 app log lines of the run, and the app stayed up.
- One start in the run ended as "Couldn't start the call." about twenty seconds after the app was relaunched;
  "Try again" connected at once. The start request has a 15 s limit on the phone, on both routes.
- Phone Use drove every tap and read every state. PNG files were written with `xcrun simctl io <udid> screenshot`
  and Dark was set with `xcrun simctl ui <udid> appearance`, because Phone Use returns no file and has no appearance
  control. One ref tap on the system "Open in app?" sheet was refused `target_covered`; a coordinate tap inside
  Phone Use took its place.

- NOT RUN: a spoken exchange. Nothing was said into the simulator, so no caption, work card or reply was seen
  in the paired run; those paths are covered by `liveV2.test.ts` only.
- NOT RUN: an older host without the v2 route, a real network drop and reconnect, Android.

## Host edge cases raised by the web lane, checked for the phone (2026-12-17)

Reported by the coordinator from the web and desktop lane's reading of `v2.rs`; checked here by reading the phone
code against the base host, with one new test.

- Playback controls: the phone sends none. Its controls are `decide`, `cancel_job`, `interrupt`, `typed_input`
  (only when the session accepted `canType`), `resync` and `stop`. A control the host refuses comes back as a
  recoverable `error` frame (`v2.rs`, `drive`: only `UserEnd`, `Revoked`, `Disconnected`, `HostOffline`,
  `ProviderError` and `Limit` end the call) and the phone ends a session only on `closed` or a non-recoverable
  error. Test: three refused controls in a row leave the session and its socket open.
- Start and stop order: a paired phone is a remote owner, and `v2.rs` `start` takes the host's audio capture lock
  only for a local one, so a superseded phone start cannot contend for the host microphone. The host allows four
  sessions at once. A switch ends the old session with its own `stop` and close before the next conversation
  posts. Inferred limit: a start that is abandoned after its POST was answered and before its socket opens leaves
  a host session until the 15 s attach window ends (`realtime/mod.rs`, `LIVE_VOICE_ATTACH_TIMEOUT`); v2 has no
  HTTP stop to end it earlier.
- Generation and scope revision: a snapshot restores the playing generation (test above). Every control carries
  the highest scope revision the reducer accepted, and a late frame of an older revision does not lower it
  (test). The phone does not follow a target inside a session, so no control is sent across a switch.
- OpenAI BYOK: not used by the phone, which starts `codex_webrtc` only. Stop speaking cuts the sound locally and
  sends `interrupt` with the playing generation.
