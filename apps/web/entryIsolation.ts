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
  /[\\/]v1[\\/]seam[\\/]fixture[\\/]/,
  // Deferred v1 surfaces (v1/seam/goat2/surfaces.ts deferredSurface).
  /[\\/]v1[\\/]seam[\\/]goat2[\\/]rightPanel[\\/]V1ThreadRightPanel\.tsx$/,
  /[\\/]v1[\\/]seam[\\/]goat2[\\/]fleet[\\/]FleetScreen\.tsx$/,
  /[\\/]v1[\\/]seam[\\/]goat2[\\/]inbox[\\/]InboxScreen\.tsx$/,
  /[\\/]v1[\\/]seam[\\/]goat2[\\/]GeneralSettingsScreen\.tsx$/,
  /[\\/]v1[\\/]seam[\\/]goat2[\\/]StorageSettingsScreen\.tsx$/,
  /[\\/]v1[\\/]seam[\\/]goat2[\\/](DiskUsageSection|WorktreeTableSection|WorktreeSettingsSection)\.tsx$/,
];
