# iOS machine provider sign-in

- Base: `0b8b5f4f68`; RN reference: `262794c8b540`, `apps/mobile/src/features/settings/SettingsEnvironmentDetailRouteScreen.tsx:400,491-504,561-571`.
- Machine detail shows the sibling account sign-in action only for fresh provider data, enabled non-ready providers and an available accounts route. It adds the machine to shared Settings scope before navigating without parameters.
- Preview keeps separate state for `studio` and `mac-studio`; live presentation fields remain unavailable and therefore hidden.

## Focused checks

The first test commit failed to compile because the detail factory was missing. On the worker implementation at `ef2d217498` the standalone stack had no action, and loading the accounts route in the full Preview scope returned a partial list and an error. Two tests failed with three issues. The review also identified stale provider status and the standalone route check.

The detail page now subscribes to the selected computer's provider updates and rechecks availability on tap. Standalone Settings uses its own capability gate. Each Preview machine has separate state, with a sibling provider on mac-studio and two read-only peers. The original studio fixture remains separate.

In apps/mobile-ios, `swift test -j 4 -Xswiftc -warnings-as-errors --filter 'SettingsMachine|SettingsProviderAccounts|SettingsProviderAuth|SettingsRouteRegistrationCutover|SettingsProviderRefreshOptions'` passed 41 Swift tests and one XCTest. One UIKit snapshot skipped. The tests use the registered detail and accounts routes, verify selected machines and no params, and cover missing, stale, disabled, ready and disconnected cases.

NOT RUN: simulator, live sign-in, full suites or CI. For integrated QA, exclude mac-studio from scope, open its detail under Paired hosts, then Open Codex account sign-in. Confirm the filter includes that machine without dropping others. Live use requires provider accounts capability, streams, configuration freshness, provider status and authSourceInstanceId.
