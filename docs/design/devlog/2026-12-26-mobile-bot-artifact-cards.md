# Artifact cards in the phone bot chat

## Goal
An artifact that a bot made or named in a reply shows as a card in the iPhone and Android bot chat, stays in sight when the
long reply is folded, and opens in the artifact viewer.

## Cause
Baseline: `origin/goat2` at `7f6457a3aa0`. The reported reply made an artifact with `artifact.create` and linked it with
`goat-artifact://v1/<id>?host=<node>` in the middle of a long text.

- The page a phone reads holds both the link and the call, with `outputMeta.artifact` (id, version, kind, title).
- iPhone: `GoatBotPageProjection` turned such a call only into a step. Its artifact rows read `artifact.created` lines and
  `artifact` items, which the host does not write. The link was in the part of the reply that Show more hides (240 pt).
- Android: `LiveGoatBotFullSupport` made a row, but above the reply, in English, and also for an artifact that the run only read
  or deleted, because the host adds `outputMeta.artifact` for those calls too. A linked artifact had no row.
- Web shows chips after the closing answer (`turnArtifactTargets.ts`) and does not have this gap.

## Decisions
1. The rules are in the shared core, `goat2-client-core` `domains/artifacts/reply_cards.rs`, with golden vectors that the iOS and
   Android tests read too. Both apps only draw.
2. A card is a row of its own under the reply. It is not part of the bubble, so the fold cannot hide it.
3. A run shows an artifact once: under its last reply that links it, else under the last reply of the run. Before a reply follows
   the call, the card stands at the call. The row keeps its id when it moves.
4. Only create, update and promote give a card (`project_turn_artifact`), as on the web.
5. A reply gives at most 8 cards for links. The other links stay in its text.
6. A card reads its artifact from the bot's computer to learn the current title and whether it still exists. A link that names
   another computer asks that computer nothing until the person taps, as decided for link chips on 2026-12-24.
7. Offline cards stay open to a tap, because the viewer shows a saved copy. A deleted artifact's card says so and does nothing.

## Not changed
- The artifact chips of a normal thread on both phones also take any call with `outputMeta.artifact`, so an artifact the run only
  read can show there.
- The host, the web and the desktop app.

## Verification
See the pull request for commands, results and captures on its head.
