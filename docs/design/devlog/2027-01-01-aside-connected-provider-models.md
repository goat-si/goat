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
  A running bridge asks again when the account of the app changes, not after `aside account use`.
- A token has its own account. While one is set, GOAT lists nothing from the account files of this machine, also when Remote Control
  does not answer. Otherwise a turn with the token could start on a model only the local account has.
- GOAT does not switch accounts by itself, because another Aside account is another browser with its own sign-ins. Settings has
  one button per signed-in account. The plan label and the messages name the account in use.
- The picker shows the reason above the models, with a way to the provider's settings. The messages are translated.
- Expired sign-ins. In the program text, Aside keeps the state `auth-expired` only with the credentials, and no CLI command tells it. The
  cached list does not show it: on the Mac it was fresh while the ChatGPT sign-in had expired. So GOAT learns it from the first turn
  that fails with "The <provider> sign-in has expired", keeps it by account and provider in the bridge's state folder, and lists that
  source as not available with "Sign in again". The host checks the provider after such a turn, so the picker follows within seconds.
- The mark goes after a turn that works, or when `credentials.json` was written more than 10 seconds after the failure. GOAT reads
  only the time of that file and does not open it. Without this the provider would stay blocked after a new sign-in.
- GOAT shows 256 models at most. Models the person entered come first, then the default model, then the cached lists up to 250, so a
  cached list does not push out Aside's own two.

## Verification
Live:

- Windows B, the real account, with the built bridge alone and no GOAT setting changed. Without a choice: `u0`, signed out, another
  account signed in, 2 models. With `u1`: Claude Opus 5.6, Sonnet 5.6, Haiku 5.5 and Fable 5.2, and a turn on Sonnet 5.6 answered.
- Windows A, throwaway host with its own data folder, the real Aside CLI with Aside closed, and account files made to look like those
  of Windows B, with the lists of Aside's public catalog: the picker shows the four Claude models and why Aside could not be checked.
- Windows A, the same with a stand-in CLI: `u0` is signed out, one click on the button of `u1` makes the provider ready, and the picker
  shows Claude Code, ChatGPT and Aside Free.
- Mac, the real account `u0`, with the bridge alone, built at `436d55405b`: 23 custom provider models, 11 ChatGPT models and the 2 of
  Aside Free. `u1` and `u2` are signed out and gave only the 2 of Aside. A turn on ChatGPT's GPT-6 Luna FAILED, because Aside's
  ChatGPT sign-in had expired, and the bridge said so. A turn on `aside/instant` answered.
- Mac, the same account with the bridge alone, built at `fc9997fd9f`, while the ChatGPT sign-in was still expired: ChatGPT was listed as
  available, a turn on it failed with "The ChatGPT sign-in has expired.", and the next session 15 seconds later listed it as not
  available with "Sign in again". The other two sources stayed available, and a turn on `aside/instant` answered.

Tests: `connected_tests.rs` runs on every OS and failed before the change, with no model of either subscription and the models of a
disconnected provider. The late reply, the account and the "not set up" state are in `usage_and_access.rs` (Unix only, as GOAT
runs no script as the CLI on Windows). On Windows `cargo test` and clippy for `goat2-aside-acp` pass. In `goat2-engine-acp`
one test fails on Windows A because it expects no Antigravity CLI on the machine.

Two web tests fail on Windows with and without this change: "imports a lazy domain's strings and the whole English catalog only
through the group modules" (`catalogGroups.test.ts`) and "install: start, progress through v1's phases, the probe reports the CLI"
(`hostProviderPort.test.ts`).

The first review found that a late usage reply lost the account Aside had named, so the models of a signed-out account could show,
and that the account's metadata could carry a browser profile name. The second, on `e1e3d069a4`, found that a switch of the account
during a check went unnoticed, that local models were offered beside a token, that the account button could use the accounts of an
earlier check, that a ChatGPT cache file without a list replaced a recorded empty list, and that an email address in the id of a
provider or the name of a model was passed on. All are fixed and have a test. The one for the switch is Unix only and did not run on
Windows A. It passed on Linux in the third review, which found nothing that blocks on `1edb0a09fb`. The expired sign-ins and the limit
of 256 models came after that review. Of the live checks above, only the one at `fc9997fd9f` ran after these fixes.

- NOT RUN: an answered turn on a ChatGPT model and the end of its mark after a new sign-in (both need the person to sign in), the
  picker itself on a real account (Mac and Windows B ran the bridge alone), and a real account switch in GOAT on Windows B (the person
  decides).
- NOT RUN, by connection: only a Claude subscription ran a turn. Grok has a list in a test. GitHub Copilot, Kimi Code, Muse Code, Vercel
  Token Pass, MiMo Token Plan and providers with an API key were not tried at all.

## Known limits
- A provider whose mark is only its cache entry can stay listed after a disconnect, for a week after Aside last refreshed another
  one, or as long as it is the only one. A turn on it fails with Aside's own reason.
- An OpenAI key beside a ChatGPT subscription is not listed on its own. Remote Control lists everything.
- Aside's own models beyond Normal and Instant depend on the plan and are not listed without Remote Control.
- A session that starts while the account is being switched can still show the account from before. The next one asks again.
- Before the first failed turn an expired provider looks usable. When Aside renews the sign-in of another provider it writes the same
  file, so the mark can go early. The next failed turn sets it again.
- Of a provider with more than about 250 cached models, the rest is not listed. Custom providers with more than 254 models of their own
  still push out Aside's own two, as before.
- For a provider on another machine the picker shows the reason without the link to its settings.
- The format of the cache is not documented by Aside. If it changes, these models are missing again, and nothing else breaks.
