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

## After the design review
1. A card stands 8 pt (dp) under its reply. The time and the "..." menu of the reply stand once, under its last card. The menu still
   acts on the reply. A reply without a card is as before. A result or a page between a reply and a card ends this: the footer stays
   under the bubble.
2. The iPhone viewer shows the name of the computer. A card knows only its id, so `ArtifactViewerDestination.machineLabel` looks the
   name up for every opener. Without a name it says "Paired machine", never the id.
3. The Android viewer says how a version was made in the nine languages. #7501 landed the same change on `goat2` first and also covers
   `update` and `rename`, so this branch uses that code and its own copy is removed.
4. The fold is the same on both phones and stays: more than 500 characters or 12 lines, cut at 240 pt (dp) with a 40 pt (dp) fade.
   An Android bubble is as wide as the chat and an iPhone bubble of plain text is narrower, so the same words take fewer lines on
   Android and more of them stand above the cut. The card does not depend on it.

## After the code review
1. A link can name the bot's own computer by its mesh id. The card now compares the id this phone paired that computer under, as a tap
   on the link already did, so it shows the kind and the offline or deleted state.
2. Android counted a reply and its card as two new messages. A card belongs to its reply and no longer counts, as on iOS.
3. Known limit: an artifact that no reply links gets its card from the tool call. While that call is on an older page that the phone has
   not read, there is no card. The page a phone reads has no other trace of it, so the host would have to send the artifacts of a run
   with its last reply. That is a follow-up.

## Not changed
- The artifact chips of a normal thread on both phones also take any call with `outputMeta.artifact`, so an artifact the run only
  read can show there.
- The host, the web and the desktop app.

## Verification
See the pull request for commands, results and captures on its head.
