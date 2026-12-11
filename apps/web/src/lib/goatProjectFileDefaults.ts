// Seam (lane F) for v1 apps/web/src/lib/goatProjectFileDefaults.ts @916b5ccc1b2: v1 prefetches each listed project's
// checked-in .goat defaults when the project picker opens, so a chosen project opens with its workspace mode. GOAT 2
// has no project file reader yet (lane P5-P), so there is nothing to prefetch.
export function prefetchGoatProjectFiles(_projects: ReadonlyArray<unknown>): void {}
