# 2026-12-09 Settings Secrets: honest vault copy (Domain 4 P1)

Branch `goat2_domain4_vault_settings_honesty` from `origin/goat2` @ `7fc45fb11ca00d5873aef2d039b2b2357cf3c208`. Class C2 (user-facing copy + one small UI status row in one page, 9 locale catalogs, tests).

## Finding (audit)

Backend truth, `crates/goat2-host-secrets/src/vault.rs`:

- `ManagedSecretsVault` exposes only `list` (metadata), `create`, `rotate`, `revoke`. No method returns or resolves a raw value; no caller outside the vault reads `managed-secret-*` values (`rg 'ManagedSecretsVault'` hits only `vault.rs`, `lib.rs`, `host_services.rs`, `commands/secrets.rs` list/create/rotate/revoke). `last_used_at` is always `None`.
- Values are stored by `FileSecretStore` (`store.rs`) as plain bytes in owner-only files (`0600`, dir `0700`). No encryption.
- Agent access to the vault is Stage 3+, out of scope of P3-V (`docs/lanes/PART3.md` "P3-V secrets (stages 0-2)": "Vault (stage 3+) is out").

User-facing strings that contradict this (`apps/web/src/i18n/translations/<locale>/settings.secrets.json`, all 9 locales):

| key | current EN | problem |
|---|---|---|
| `settings.secrets.safetyBody` | "Secret values are encrypted on the host ... Agents only receive scoped runtime access when a policy allows it." | not encrypted; agents receive no access at all |
| `settings.secrets.revokeConfirmPrompt` | "Any integration or routine using this secret will stop authenticating immediately." | nothing uses a vault secret |
| `settings.secrets.emptyBody` | "Add scoped credentials ... without placing raw tokens in prompts or config files." | implies the vault replaces tokens in config/prompts today |
| `settings.secrets.pageSubtitle` (ko only) | "안전하게 보관해요" plus same framing | keep; EN is factual, ko re-aligned with EN |
| `settings.search.pageSecrets.description` | "Store write-only API keys ... on the host." | factual; add "not used by agents yet" so search result is honest |

No dead controls: Add / Rotate / Revoke all reach real host commands (`create_secret` / `rotate_secret` / `revoke_secret`). The "References" metric counts `secret_reference` entries the local vault never produces (display only, left as is).

## Plan

1. EN copy (`en/settings.secrets.json`, `en/settings.search.json`):
   - `safetyBody`: "Values are saved on this host in files only your user account can read. They are not encrypted, and they are never shown or copied again after saving."
   - new `settings.secrets.agentAccessTitle` = "Not used by agents yet", `settings.secrets.agentAccessBody` = "Agents, routines and integrations cannot read or use secrets saved here yet. They stay on this host for a later release that adds agent access."
   - `emptyBody`: "Save credentials for providers, MCP servers, webhooks or projects on this host. Agents cannot use them yet."
   - `revokeConfirmPrompt`: "Revoke \"{name}\"? Its value is deleted from this host and cannot be recovered."
   - search description: "Save write-only API keys, tokens and scoped credentials on the host. Agents cannot use them yet."
2. UI (`apps/web/src/settings/SecretsSettingsPage.tsx`, `secrets/copy.ts`): inside the existing safety section add a status row `data-secrets-agent-access="unavailable"` with title + body. Tokens only, no new literals. Applies to local and remote machine views (same component).
3. Same keys translated in de, es, fr, ja, ko, pt-BR, ru, zh. `node scripts/check-web-i18n.ts` and `catalogs.test.ts` keep 0 missing keys.
4. Red-first tests in `SecretsSettingsPage.test.tsx`: (a) agent-access status row renders with honest copy in EN; (b) no locale's `safetyBody`/`revokeConfirmPrompt`/`emptyBody` claims agent use or encryption (guard on all 9 catalogs: agentAccess keys exist, EN strings contain no "encrypted on"/"runtime access"/"stop authenticating").
5. Screenshots before/after of Settings > Security & System > Secrets via Playwright on the web dev server with an injected store, uploaded with `scripts/pr-evidence-upload.sh <PR>`.

## Verify

`pnpm --filter @goat2/web typecheck`, `pnpm --filter @goat2/web exec vitest run src/settings/SecretsSettingsPage.test.tsx src/i18n/catalogs.test.ts`, `node scripts/check-web-i18n.ts`, `pnpm check:ratchets`, `node scripts/check-discipline.ts`.


## Audit (A-gate, Grok `xai/grok-4.7`, task `thr_1df82e04d54bc515814c9912e0f63d6e`)

VERDICT: PASS, no P0/P1. Confirmed no reader of `managed-secret-*` values outside the vault (`rotate` reads the old value only to roll back), and that "files only your user account can read" holds on Windows (`crates/goat2-engine-api/src/private_fs.rs` owner-only DACL). P2s applied in Build:

- `safetyBody` now says GOAT never shows or copies a value again (the account itself can read the files).
- `agentAccessBody` no longer promises a later release (Stage 3+ is deferred without a ruling): "Agents, routines and integrations cannot read or use secrets saved here yet. Saving a secret only stores it on this host."
- Catalog guard denies each locale's old claim fragments (encryption, runtime access, revoke stops integrations, tokens-in-config replacement, ko "안전하게 보관"), and ko `pageSubtitle` drops "안전하게".
- de/es/pt-BR keep their own quote marks in `revokeConfirmPrompt`; ja keeps 取り消す.

## Build

- `apps/web/src/settings/SecretsSettingsPage.tsx`: status row `data-secrets-agent-access="unavailable"` (`StatusPill` muted + body) inside the safety box, shown in every load state and for remote machines.
- `apps/web/src/settings/secrets/copy.ts`: `agentAccessTitle`, `agentAccessBody`.
- 9 x `settings.secrets.json` (`safetyBody`, `emptyBody`, `revokeConfirmPrompt`, new `agentAccessTitle`/`agentAccessBody`, ko `pageSubtitle`) and 9 x `settings.search.json` (`pageSecrets.description`).
- 4 tests in `apps/web/src/settings/SecretsSettingsPage.test.tsx` (red before the copy change: 4 failed / 9 passed).

## Check

- `pnpm exec vitest run --project unit src/settings/SecretsSettingsPage.test.tsx src/i18n/catalogs.test.ts src/settings/settingsSearch.test.ts` (in `apps/web`): 3 files, 31 passed.
- `node scripts/check-web-i18n.ts`: 9 languages, 8014 keys, 0 missing keys, 0 problems.
- `pnpm --filter @goat2/web typecheck`: exit 0.
- `pnpm check:ratchets`: exit 0.
- `node scripts/check-discipline.ts`: 0 findings.
- Before/after captures: Playwright (Chromium headless) on the fake host, Settings > Security & System > Secrets, light and dark, list / empty / revoke confirm, seeded through `enableSecretsScene`; uploaded to the PR.

## C-gate (same reviewer, `continueFrom`)

- Round 1 on `ade757894b2`: VERDICT FAIL, one P1: de `settings.search.pageSecrets.description` said "Schreibgeschützte" (read-only) for write-only. Fixed in `9819232c198` ("Nur beschreibbare ..."), and "Schreibgeschützt" joined the de denied phrases in the catalog test. P2/P3 fixed too: de "Geheimnis", es "ámbito", zh "提供方", ru/pt-BR write-only attached to the values, fr "clés d’API", ja title "エージェントはまだ使用できません". The KO test uses `flush()` instead of a fixed sleep (`check-discipline` test-fixed-sleep).
- Round 2 on `9819232c198`: VERDICT PASS, no P0/P1.
