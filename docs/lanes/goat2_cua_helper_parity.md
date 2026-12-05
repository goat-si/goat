# goat2_cua_helper_parity

Lane for three computer-use findings from the owner-requested Antigravity run on Nightly 3e6d0dcfa68e
(thread thr_4a6fa92e5d604494bc25d9ae8dd521a0), plus the native half of goat2_ts_p3_cursor_parity.

## Outcomes

| Finding | Result | Where |
|---|---|---|
| GOAT 1's shared helper adopted before GOAT 2's own: every `app`.screenshot() failed `cursor_hide_unconfirmed` (bare fd-3 ack without `ok`), live preview frames always unsupported (no `framesPrivacy`) | Fixed. Owner rule 2026-12-05: GOAT 2's own helper first, older generations refused, no fallback. Hello features `sessions` + `overlayAck` (and `framesPrivacy` with `frames`) required at driver start, live frames, grant probes, installer kept/rollback paths and shared adoption | landed 9b1a5293c9 |
| Desktop log `cua-safety: events stream dropped: TypeError: terminated` every 5 min (undici 300 s bodyTimeout on an idle stream; each drop cleared the Esc stop and power hold) | Fixed: empty heartbeat line every 30 s on `/lifecycle/cua/events` | landed 9b1a5293c9 |
| `app.waitFor` built but unwired | Fixed: `AppMethod::WaitFor` -> `CuaAppEngine::wait_for` -> `desktop/wait.rs` (v1 `DesktopTargetHost.ts:766-771`), screen-cell regression test | landed 9b1a5293c9 |
| `app.observe({depth})` refuses text that spans lines | Kept: GOAT 1 refuses the same way (`DesktopTreeText.ts:175-186`); recorded in docs/backlog/P2.md | landed 9b1a5293c9 |
| Helper cursor: resting dim 0.35 and click ring (goat2_ts_p3_cursor_parity spec) | Slice 3, review APPROVE @ e368a543b3f, P2s fixed in c9c8b400cf5 | landed 13c14fe21a0 (Desk B train 34) |

Permissions: a person who relied on GOAT 1's helper grants Screen Recording and Accessibility once to GOAT 2's own
helper; Settings already shows the permission-missing state with that helper's name and path, and GOAT 1's tip that
each copy has its own row (no UI change).

## Verification

- Red first for every new regression test (macbookpro2, simulated old behaviour, all failed), then green on
  451656cadc4: fmt, clippy, goat2-host-cua 450/0 (7 ignored), goat2-host-screen 194/0, goat2-host-core lifecycle
  7/0, `cargo check --workspace --all-targets`.
- Reviews (gpt-6.1-terra xhigh): slice 1 r1 CHANGES (2 P1 + 1 P2 fixed) -> r2 APPROVE @ 8250a3ea800; slice 2
  APPROVE @ 01b058ee619; slice 3 APPROVE @ e368a543b3f.
- Post-merge Linux (lidge, goat2 077cfc8b499 = train 31a with 9b1a5293c9): `cargo build -p goat2-screen-cell` +
  `cargo test -p 'goat2-host*'` 5,215 passed, 0 failed, 21 ignored; goat2-host-cua 437/0/7. Train 32 (c07516a3396)
  also green there (5,237/0). Run by the coordinator.
- Still open: real-Mac check of `screenshot`, live frames and the cursor on the next Nightly.

## Fix-forward (P2)

docs/backlog/P2.md: app.waitFor follow-ups (landed-marking of reads, journal metadata, engine lock held during a
wait, no driver-generation rebind). Click ring: only the last owner is tracked, so A -> B -> A restored with the same
sequence rings again; the ring appears at the click point while the arrow is still gliding there (as in GOAT 1).
