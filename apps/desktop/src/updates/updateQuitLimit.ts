// The quit of an update nobody is watching has an end (#7237): a window or a helper that never closes would otherwise keep
// a half-closed app on the screen until the swap helper gives up, and the update would not install.

/** Longer than the host's own stop (hostReplacement.ts: 10 s) and the browser close (mainQuit.ts) together. */
export const UNATTENDED_QUIT_LIMIT_MS = 60_000;
/** How long the swap helper of an unattended update waits for the app and its host: the limit and the host's end after it. */
export const UNATTENDED_HELPER_WAIT_S = 180;

export interface UpdateQuitLimit {
  /** The app was asked to quit into this version. */
  arm(version: string): void;
  /** The app stays open, or it is about to exit by itself. */
  disarm(): void;
}

export function createUpdateQuitLimit(input: {
  readonly exitApp: () => void;
  readonly limitMs?: number;
  readonly log?: (line: string) => void;
}): UpdateQuitLimit {
  const limitMs = input.limitMs ?? UNATTENDED_QUIT_LIMIT_MS;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const disarm = () => { clearTimeout(timer); timer = undefined; };
  return {
    arm(version) {
      disarm();
      timer = setTimeout(() => {
        timer = undefined;
        input.log?.(`updates: the app did not quit for ${version} within ${Math.round(limitMs / 1000)} s; exiting now`);
        input.exitApp();
      }, limitMs);
      timer.unref?.();
    },
    disarm,
  };
}
