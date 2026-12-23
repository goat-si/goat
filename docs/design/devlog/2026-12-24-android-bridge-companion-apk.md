# Android companion APK (AB-1)

## Goal
A person installs one app on an Android phone, follows five steps and pairs a computer. GOAT on that computer can then see and use
the phone and answer its notifications, and the person can stop it from the phone at any moment.

## Baseline & Audit Evidence
- Baseline `530909ce44` (2026-12-24). No Android bridge code existed.
- Plan review by an independent Opus 5.6 reviewer (high): 0 P0, 6 P1 on the plan, all folded or answered before code was written.

## Decisions
- Wire fields follow the host lane AB-2. Fields only this lane needs are optional additions (agreed on the lane board).
- The phone dials. The address comes from the pairing code, path `/android-bridge/v1`. A later Pen 2 adapter uses the service
  `goat2`, because Pen accepts phones on that service only (reported by AB-2).
- A pause made on the phone can only be lifted on the phone. A host can lift its own pause.
- `isAccessibilityTool` is true as the brief asks. It also shows the service views that apps marked as sensitive data, so the app
  withholds those itself.
- Android settings and app stores are protected until the person allows them, because a host could use them to turn on more access.
- `identityHash` is keyed with a secret of the phone. A plain hash let a reviewer recover a hidden code from a title in a second.
- The control bar never lets touches through. A swipe that would cross it at both edges is refused.
- The notification shade is closed to a host, because it shows text of protected apps. `notifications_list` is the filtered way.
- Plain `ws` to 127.0.0.1 works in debug builds only.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/android-bridge-1-companion-apk` | AB-1 | `apps/android-bridge/` | see the pull request |

## Verification Proofs
Results for the exact head are in the pull request.

## Open Gaps
1. The APK has no Pen library, so it reaches a host only through `wss` or a USB port forward in debug builds. Next step: an adapter
   for `BridgeTransport`.
2. No CI job builds `apps/android-bridge`. Next step: extend the native Android workflow.
3. Release signing and store review are open. A store may question `isAccessibilityTool`.
4. NOT RUN: a physical phone, and background limits of phone makers.
