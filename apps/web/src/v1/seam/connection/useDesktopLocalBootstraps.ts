// Seam (G20) for v1 apps/web/src/connection/useDesktopLocalBootstraps.ts @916b5ccc1b2:
// GOAT 2 uses a single local host; no desktop-local bootstrap pool exists.
export interface DesktopEnvironmentBootstrap {
  readonly id: string;
  readonly httpBaseUrl: string;
  readonly runningDistro?: string | null;
}

const NO_BOOTSTRAPS: ReadonlyArray<DesktopEnvironmentBootstrap> = [];

export function useDesktopLocalBootstraps(): ReadonlyArray<DesktopEnvironmentBootstrap> {
  return NO_BOOTSTRAPS;
}
