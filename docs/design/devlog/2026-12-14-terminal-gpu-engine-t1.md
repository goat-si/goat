# Terminal GPU presentation and input (T1)

## Goal and plan

On `feat/terminal-gpu-engine-t1`, keep the existing React/Electron and libghostty-vt boundary. Work only under
`apps/web/src/terminal/ghostty/` and in this log. No transport, host, mobile, mux, dependency or protocol changes.
The plan is one C3 delivery. Establish a production bundle baseline and red surface tests, separate input and
pointer handling, add a bounded output queue and visibility gates, then introduce the compositor cursor,
resize veil and retained WebGL2 presentation. Verify both backends, browser return, sizing, shortcuts and IME,
then typecheck, run ratchets, compare production bundles and request a local independent review. Publish a
draft with only `ci:web`. The coordinator owns merge.

## Baseline and audit

Observed on `deb3338fc8a7ea8a227ad40689290041c0c198ba` on 2026-12-14. Paths below are relative to
`apps/web/src/terminal/ghostty/`. The 2,434-line `surface.ts:612` writes synchronously. At
`surface.ts:747` it defers backing store resize during synchronized output, but CSS still stretches the previous
frame. The PTY notification already debounces 150 ms and flushes on release (`surface.ts:807`). Measure
network lag from dispatch. The blink loop at `surface.ts:2224` schedules a recursive 500 ms timeout.
GOAT 1 at `916b5ccc1b2` uses the same Canvas presentation and JS blink at
`apps/web/src/terminal/ghostty/surface.ts:1854-1885`. No external terminal implementation is used.

Keep the Canvas input target stable through context changes. Repaint the last complete snapshot on loss, and
refresh the GPU resources on restoration. Ghostty owns synchronized mode and the deadline for an incomplete
group must not expire just because bytes are queued locally. Preserve immediate small writes for replies and
predictive echo. Reset and dispose must discard queued work. Apply physical Hangul controls only after
interception, composition, AltGr and clipboard shortcuts. The initial bundle check measured 4,822,878 raw
and 1,420,802 gzip bytes of entry JS.
