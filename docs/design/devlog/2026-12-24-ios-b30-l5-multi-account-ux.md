# iOS: several accounts of one provider

Status: done, ready for integration. Base `90432ec904`, last code commit `9be8171f01`.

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

## Checks

- **Red on the base** (`90432ec904`, Mac Studio, Swift 6.4.4): two Codex accounts gave 2 tabs where 3 are expected, and an account named "work" resolved to the generic mark.
- **Baseline:** build with 0 warnings, 6,531 XCTest and 878 Swift Testing tests without a failure. Three tests in `Build26NewTaskListInboxTests` hang on macOS because a synthetic click waits for its mouse-up: `testALinkInADecisionOpensItsThread`, `testALinkInAQuestionOpensItsThread` and `testALinkInThePastDecisionsOpensItsThreadAndTheRowOpensItsOwn`.
- **Review round 1** (Opus 5.6, high, on `8d92437f8f`): 0 P0, 0 P1, 4 P2, 6 P3. All are fixed except the fallback sheet in `ThreadDetailView.swift`, described below. New tasks now skip paused accounts; starting on the provider's chosen default account is not done.
- **Review round 2** (Opus 5.6, high, on `f64581c8cb`): 0 P0, 0 P1, 2 P2, 6 P3. Fixed afterwards, except one P3: when the connection drops while an account is being added and the form is rebuilt, adding the same name again can create a second account. No reviewer has read these last fixes.
- **Full run on `9be8171f01`** (Mac Studio): build with 0 errors and 0 warnings; 6,541 XCTest tests with 0 failures, 90 of them skipped at run time because they need UIKit, a Simulator or an opt-in setting; 904 Swift Testing tests passed; iOS Simulator compile (scheme `GoatMobileiOS`) with 0 errors and 0 warnings; `check-native-mobile-ratchets.ts --ios` and `check-discipline.ts` with 0 findings.
- NOT RUN: the three hanging tests listed under Baseline.
- NOT RUN: the app on an iOS Simulator or device. The pictures were rendered on macOS from `f64581c8cb`, before the last fixes.

## Hookups left for the owner of ThreadComposerBarView.swift

The rail in a thread reads the brand from the instance id, which covers ids such as `codex_work` and `codex-2`. For an id that names no brand, and for the exact colour, `railPhrase` needs two more arguments:

```swift
model: model, models: viewModel.availableModels
```

A second one-line change belongs in `ThreadDetailView.swift` (same owner). Its fallback picker sheet should also pass `onModelPick: { viewModel.pickedModel($0) }`, so that going back to the running account cancels a waiting switch. The routed picker already does.

## Strings to add to Localizable.xcstrings

This lane does not touch the catalog. The strings below go through `ProviderAccountL10n`, which looks them up like any other source text and shows Korean or English until they exist. `testEverySourceTextInTheCodeHasACatalogEntry` does not read that helper, so it will not report them as missing.

| Key | Korean |
|---|---|
| `source:Provider accounts can only be changed from GOAT on desktop.` | 공급자 계정은 데스크톱의 GOAT에서만 변경할 수 있습니다. |
| `source:An account with this name already exists. Choose another name.` | 같은 이름의 계정이 이미 있습니다. 다른 이름을 선택하세요. |
| `source:The built-in account cannot be removed.` | 기본 계정은 제거할 수 없습니다. |
| `source:Account name` | 계정 이름 |
| `source:Claude config folder` | Claude 설정 폴더 |
| `source:A folder is set on the computer. Leave this empty to keep it.` | 컴퓨터에 폴더가 설정되어 있습니다. 비워 두면 그대로 유지됩니다. |
| `source:Edit account` | 계정 편집 |
| `source:Remove account` | 계정 제거 |
| `source:GOAT removes this account and the sign-in it keeps for it on the computer. A config folder you set yourself stays.` | 컴퓨터에서 이 계정과 GOAT가 보관한 로그인 정보를 제거합니다. 직접 지정한 설정 폴더는 그대로 남습니다. |
| `source:Provider` | 공급자 |
| `source:Name, e.g. Work` | 이름 (예: 회사) |
| `source:Config folder (optional), e.g. ~/.claude-work` | 설정 폴더 (선택, 예: ~/.claude-work) |
| `source:Next, sign in to the new account.` | 다음 단계에서 새 계정에 로그인합니다. |
| `source:Add` | 추가 |
| `source:Add another account` | 다른 계정 추가 |
| `source:Each account has its own sign-in and limits.` | 계정마다 로그인과 한도가 따로 있습니다. |
| `source:Could not update the account.` | 계정을 변경하지 못했습니다. |
| `source:Enter a name for this account.` | 계정 이름을 입력하세요. |
| `source:Could not add the account.` | 계정을 추가하지 못했습니다. |
| `source:Account color` | 계정 색상 |
| `source:Custom color` | 직접 선택 |
| `source:Use the default color` | 기본 색상 사용 |
| `source:Change color` | 색상 변경 |
| `source:Could not change the color.` | 색상을 변경하지 못했습니다. |
| `source:You can see and refresh the accounts on %1$@ here. Add, remove or sign in to accounts in GOAT on that computer.` | 여기에서 %1$@의 계정을 보고 새로고침할 수 있습니다. 계정 추가, 제거, 로그인은 그 컴퓨터의 GOAT에서 진행하세요. |
| `source:Use account %1$@` | %1$@ 계정 사용 |
| `source:%1$@ is paused on the computer` | 컴퓨터에서 %1$@ 계정이 일시 중지되었습니다 |
