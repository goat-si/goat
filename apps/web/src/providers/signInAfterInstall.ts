// An install this window started goes straight on to sign-in once the provider reports itself installed, on this machine
// or the one the Settings scope targets (owner 2026-12-07: install there from here, then sign in).
import { useEffect, useRef, useState } from "react";
import type { ServerProviderEntry } from "./wire.ts";

/** `markStarted` before starting an install; `signInAfterInstall` counts up once that install succeeded and the provider
 * is installed but not signed in (AccountSection starts sign-in on each change). */
export function useSignInAfterInstall(e: ServerProviderEntry): { readonly signInAfterInstall: number; readonly markStarted: () => void } {
  const startedFor = useRef<string | null>(null);
  const [signInAfterInstall, setSignInAfterInstall] = useState(0);
  useEffect(() => {
    if (startedFor.current !== e.instanceId || e.install?.phase !== "succeeded" || !e.probe.installed) return;
    startedFor.current = null;
    if (e.probe.auth.status !== "authenticated" && e.setup?.canAuthenticate !== false) setSignInAfterInstall((n) => n + 1);
  }, [e.instanceId, e.install?.phase, e.probe.installed, e.probe.auth.status, e.setup?.canAuthenticate]);
  return { signInAfterInstall, markStarted: () => { startedFor.current = e.instanceId; } };
}

