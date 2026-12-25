// The hosted workspace's session (Pen transport, Noise and key crypto) as chunks of their own (#7115): only a hosted
// browser origin loads them, before it mounts; the desktop and a ?host= page never do.

/** Waits between tries. The sign-in code has already left the address, so one dropped request must not lose it. */
const RETRY_DELAYS_MS = [250, 1_000];

export async function importWithRetry<T>(load: () => Promise<T>, delays: ReadonlyArray<number> = RETRY_DELAYS_MS): Promise<T> {
  for (const delay of delays) {
    try {
      return await load();
    } catch {
      await new Promise((resolve) => setTimeout(resolve, delay));
    }
  }
  return load();
}

export const loadHostedSessionClient = () => importWithRetry(() => import("./hostedSessionClient.ts"));
export const loadHostedKeyCrypto = () => importWithRetry(() => import("@goat2/pen-protocol/client/crypto"));
