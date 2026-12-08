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

