# Android secret vault: entering and carrying secrets on the phone (SV-4B)

## Goal
A person can answer a secret request on Android and see how the answer travels, which site it is for and who wrote the text. A key pasted into
a message never becomes part of the message. Host, web and iOS parts are separate lanes (SV-1, SV-2, SV-3, SV-4A).

## Baseline & Audit Evidence
Baseline `goat2` 4c2f216532 (2026-12-23), which includes #7087.

- Inferred from code: the card used Material outlined fields inside the thread, showed no route or address, and kept typed values in the
  composition. The Inbox had a second form with the same fields.
- Inferred from code: `DecisionItem` (`crates/goat2-contracts/src/decision.rs`) has no `secret` object. Kind, `siteOrigin` and `delivery` are
  only on the `request.opened` line, so the card treated every login as a single value. Not reproduced against a live host.
- Observed in a test: `BasicSecureTextField` in Compose Foundation 1.7.6 hides characters on screen but gives accessibility services the
  plain value. The field now reports bullets while the value is hidden.
- Observed in a render: a `clip` around `ModalBottomSheet` cuts off the bottom of the sheet. The secret sheets set their own shape.

## Decisions
- Coordinator: `routeTrust` comes from the reply to `open_secret_intake`, and `host_status.secretIntake` says whether a host has it. While
  `vaultSkip` is `sandbox_bypass`, saved items are hidden. The Inbox opens the thread and takes no secret itself.
- Coordinator: 15 existing files outside the first list may be changed by a few lines each.
- Lane: a hub that carries the answer always locks the input until the person trusts that hub for that request, whatever route the host
  reports. This phone cannot seal an answer yet, so the hub could read it.
- Lane: no answer to the route check locks the input. A host that says it has no check stays usable on a direct connection, with neutral text.
  A host that once offered sealing and stops is locked.
- Lane: values live in one in-memory store and are cleared two minutes after the screen or the app is left. Strings made by the text field
  and the JSON encoder cannot be overwritten. The code says so.
- Lane: messages carry `[secret:NAME]`. The marker is added when the message is sent and becomes a lock chip wherever text can be edited or read.

## Active Branches/SHAs
| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `feat/secret-vault-4b-android-ux` | SV-4B | `features/secrets` and thin hooks | see the pull request |

## Verification Proofs
Results on the final commit are in the pull request.

- Plan audit: two rounds, both FAIL. Findings and answers led to the hooks in this branch.
- Security review and UX review of f246d9de47, two independent reviewers: both FAIL, 14 P1, no P0. The largest were a hub that could unlock the card by reporting a safe route, a second hub used for the answer, and a
  sheet that closed without a word when the connection dropped.
- Final audit of 0f4073eec1, a third reviewer: the 14 are fixed, and one new P1. A key pasted into "Edit & resend" was sent as text. It now
  becomes a chip there too. Finding an open request again no longer depends on how fast the phone draws.
- NOT RUN: emulator or device, TalkBack, real keyboards and password managers, and any host with `open_secret_intake`. No such host exists on
  the baseline.

## Open Gaps
1. No envelope is sent. `SecretEnvelopeSender` has no implementation until SV-2's sealing code is available on Android. Before it is
   connected, map the environment id to the host id in the offer, and match an offer of the kind `code`.
2. The 6-digit comparison has a screen, but nothing supplies the number yet. The card says so and stays locked.
3. The composer for a new task, the bot chat and the typed answer to a question do not take pasted keys out.
4. Taking over and handing back a browser from the sheet is hidden until a caller exists.
5. The thread sends its answer through the existing controller. The route is compared directly before that call, but the controller
   resolves the connection once more by itself.
