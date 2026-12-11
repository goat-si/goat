// Whether the Android push channels exist yet. Android 13+ shows the POST_NOTIFICATIONS prompt only once a channel
// exists, so every prompt (push registration, the first prompt, Settings) and every token read waits for the
// notification hook's first channel setup (notificationNavigation.ts). Kept apart from the push registrar so screens
// can wait on it without loading the native push stack.
import { Platform } from "react-native";

let firstChannelsSetup: ((ok: Promise<boolean>) => void) | undefined;
let pushChannelsReady: Promise<boolean> =
  Platform.OS === "android" ? new Promise<boolean>((resolve) => (firstChannelsSetup = resolve)) : Promise.resolve(true);

/** The notification hook's channel setup (true when both channels exist). */
export function notePushChannelsReady(ready: Promise<boolean>): void {
  const settled = ready.then(
    (ok) => ok,
    () => false,
  );
  if (firstChannelsSetup !== undefined) {
    firstChannelsSetup(settled);
    firstChannelsSetup = undefined;
  } else {
    pushChannelsReady = settled;
  }
}

/** Whether the push channels exist, waiting at most ms (bounded so a hook that never mounts cannot hold a caller). */
export function pushChannelsReadyWithin(ms: number): Promise<boolean> {
  return new Promise<boolean>((resolve) => {
    const timer = setTimeout(() => resolve(false), ms);
    void pushChannelsReady.then((ok) => {
      clearTimeout(timer);
      resolve(ok);
    });
  });
}
