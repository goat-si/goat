// An install this window started goes straight on to sign-in once the provider reports itself installed, on this machine
// or the one the Settings scope targets (owner 2026-12-07: install there from here, then sign in).
import { useState } from "react";
import type { ServerProviderEntry } from "./wire.ts";

/** `markStarted` before starting an install; `signInAfterInstall` counts up once that install succeeded and the provider
 * is installed but not signed in (AccountSection starts sign-in on each change). */
export function useSignInAfterInstall(e: ServerProviderEntry): { readonly signInAfterInstall: number; readonly markStarted: () => void } {
  const [startedFor, setStartedFor] = useState<string | null>(null);
  const [signInAfterInstall, setSignInAfterInstall] = useState(0);
  // The install props are the trigger, not markStarted itself: marking a start must not sign in an install that already
  // finished before the mark (the old effect only re-ran when those props changed).
  const installKey = JSON.stringify([e.instanceId, e.install?.phase ?? "", e.probe.installed, e.probe.auth.status, e.setup?.canAuthenticate ?? null]);
  const [seenInstallKey, setSeenInstallKey] = useState(installKey);
  if (seenInstallKey !== installKey) {
    setSeenInstallKey(installKey);
    if (startedFor === e.instanceId && e.install?.phase === "succeeded" && e.probe.installed) {
      setStartedFor(null);
      if (e.probe.auth.status !== "authenticated" && e.setup?.canAuthenticate !== false) setSignInAfterInstall((n) => n + 1);
    }
  }
  return { signInAfterInstall, markStarted: () => { setStartedFor(e.instanceId); } };
}
