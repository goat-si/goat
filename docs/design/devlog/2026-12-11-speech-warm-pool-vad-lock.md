# 2026-12-11 — Speech Warm Worker Pool, Pure-Rust Energy/RMS VAD, and Cooperative Audio Lock

- **Base**: `origin/goat2` @ `97315b2ae3d`
- **Crate**: `crates/goat2-host-speech`
- **Class**: C3 (additive speech runtime foundation modules + internal relay/service wiring; zero `goat2-host-core` changes, zero new Cargo dependencies, zero breaking public struct/trait changes)

## Plan & 4-Layer Wiring

1. **Warm Worker Pool (`src/speech/warm_pool.rs`, `src/speech/warm_pool_worker.rs`)**:
   - Retains at most one healthy, model-loaded `goat2-host --speech-worker` child across consecutive streaming and one-shot dictation turns for a configurable idle TTL (default `10 minutes` / `600s`, env override `GOAT2_SPEECH_WARM_TTL_SECS`, `0` disables caching).
   - Eliminates cold process spawn and model reload on warm hits while validating model path and acceleration preference (`WorkerKey::matches`).
   - Enforces bounded exponential crash-respawn backoff (`RespawnBackoff`, resetting only after a completed healthy turn) and automatic single respawn on warm-worker transport failure.
   - Guarantees zero orphan child/descendant processes:
     - On Unix, `WarmWorker::is_alive` inspects exit status via `libc::waitid(P_PID, ..., WEXITED | WNOHANG | WNOWAIT)` (retrying `EINTR`) under the process registry lock so crashed/indeterminate leaders stay pinned while their Unix process group (`killpg`) is terminated before reaping.
     - On graceful shutdown (TTL expiry, model removal, or host shutdown), closes stdin, drains stdout EOF within a bounded timeout while the leader stays unreaped, terminates the process group / Windows job object, then reaps the leader.
     - Tracks in-flight retirements (`RetiringGuard`) and serializes model removal via `SpeechService::try_begin_model_removal` + `BackendOpGuard` so no session, download, or standalone backend operation can race model file deletion.
     - On synchronous `Drop`, aborts the reaper task and terminates any resident idle worker immediately.
2. **Pure-Rust Energy/RMS VAD (`src/speech/vad.rs`)**:
   - Zero native/C dependencies: `frame_rms_i16`, `frame_rms_pcm16_le`, `frame_rms_f32`, `rms_to_dbfs`, stateful `EnergyVad`, and zero-copy `trim_silence_pcm16` / `trim_silence_f32`.
   - Implements Schmitt-trigger onset/release hysteresis, onset debounce, bounded pre-roll ring buffer, exact hangover frame counting, ordered per-frame boundary events (`SpeechStart` / `EndOfSpeech`), and optional immediate EOS truncation (`push_pcm16_with_options`).
   - Wired into `/ws/speech/{session_id}` (`ClientControlFrame::Start { vad }`, `SpeechServerEvent::Vad`, silence gating, `autoFinishOnEndOfSpeech` + `PcmBackpressureQueue::request_finish_now`), `POST /api/speech/transcribe` (`trimSilence`), and `HelperSpeechBackend::with_vad_config`.
3. **Cooperative `flock` Audio Capture Lock (`src/speech/audio_lock.rs`)**:
   - Cross-platform file-backed exclusive non-blocking lock (`std::fs::File::try_lock()` -> `flock(2)` on Unix, `LockFileEx` on Windows) layered with an in-process canonical-path registry (`<data_dir>/speech/audio-capture.lock`).
   - Never unlinks the lock file (avoiding inode-swap races), rejects symlinks (`O_NOFOLLOW` on Unix + `symlink_metadata`), returns structured `AudioLockError::Busy` immediately on contention, and releases automatically on `Drop` or OS process crash (`SIGKILL`).
   - Wired by default onto local `/ws/speech/{session_id}` sessions (both `Start` and binary-first frames) with explicit remote-audio opt-out (`?remoteAudio=true` and paired-phone `run_session_with_cancel`).

## Review Rounds (C-Gate)

- **Round 1** (independent review): identified 4 P1s (reap-vs-`kill_all` PGID serialization, Unix descendant cleanup on clean EOF exit, reaper retirement tracking vs `evict_idle`, default local audio lock wiring) and 4 P2s (backoff reset timing, `hangover_frames == 1` off-by-one, Schmitt release in hangover, EOS cutoff + queued chunk discard). All resolved.
- **Round 2 + Verification** (independent review): identified Unix `waitid(WNOWAIT)` for crashed idle leader descendant cleanup, `EINTR` retry + fail-closed error handling without bare `try_wait` fallback, exclusive model removal gate across sessions/downloads/standalone backend ops (`BackendOpGuard`), and current-input `processed_bytes` calculation across unaligned remainders. All resolved and covered by regression tests.

## Verification Receipts

- `cargo fmt --check`: exit 0
- `cargo clippy -p goat2-host-speech --all-targets -- -D warnings`: exit 0 (0 warnings)
- `cargo test -p goat2-host-speech`: exit 0 (86 passed, 0 failed, 0 ignored)
- `pnpm check:ratchets`: exit 0 (all ratchets and seam audits green)
- `node scripts/check-discipline.ts origin/goat2 HEAD`: verified on committed head before push
- `NOT RUN:` Linux and Windows target builds/tests (ran locally on macOS; CI covers cross-platform targets)
