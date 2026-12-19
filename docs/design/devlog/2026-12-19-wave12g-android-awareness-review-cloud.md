# 2026-12-19 — Wave 12G: native Android agent awareness, PR inline review and decisions, cloud, projects, QR and incoming share

## Goal

Port to `apps/mobile-android` only what the React Native app ships and shows today for five areas: the floating
subagent capsule and composer triggers, PR inline hunk review with decision history and prompt links, and the GOAT
Account card, cloud run card, project removal, QR approval and incoming share inbox. RN under `apps/mobile/src` and
`packages/*` is the specification (Native Port Charter, coordinator ruling 2026-12-19).

## Baseline

- Base: `origin/goat2_wave7b_android_design_sync` `5333d2862b4` (PR #6474). Branch
  `goat2_wave12g_android_awareness_review_cloud`, stacked PR #6537.
- File ownership: new folders `features/agentawareness`, `features/reviewdecisions`, `features/cloudprojects`, one JVM
  test file and this entry. No existing file is edited.
- The iOS Wave 12B/12C/12E code is not on this base, so RN is the only reference.

## Scope decisions (accepted by the coordinator)

- Owner scope lock: cloud is the GOAT Account card plus the cloud run status card (no launch, stop or archive);
  sharing is the incoming share inbox only (no outgoing share or redacted export).
- RN over brief wording: the capsule counter is live agents over roster size (`threadSubagents.ts`, "1 of 1 agent
  working"), Stop shows only for background work or as Force stop after an unresponsive Stop
  (`floating-working-status.ts`, `ThreadDetailScreen.tsx`), and decision history has no day groups
  (`SettingsDecisionInboxRouteScreen.tsx`).
- Live data sources are repository interfaces with in-memory preview implementations; the approval signer defaults
  to one that refuses to sign. Mounting in the shell belongs to the trunk keeper (Wiring list in #6537).

## What changed

- `agentawareness`: roster and pill, capsule status precedence (stop, working, background), background stop
  targets and failure summary, Force stop behind a Material 3 confirm dialog, composer trigger detection for `@`,
  `#`, `$` and `/` with Markdown code suppression, mention ranking (caps 3 per kind, 8 overall, 20 prefixed), slash
  menu order and gating, `#` pull-request rows that insert a `review-comment` context link.
- `reviewdecisions`: unified diff parser with deletes before adds and pairing, word diffs, preview suppression,
  range selection and labels (`newLineNumber ?? oldLineNumber`), `<review_comment>` block inserted at the composer
  caret with the 200-record cap, decision inbox history, prompt link parsing and resolution.
- `cloudprojects`: account card states, cloud run card copy and `formatDuration`, project removal planner and
  force delete that stops at the first failure, strict QR parser, verification codes, SHA-256 key hash with
  hand-rolled base64url (minSdk 24), fail-closed signer gating, one-time approval key bind, incoming share guards.
- Every Kotlin file in the three folders and every Wave 12G test file is under 600 lines (charter).

## Process

- P: research by a Grok 4.7 high child; plan unit with an API contract.
- A: two audit rounds by an independent Grok 4.7 high reviewer: round 1 FAIL (11 P1), round 2 FAIL (3 narrow P1),
  all folded; QR non-approval rebuttal accepted.
- B: red-first test (748 unresolved references before feature code), three parallel Grok build slices, fix rounds
  for the 600-line split, real cancel and bind-key paths, `#` pull-request rows, then a polish round after viewing
  headless renders (capsule Stop alignment, tinted diff rows, RN copy audit that deleted three preview-only strings).
- C, round 1: the Grok 4.7 reviewer ran out of balance (HTTP 402). The coordinator moved reviews to GPT-6.1 Terra xhigh.
  Terra (fresh reviewer) found 5 P1 and 3 P2. One P1 (screens not mounted) was rebutted under the coordinator ruling that the
  trunk keeper wires the branch. Fixed red-first: canonical QR approval transcripts byte-matching `packages/shared/src/qrApproval.ts`
  and its test vectors, decision history load on entry with per-machine sections, composer, history, sign-in and removal races.
- Terra workers stopped after reading without editing (three attempts), so workers and the round-2 reviewer moved to the
  coordinator's fallback GPT-6.3 Astra high. Terra also declined to finish round 2 because the brief mentioned cryptographic checks.
- C, round 2 (Astra high): 4 P1 (checkout identity across machines, run-pinned Force stop, composer context records with the
  200-record cap, recoverable browser sign-in) and P2s (live QR countdown, RN incoming-share handoff with Retry, guarded cloud
  retry, exact `file:` scheme, test split, whitespace). All fixed red-first.
- C, final pass (Gemini 4 Neon xhigh, after the owner re-allowed Antigravity, because Astra had written the round-2 fixes):
  4 P1 (newest incoming share first, generation checks on sign-out, refresh and machine approval, pull-request `state` and
  `isDraft` in context records, redacted account errors) plus cheap P2s, all fixed red-first. Remaining Gemini P2/P3 items
  are listed under Open.

## Proofs

- Observed on the final tree (the commit that adds this line): `./gradlew --no-daemon --max-workers=2 :app:testDebugUnitTest :app:assembleDebug --rerun-tasks`
  (JDK 17, all 135 tasks executed) passed; preview, dev and production each ran 215 tests (94 Wave 12G), 0 failures, 0 errors,
  1 skipped (the env-gated render class); three debug APKs built. A first attempt at `--max-workers=4` with the default 2 GB
  Gradle heap ran out of memory compiling three flavors from scratch.
- Headless evidence: Robolectric native-graphics renders, Light and Dark for 11 screens, uploaded to #6537 with
  `scripts/pr-evidence-upload.sh` from the final head.
- NOT RUN: emulator or device run (machine rule: no emulator on the build host).
- NOT RUN: `ci:mobile` and `ci:web` (Android-only change).
- NOT RUN: RN golden captures beside the renders (none exist for these screens on this base).
- NOT RUN: live host or Android Keystore integration (repositories and signer are not bound in this lane).

## Open

- Gemini P2/P3 fix-forwards not done here: Force stop `releasing` / `shared` outcome alerts, slash-menu skills section and
  `reservesFork` / compact gating, fenced-code handling when counting context links, partial multi-checkout removal refresh,
  cancel/continue sign-in transient state, retry refresh error labelling, QR sheet polish (bordered Decline, code field
  max length, meta row weights), cloud run action wrapping, decision-history host error copy, prompt-link origin normalisation,
  `collectAsStateWithLifecycle` in two screens, `file:/` single-slash URIs.
- Bind the three repositories and an Android Keystore biometric signer to the live core client.
- Not part of this change: the agents sheet the capsule opens (`ThreadAgentsSheet`), comment image paste, and the
  browser sign-in flow itself.
- `scripts/pr-evidence-upload.sh` can report an evidence commit whose push lost a race on `pr-assets` (the push
  failure is swallowed inside command substitution), and `gh pr edit` fails on gh builds that still query classic
  Projects. Worth a fix in the script owner's lane.
