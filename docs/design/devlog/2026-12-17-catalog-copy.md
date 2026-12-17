# Settings, archive and connector catalogs

## Plan and audit

Base `a0d476596ef50186d79963bd7f90872180c70ca5`, 2026-12-17. Cross-client copy change with no schema change.

- Observed both existing catalog suites pass 10 tests each. At base, `apps/mobile/src/i18n/translations/ko.json:807` and line 1658 name two different actions alike. Distinguish the archive action, archived threads and library across mobile and web, including the lifted catalog. Localize command palette actions and check all nine catalogs with the source hash scanner.
- Read `crates/goat2-host-core/src/core/host_background.rs:135` and `crates/goat2-host-projects/src/projects/auto_pull.rs:1`. Describe the active fast-forward behavior and check translated instructions against the actual Settings page and tab names. At `apps/web/src/settings/SettingsNav.tsx:103` there is one vault page. The separate passkey search target and legacy Secrets tab remain reachable.
- At `crates/goat2-host-connectors/src/lib.rs:171` the registry rejects recipe installation. Keep that error for stale requests while excluding recipes from the list shared by snapshots and tool discovery. Test both outcomes.
- Run both i18n suites, connector tests, typechecks, lint, ratchets, discipline and diff checks. Prepare a draft for simulator verification after independent review.

## Decisions and verification

Implementation `b3f0da3c6ff2bb8b58f20923d166b62ac41c67d4` on `goat/e5837d63`. The old action label was inherited from `916b5ccc1b2` at `apps/mobile/src/i18n/translations/ko.json:52` and `apps/web/src/i18n/translations/ko.json:638`. Kept English search aliases while translating the displayed commands. Updated the computer setup and thread recovery paths without changing permission checks or deletion behavior.

- Observed before fixes: the Korean action was a noun in both clients, the storage hint skipped its parent page, and the new ready-only assertion failed. The mobile source scanner identified five missing palette hashes and seven missing dialog hashes. The recovery test detected the old path.
- Observed after fixes: `pnpm --dir apps/web test src/i18n/ src/settings/SettingsNav.test.tsx src/settings/ProjectsSettingsPage.test.tsx src/device/DeviceAuthModal.test.tsx` passed 143 tests. `pnpm --dir apps/mobile test src/i18n/ src/features/keyboard/ src/features/goat-bot/MobileBotWork.test.tsx src/features/goat-bot/mobileBotHomeControls.test.tsx src/features/home/useThreadListActions src/features/threads/use-composer-command-menu src/native/GoatComposerEditor.ios.test.tsx` passed 198.
- `cargo test -p goat2-host-connectors` passed 7 tests. `cargo fmt -p goat2-host-connectors --check`, both app typechecks, `pnpm lint:oxlint`, `pnpm check:i18n`, `node scripts/check-discipline.ts origin/goat2 HEAD` and `git diff --check origin/goat2 HEAD` exited zero. No ratchet ceilings changed.
- NOT RUN: Release Hermes simulator boot and screenshots require the Mac QA handoff. Keep the PR in draft.
