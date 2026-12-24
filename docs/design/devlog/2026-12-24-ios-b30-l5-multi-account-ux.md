# iOS: several accounts of one provider

Status: built, checks in progress. Base `90432ec904`.

A Codex account named "work" showed a generic chip in the iPhone's model picker, and two accounts with the same name shared one tab. The picker read the brand from the account's name. It now reads the host's `driver` field, and every account has its own tab, name and colour.

## What changed

- **Icons.** The driver decides the mark. The instance id and then the name are used only when the driver is missing.
- **Model picker.** One tab per account. When a provider has several accounts, a header names the open one ("Codex · work · b•••@gmail.com") with a pill for each. Favourites and search results carry the account's name.
- **Account pills.** Tapping a pill moves the selected model to that account when the account can run it. Otherwise it only shows that account's models.
- **Effort sheet and composer rail.** Both show the account's mark and name.
- **Settings > Providers.** Every account in use is listed with its mark, colour and masked address. Add, Edit and Remove cover Codex, Claude, Antigravity, Grok and Cursor.

## Decisions

- **Account changes stay on the computer for now.** `phone_policy.rs` refuses `set_provider_instance`, `delete_provider_instance` and the sign-in frames from phones. The policy is unchanged. The phone offers these actions only when the host's hello lists `provider_auth` and `provider_instances` and the pairing has `providers:manage`. No host sends either capability today. `provider_instances` is a new name chosen here.
- **Colours live on the phone.** The wire contract has no field for one. The order is the host's colour if it ever sends one, then the person's choice, then a saved default for added accounts. The PC has no preset colours, so the eight swatches are ours. The first is the PC picker's starting colour.
- **The model list keeps the host's order.** The first model decides what a new task starts on, so `providerOrder`, `providerAccountOrder` and `driverDefaultAccounts` move only the picker's tabs.
- **An edit never clears a config folder.** The host sends the names of config keys and never their values, so the phone sends only what the person typed.

## Hookup left for the owner of ThreadComposerBarView.swift

The rail in a thread reads the brand from the instance id, which covers ids such as `codex_work` and `codex-2`. For an id that names no brand, and for the exact colour, `railPhrase` needs two more arguments:

```swift
model: model, models: viewModel.availableModels
```
