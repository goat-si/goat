// P4-C entry split: modules the production entry chunk must never contain. Checked on the real bundle by
// vite-plugin-entry-isolation.ts (the build fails) and on the source import graph by src/test/entryIsolation.test.ts.
export const ENTRY_FORBIDDEN_MODULES: ReadonlyArray<RegExp> = [
  // The fake host and its demo world: loaded by host/HostProvider.tsx loadHostFromLocation only for ?fake= and the demo.
  /[\\/]src[\\/]host[\\/]demoHost\.ts$/,
  /[\\/]src[\\/]host[\\/]fakeHost\.ts$/,
  /[\\/]src[\\/]host[\\/]fake-host[\\/]/,
  /[\\/]src[\\/]host[\\/]demoWorld\.ts$/,
  /[\\/]src[\\/]host[\\/]fake(Providers|Artifacts|Memory|MemoryFixtures|Terminals|Projects|Search|Workspace|Refs|UploadXhr|WorktreeInventory|MemoryReview)\.ts$/,
  /[\\/]src[\\/]host[\\/]demo(FleetMachines|FleetUsage|PullRequests|ManyThreads|MeshLoad|OwnerLoad|PerfSubagents|PerfThreads|Presets)\.ts$/,
  // ?fake= verification scenes' UI state: main.tsx imports it only when ?fake= is set.
  /[\\/]src[\\/]scenes\.ts$/,
  // ?v1fixture CSS scoping fixture (e2e/v1fixture.spec.ts): main.tsx loads it through loadV1Fixture only for that address.
  /[\\/]src[\\/]fixture[\\/]/,
  // Deferred v1 surfaces (src/surfaces.ts deferredSurface).
  /[\\/]src[\\/]rightPanel[\\/]V1ThreadRightPanel\.tsx$/,
  /[\\/]src[\\/]fleet[\\/]FleetScreen\.tsx$/,
  /[\\/]src[\\/]inbox[\\/]InboxScreen\.tsx$/,
  /[\\/]src[\\/]GeneralSettingsScreen\.tsx$/,
  /[\\/]src[\\/]StorageSettingsScreen\.tsx$/,
  /[\\/]src[\\/](DiskUsageSection|WorktreeTableSection|WorktreeSettingsSection)\.tsx$/,
  // Perf-R6 (devlog 2026-12-12-perf-r6-web-bundle-lazy-split): on-demand surfaces behind deferredSurface.
  // Settings > Machines (v1Navigation takes its path from SettingsMode.tsx).
  /[\\/]src[\\/]settings[\\/]MachinesSettingsPage\.tsx$/,
  // The custom snooze dialog and its calendar (CustomSnoozeDialogHost.tsx keeps the request store).
  /[\\/]src[\\/]components[\\/]CustomSnoozeDialog\.tsx$/,
  /[\\/]src[\\/]components[\\/]ui[\\/]calendar\.tsx$/,
  /[\\/]node_modules[\\/]react-day-picker[\\/]/,
  // The open command palette's body (components/CommandPalette.tsx, preloaded when idle).
  /[\\/]src[\\/]palette[\\/]command-palette[\\/]OpenCommandPaletteDialog\.tsx$/,
  // First run welcome and the identity editor (onboarding/FirstRunIdentityGate.tsx).
  /[\\/]src[\\/]onboarding[\\/](WelcomePopup|OnboardingIdentity)\.tsx$/,
  // The bot inspector (app/Workspace.tsx), the Fleet Update modal and the Add a machine dialog.
  /[\\/]src[\\/]bot-home[\\/]BotInspector\.tsx$/,
  /[\\/]src[\\/]updates[\\/]UpdateEverythingDialog\.tsx$/,
  /[\\/]src[\\/]fleet[\\/]AddMachineDialog\.tsx$/,
  // The app-root browser host (surfaces.ts lazy); preview cards find hosted tabs through browser/hostedBrowserTabs.ts.
  /[\\/]src[\\/]browser[\\/]Goat2BrowserHost\.tsx$/,
];
