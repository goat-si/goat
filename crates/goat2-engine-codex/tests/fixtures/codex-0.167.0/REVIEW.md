# Recorded fixture review

Each recording was made with `examples/record_codex.rs` against codex-cli 0.167.0 (model gpt-6-luna, low effort),
driven through `CodexEngineFactory` (the driver itself, with a recording tap), redacted fail-closed,
schema-validated and privacy-scanned by the recorder, then read by a person: every string that survived
redaction was listed and checked (protocol values, ids, the original T3 Code client identity, the synthetic prompts and
commands, the scripted answers, the placeholder MCP URL and token). A fixture whose sha256 is not listed here
fails `tests/recording_privacy.rs`; re-review after any change.

The previously reviewed recordings below were updated on 2026-12-16 by the Codex lane agent: only the outbound initialize client name and title changed from T3 Code to GOAT. The changed strings and fixture diffs were reviewed.

| File | sha256 | Original reviewer | Original date | Note |
|---|---|---|---|---|
| approval.json | 819b3058d157ac3e95b522f10449743d31abff516edfc837c54d104238205c42 | JUN (lane B agent, claude-opus-5-5) | 2026-11-28 | read every kept string; synthetic prompt/answers only |
| basic.json | 16051d08ac93e27e2fca257dbef662aa06b52b29dc4a102cb56264851c9829bc | JUN (lane B agent, claude-opus-5-5) | 2026-11-28 | read every kept string; synthetic prompt/answers only |
| interrupt.json | 5bcae9c6c06fd276e6d34db6fba6e1368c41fc9974cd4041f422a3b12cb7c886 | JUN (lane B agent, claude-opus-5-5) | 2026-11-28 | read every kept string; synthetic prompt/answers only |
| resume.json | d8ee3496c1f1aa5cd2c48485e2c2f1d5c121543f73c11f79f5667ce70d773109 | JUN (lane B agent, claude-opus-5-5) | 2026-11-28 | read every kept string; synthetic prompt/answers only |
| steer.json | a1d87bca4e9539154a3b2de87725a85e969d895d95a0aba7745b15ff889bc563 | JUN (lane B agent, claude-opus-5-5) | 2026-11-28 | read every kept string; synthetic prompt/answers only |
