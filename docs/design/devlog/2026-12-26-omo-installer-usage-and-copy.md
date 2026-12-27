# OmO Installer, Usage Folders and Provider Copy

Branch `fix/omo-p0-install-usage-ui` off `origin/goat2@8eca56c8b6`.

## Goal

OmO installs with its own installer, its usage is read from every folder it keeps sessions in, and web and Android
describe it as its own product.

## Baseline & Audit Evidence

Read on the baseline commit unless marked otherwise.

- `crates/goat2-host-engines/src/providers/install_recipes.rs:173` and `install_recipes_windows.rs:130` installed OmO from the
  npm package `omo-ai`. Observed: `https://get.omo.dev/install.sh` and `install.ps1` answer 200 without a redirect,
  install one program into `~/.local/bin`, check its SHA-256 and replace an older copy there.
- Observed on a native install: `omo update --help` describes "Update omo to the newest release on its channel".
- `usage_ledger/types.rs:860` did not read `SENPI_CODING_AGENT_SESSION_DIR` or `~/.omo/sessions`.
- `fence_choices.rs` did not count the OmO agent and session variables as homes of an account.
- Web and all 9 catalogs said that OmO uses the Pi sign-in and runs on Pi.

## Decisions

- **`self_updating: true` (lane brief).** Install and Update on a working OmO are refused with a sentence that names
  `omo update`. A copy that does not start fails its check, so its install state is unknown and Reinstall still runs the
  installer (`providers/mod.rs:335`, `auth.rs:863`).
- **npm copies stay recognized.** `known_npm_package` keeps `omo-ai` for leftover folders, for the prefix of an existing
  install and for Remove, so a copy that GOAT installed with npm can still be removed.
- **CLI inside the macOS app.** `posix_dirs` lists both CPU folders of the app last, so a person's own `omo` wins. The folder
  of this CPU comes first.
- **Session folders.** `OMO_CODING_AGENT_SESSION_DIR`, then `SENPI_CODING_AGENT_SESSION_DIR`, then `sessionDir` of the
  agent's `settings.json` (as before), then `<agent folder>/sessions`. `~/.omo/sessions` is read as well. Two names of one
  folder are scanned once.
- **Fence.** `SENPI_CODING_AGENT_SESSION_DIR` is included because the ledger now reads it.

## Verification Proofs

Red first: the changed tests ran on the baseline sources and failed for the installer recipes (macOS/Linux and Windows), the
refusal, the app folders, the session folders, the fence variables, the starting label, the composer modes and the
account text.

Results for the final commit are in the pull request.

NOT RUN: a real install from the new recipes on macOS, Linux or Windows; discovery inside an installed OmO.app.

## Open Gaps

- The engine starts OmO's Auto mode with the rules of Supervised (`crates/goat2-engine-sdk/src/pi/session/factory.rs:388`).
  The picker now offers Auto because the host lists it. The engine crate belongs to another lane.
- `providers::fence_install::tests::what_a_person_installs_counts_where_it_was_written` fails on the lane machine on the
  baseline sources as well.
