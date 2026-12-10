# Development and release states in the Update dialog

Base revision `def37a42ed3c1632db5c97104cb2d8b177e4a346`. The desktop updater provides the local app state. The fleet probe independently provides server and runtime availability. The same dialog serves the rail and settings.

[Decision Log]

- Purpose and intent — Show whether the user can take an update action as soon as the dialog opens. The reported development screen showed a disabled app, a red server error, two zero counters and a disabled install button for a working local checkout.
- Existing assets and constraints — Keep the GOAT 1 tab navigation, fleet item identities, per-tab selection, apply requests and the desktop updater's guarded restart entry point. An unavailable release feed can be expected on a local development host or a real configuration error elsewhere.
- Alternatives considered — Hiding every missing feed would obscure failures on release builds and remote machines. A separate development-only dialog would duplicate the runtime and machine management controls.
- Selected approach — A disabled Dev desktop with no installation failure gets a development-build summary. Group a server into that summary only for a local 0.0.0 server reporting the known missing-feed reason, with no target or apply progress. The other rows continue through the normal status and retry components.
- Rationale — The channel, server version and diagnostic identify the development case without inferring it from a zero update counter. A staged app takes priority over pending runtime updates until the user explicitly selects a tab.
- Behavior and tradeoffs — Tabs show counts only for updates. The submit footer appears when it has an action. The footer handles a prepared app restart when no fleet item is selected, while a separate row action remains available when the footer applies server updates. Automatic settings sit below the results, with Home-specific guidance only on a machine that follows a Home. A global check action is available in the header. Known HTTP errors retain their status code and expose the original diagnostic in a disclosure.

## Verification

The 13 focused update UI suites passed 110 tests, including the wire-shaped local Dev response, remote failures, local network failure, selecting another tab while a desktop update is ready, keyboard navigation, force confirmation, scoped apply and retries. React Compiler reported zero bailouts in all four changed components. Catalog coverage was complete across nine locales. The repository-wide hardcoded copy check also reported unrelated changes in the bot-face gallery.

Both web TypeScript projects passed. Independent Chromium checks observed the Korean development build state, a single guarded restart action, an HTTP 503 diagnostic expanded on demand, and a runtime apply request on a narrow viewport. The user’s development window continued to use the existing Vite server.
