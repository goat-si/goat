# Mobile model favorites saved on the GOAT 2 host (#6330)

## Goal
Tapping a model's star in the phone's model picker (Settings > GOAT Bot > Model, or a thread's model sheet) stars or
unstars it on the paired computer, with no "Favorites not saved" dialog. Issue: goat-si/goat#6330.

## Baseline & Audit Evidence
Baseline `origin/goat2` f33db24edf (2026-12-18). Read from code (inferred), then proven by the fail-first runs below.

- The star calls v1 `server.updateSettings { setModelFavorites }`
  (`apps/mobile/src/features/threads/thread-settings-session.tsx:211-225`) and shows "Favorites not saved" on failure
  (`:231`).
- On a Pen phone socket `server.updateSettings` was in `GOAT2_PHONE_LOCAL_ONLY_RPC_METHODS`
  (`packages/client-runtime/src/goat2/phonePolicy.ts:95`), so `commandPermissions.authorize` refused it with "This
  action is only available on the host desktop app." (`packages/client-runtime/src/state/commandPermissions.ts:84`)
  before anything reached the host.
- The host could not have taken it anyway: `HostSettings` and `update_settings` had no favorites field
  (`crates/goat2-contracts/src/settings.rs`, `crates/goat2-contracts/src/subscribe/client_frame_settings_projects.rs`),
  the Pen session served no `server.updateSettings` handler (`packages/client-runtime/src/goat2/session.ts`
  `goat2Methods`), and its v1 settings projection left `favorites` null.
- Desktop web keeps its stars per device in localStorage (`apps/web/src/providers/favorites.ts`); unchanged here.

## Decisions
- Owner directive: persist favorites over the host settings path. The host keeps `HostSettings.modelFavorites`
  (in `settings.json`), changed only by `update_settings.setModelFavorites` with v1's star/unstar semantics
  (`packages/shared/src/serverSettings.ts:416-431`), so concurrent taps from two devices do not overwrite each other.
- Phone policy: `setModelFavorites` alone, on this machine, is a phone setting under `settings:write`, like
  prompt suggestions. Mixed with any other field, or naming another machine, it stays `LocalUiOnly`.
- Bounds: 256 favorites and 256 changes per frame. Provider ids follow v1's slug rule, model ids are trimmed,
  non-empty, at most 256 characters, no control characters. A star past the cap is refused before anything is saved.
  A hand-edited `settings.json` keeps its valid entries.
- `modelFavorites` is always written on the settings feed, so the phone tells a host that keeps stars from an older
  one and says "Update GOAT on this computer to save favorite models from your phone." instead of sending a frame the
  older host would refuse.
- v1's `migrateModelPreferences.favorites` is dropped on GOAT 2 hosts: the host's list is the record.
- The settings catalog lists `modelFavorites` as person-only (every `HostSettings` field must be listed). A person's
  settings patch may not replace the whole list (`model_favorites_requires_star`); stars change one at a time.
- `crates/goat2-host-core` stays under its line ratchet: seven one-to-one `if let Some` assignments in the
  `update_settings` handler moved into the existing `assign_opt!` list, with no change in behavior.

## Wiring
| Layer | Piece | Path |
|---|---|---|
| Contract | `ModelFavorite`, `ModelFavoriteChange`, caps | `crates/goat2-contracts/src/settings.rs` |
| Contract | `HostSettings.model_favorites` (feed and file) | `crates/goat2-contracts/src/settings.rs` |
| Contract | `model_favorites::{clean_changes, apply, keep_valid}` | `crates/goat2-contracts/src/settings.rs` |
| Contract | `update_settings.setModelFavorites` | `crates/goat2-contracts/src/subscribe/client_frame_settings_projects.rs` |
| Contract | generated TS and JSON Schema | `packages/contracts-rs/src/generated/`, `packages/contracts-rs/schema/` |
| Host | apply, cap refusal before save | `crates/goat2-host-core/src/core/commands/execute_8_9_14.rs` |
| Host | phone policy: `settings:write`, alone, this machine | `crates/goat2-host-ws/src/ws/phone_policy.rs` |
| Host | settings catalog: person-only, read-only as a whole list | `crates/goat2-host-ports/src/control/settings.rs`, `crates/goat2-host-ports/src/mcp/control_extended.rs` |
| Runtime | favorites-only patch is not local-only | `packages/client-runtime/src/goat2/phonePolicy.ts` |
| Runtime | permission gate the dialog came from | `packages/client-runtime/src/state/commandPermissions.ts` (unchanged) |
| Runtime | `server.updateSettings` -> `update_settings` | `packages/client-runtime/src/goat2/notificationsMethods.ts` |
| Runtime | handler registration, `modelFavorites` -> v1 `favorites` | `packages/client-runtime/src/goat2/session.ts` |
| Mobile | star toggle and failure dialog | `apps/mobile/src/features/threads/thread-settings-session.tsx` (unchanged) |
| Mobile | star state from `settings.favorites` | `apps/mobile/src/features/threads/thread-settings-session.tsx` (unchanged) |

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/6330-mobile-model-favorites` | #6330 lane | contract, host, runtime | see PR (2026-12-18) |

## Verification Proofs
Fail-first (production change reverted, tests kept), 2026-12-18:
- `vp test run src/goat2/notificationsMethods.modelFavorites.test.ts src/goat2/mobileRpcMethods.test.ts` -> 5 failed (policy refused
  the star, no handler, `favorites` stayed null).
- `vp test run src/state/session.test.ts` -> 1 failed (`permissionAtom` false for a star on a Pen socket).

PROOFS_PLACEHOLDER

## Open Gaps
- Desktop web still keeps stars per device (localStorage), so stars made on the phone do not show on the desktop
  picker and the other way round. Next step: read and write `HostSettings.modelFavorites` in `apps/web` and migrate the
  localStorage list once.
- Hiding a model from the phone (`setModelsHidden`) is still desktop-only on GOAT 2 hosts.
