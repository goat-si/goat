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
- Coordinator: the phone decides from its own connection whether a hub is in between. `hub_forwarded_sealed` unlocks nothing while the phone
  does not seal, and it is a contradiction on a direct connection. The id a sealing offer must carry comes from the phone's pairing record.
  An offer with another id, or one the app cannot read, locks the input. Without a pairing record the hub counts as able to read the answer.
- Lane: the connection and the target are read once per check. The check, the vault save and the answer all use those two, and a change in
  between is caught right before the answer is handed over. After that the answer goes over the checked connection or fails. A reconnect to
  the same computer counts as the same connection, because it is dialled with the node id and the key from the pairing record.
- Lane: on a direct connection the card shows the computer's name from the pairing record. A host cannot put another name there.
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
- Observed in the code while answering SV-2: a hub could present another computer's request as its own, report `hub_forwarded_sealed` and get an
  unlocked card that said the hub cannot read the answer. No host reports routes yet. `SecretAnswerFlowTest` covers the fixed cases.
- Inferred from code: the offer was read in a format SV-2 does not use, so its address would not have been compared.
- Review of d5059fe430, an independent reviewer: FAIL, three P1. An offer without its keys and signature was accepted, two computers without a
  pairing record could be swapped behind the same hub, and the answer looked up its connection again after the check. All three are fixed. Round 2 on 85ea0592e6: FAIL. Two points are fixed,
  the number types in an offer and when an offer counts for remembering a computer. Two are not taken over: the answer may still use the
  checked connection when another one becomes available, and a reconnect does not start a new check. The value reaches only the computer and
  the hub the person agreed to in both cases. There was no third round.
- Found after 217df52c17, while comparing with iOS: editing a queued message showed `[secret:NAME]` in the field and kept a pasted key as text. It
  now works like "Edit & resend", with a test on the real strip. No reviewer has looked at it.
- NOT RUN: emulator or device, TalkBack, real keyboards and password managers, and any host with `open_secret_intake`. No such host exists on
  the baseline.

## Open Gaps
1. No envelope is sent. `SecretEnvelopeSender` has no implementation until SV-2's sealing code is available on Android. Two things have to be
   settled before it is connected. A computer added through the GOAT account has its node id from the account service, which can also replace
   the connection key of a saved computer, and the pairing record does not tell that apart from a scanned code. And pairing a computer again replaces its saved id without a warning.
2. The 6-digit comparison has a screen, but nothing supplies the number yet. The card says so and stays locked.
3. The composer for a new task, the bot chat, the typed answer to a question and the feedback on a plan do not take pasted keys out.
4. Taking over and handing back a browser from the sheet is hidden until a caller exists.

## Note of 2026-12-24

The app seals answers for checked machines now, and the six-digit check has a source. See [the mobile sealing entry](2026-12-24-secret-vault-mobile-sealing.md).
