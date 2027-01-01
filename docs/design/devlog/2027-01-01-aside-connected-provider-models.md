# Aside: models of connected subscriptions, and which account is in use

## Goal
Claude, ChatGPT and other providers connected in Aside show in GOAT's model picker on every OS. When something is missing, the
picker says why and what to do.

## Baseline & Audit Evidence
Baseline `aee688e6c9`. Reported on 2027-01-01 from Windows: only `aside/normal` and `aside/instant`. "Program text" is the
readable text inside the shipped Aside daemon 2.0.2653.51 and CLI 2.26.1229.110.

Three machines, three causes. Names, counts and ages were read, never a key, a fingerprint or a credentials file.

| Machine | Found |
| --- | --- |
| Windows A, CLI 2.26.1229.110 | Aside is installed but was never set up: no data folder, app closed. The two models are right, the reason shown was not enough |
| Windows B, CLI 1.26.906.1630, then 2.26.1231.858 | The current account `u0` is signed out, `u1` is signed in with a Claude subscription. Also cause 2 |
| Mac, CLI 2.26.1224.1830 | A connected ChatGPT subscription was missing too. Only its custom provider's 23 models showed |

1. GOAT read `providers.*.models` of `models.json`. Aside writes models there only for custom providers and a few sign-ins. A
   Claude or ChatGPT subscription and a built-in provider with a key have none. This does not depend on the OS.
2. `accounts.json` calls `u0` active while the CLI says it is signed out, so that file proves no sign-in.
3. The model picker showed no reason for a provider in the warning state.

### Where the list comes from
- No CLI command prints the models. The daemon has `models.listAvailable`, but a local client must sign a challenge with Aside's
  installation key through its private native module. That is the CLI's own authentication, so GOAT does not use it.
- Aside caches the list of its own picker in `u/<n>/cache/models.json`: one entry per provider, with `visibleModelIds`. It fetches
  an entry only for a provider with credentials. `cache/openai-codex-models.json` has the models of the ChatGPT account.
- Confirmed on Windows B (entry `anthropic`, 5 visible models) and on the Mac (`openai-codex`, 11 visible models).

## Decisions
- GOAT reads these two files with the same guards as the other metadata: no links, a size limit, no values in errors.
  `credentials.json` stays unopened, although its provider names would be the exact list of connections.
- A Claude subscription and an Anthropic key share one entry. Aside's `accountModelCatalog` mark in `models.json` tells which is
  connected, and goes away on a disconnect. A Mythos model needs the access that this mark lists.
- ChatGPT: the visible models that the account has. `openai` is fetched for ChatGPT too, so beside ChatGPT it proves no key.
- `asideDisconnected` hides a provider. Before, GOAT also kept offering the models of a disconnected custom provider.
- An entry a week older than the newest one is not used. A turn refreshes only its own provider, so a shorter time would hide a
  provider that is merely idle.
- Which account: the one the CLI names as current, for the models too. `aside account use` can choose another one than the app.
- GOAT does not switch accounts by itself, because another Aside account is another browser with its own sign-ins. Settings has
  one button per signed-in account. The plan label and the messages name the account in use.
- The picker shows the reason above the models, with a way to the provider's settings. The messages are translated.

## Verification
VERIFICATION_PLACEHOLDER

## Known limits
- A provider whose mark is only its cache entry can stay listed after a disconnect, for a week after Aside last refreshed another
  one, or as long as it is the only one. A turn on it fails with Aside's own reason.
- An OpenAI key beside a ChatGPT subscription is not listed on its own. Remote Control lists everything.
- Aside's own models beyond Normal and Instant depend on the plan and are not listed without Remote Control.
- The format of the cache is not documented by Aside. If it changes, these models are missing again, and nothing else breaks.
