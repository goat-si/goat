# Mobile Pool ownership through a Pen handover

## 2026-12-15 · Plan

On goat2_botopen1215_owner, base ad8c76bf4a plus 466b03e4702 gave merge 47deaa3d56.
At that merge, apps/mobile/src/features/goat-bot/mobilePoolOwner.ts:62-100
ranks sockets by creation time and learns a subscription from any status.
packages/client-runtime/src/connection/supervisor.ts:1183-1187,1241 publishes
the actual session, including a handover while the old lease is open.
GOAT 1 at 916b5ccc1b2 packages/client-runtime/src/connection/supervisor.ts:367,1082
also publishes and clears sessions, but lacks this Pen handover and Pool feed.

Bind mobile readings to those publications and the existing synchronous
subscription callback in packages/client-runtime/src/goat2/wire.ts:441-459.
Exercise a candidate loss, a winning replacement, a probe, denial and close
with synthetic data and the production session and supervisor. Check route
selection, pending sends, package types and the roaming regression suites.
Integration owns native evidence and landing.

## Red with unchanged production code

Observed with pnpm --filter @goat/mobile test --maxWorkers=4 mobilePoolOwner.session
on 47deaa3d56 production code. All three regressions failed. With the path
decision held until after the status reply, the direct candidate published
generation 9 early. After the relay candidate lost, the supervisor still held
the original session but generation 2 had no route. After a session probe,
denying the permanent subscription still left generation 1 routable.
The harness uses Driver.make, EnvironmentSupervisor.make and TestClock.

## Audit and implementation

Grok A identified two risks. Preserve the supervisor's forced clears and
handover skip, and cover proactive sends as well as route publication.
In c4d7be9e9d the synthetic unadopted socket received one action instead of
zero. The real driver also accepted an unrelated status before its own answer.

At 5ae7f124af, packages/client-runtime/src/goat2/session.ts:919-943,1041,1091-1092
associates an identified session with its socket observer, forwards validated
identity and scopes, and composes the existing Hub roster callback. The wire
matches the subscription before invoking either observer. One-shot probes
still prove liveness even when their own answer is an error.
packages/client-runtime/src/connection/supervisor.ts:426-450,1204,1259 applies
the winner and retires its predecessor in one publication. Forced clears and
the handover skip retain their original callers.

apps/mobile/src/features/goat-bot/mobilePoolOwner.ts:73-117,180-194 stages
the latest decision until adoption. A repeated decision is quiet. A partial
reply after Pool membership cannot authorize a standalone send. The new
same-generation conflict test first observed an old grant still passing
dispatch, so both live rosters and the main bot now have to agree.
apps/mobile/src/features/goat-bot/proactiveClient.ts:199,311,376 ties commands
and answers to the adopted socket. No socket, status body or credential enters
the wire contract or the persisted outbox. The outbox fixture at 01d957ea30
uses the real route so it includes the elected main bot.

## Verification

Observed on 01d957ea30 with the unmodified transport and wire.

- pnpm --filter @goat/mobile test --maxWorkers=4 mobilePoolOwner proactiveClient MobileProactiveBriefingCard MobileProactiveBotSection GoatBotRouteScreen.pool useMobileGoatBotSession.outbox roaming.integration exited 0, 50 passed in 8 files.
- pnpm --filter @goat/mobile test --maxWorkers=4 src/features/goat-bot src/connection MobileProactiveBotSection exited 0, 1,991 passed and one skipped in 208 files.
- NOT RUN: opt-in fleet performance measurement, apps/mobile/src/connection/fleet-perf.test.tsx:438.
- pnpm --filter @goat2/client-runtime test --maxWorkers=4 src/connection src/goat2 exited 0, 1,363 passed in 138 files.
- pnpm --filter @goat/mobile typecheck and pnpm --filter @goat2/client-runtime typecheck both exited 0.
- git diff --check 47deaa3d56 HEAD, node scripts/check-discipline.ts 47deaa3d56 HEAD and pnpm lint:oxlint on the changed TypeScript files exited 0.
- NOT RUN: native build, device reproduction, release, and PR CI. This verifies the reproduced session and subscription races. The reported screen can have other causes.
- pnpm check:ratchets exited 0, including the wiring checks.

At 37cb2f9397 a test-only extension exercises chat recovery through the
surviving session. It takes the generation 2 route, lists the mapped bot,
confirms its thread and invokes channel ingest with synthetic input. Exactly
one send_input with the current expected owner reached the original host
double and none reached the loser. A replacement with matching owner counters
must supply its own status before it can authorize anything. The same focused
command above exited 0 with 51 passed, as did mobile typecheck, changed-file
lint and discipline.
The extended mobile suite on 37cb2f9397 passed 1,992 tests across 208 files
with the same single opt-in performance skip.
The final pnpm check:ratchets run on 37cb2f9397 exited 0 without baseline changes.

## Independent check and handoff

Grok C passed the 47deaa3d56..01d957ea30 lifecycle diff with no P0 or P1
findings. It checked the ordering of adoption and retirement, the permanent
subscription boundary, and command and roster isolation. The later commits
37cb2f9397 and 66a675f139 changed only tests and this log. The production
diff reviewed is unchanged. Integration owns device evidence and the PR.
