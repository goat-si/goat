// A desktop service can restart on the same port with a new token before hostSupervisor.ts notices.
// A 401/403 for the old token proves nothing about the account. Until the preload token settles,
// hide the owner's data and keep pending sends in window memory (ownerHandover.ts).
import { desktopHostEndpoint, subscribeDesktopHostEndpoint } from "./desktopHostEndpoint.ts";
import { confirmHostAccount, hostStorageScope, onAccountBoundary, suspectHostAccount } from "./hostIdentity.ts";

/** Longer than the app needs to notice (two looks 5 s apart, up to 2 s each, then the lookup). */
const NEW_TOKEN_WAIT_S = 20;

/** The refused token still waited on, or the last one whose refusal stood. */
let refused: { readonly url: string; readonly token: string; stands: boolean } | null = null;

const originOf = (url: string) => new URL(url).origin.replace(/^ws/, "http");

/** Treat a possible stale-token refusal as no answer. If the same desktop token outlasts the wait,
 * drop the owner and honor the next refusal. Outside desktop, refusals stand immediately. */
export function tokenMayBeOutdated(url: string, token: string): boolean {
  if (!token || typeof window === "undefined" || typeof window.goat2Host?.getHostEndpoint !== "function") return false;
  /** The app gives this token now, another one, or none while it looks for its host. */
  const given = (): "this" | "another" | "none" => {
    const now = desktopHostEndpoint();
    if (!now?.wsUrl || !now.token) return "none";
    return now.token === token && originOf(now.wsUrl) === originOf(url) ? "this" : "another";
  };
  if (given() !== "this") return true;
  // A token confirmed again since its refusal stood starts anew.
  if (refused?.token === token && refused.url === originOf(url) && !(refused.stands && hostStorageScope(true, url, token))) return !refused.stands;
  const entry = { url: originOf(url), token, stands: false };
  refused = entry;
  suspectHostAccount(url, token);
  const stops: Array<() => void> = [];
  let timer: ReturnType<typeof setTimeout> | undefined;
  const end = () => {
    clearTimeout(timer);
    for (const stop of stops) stop();
    if (refused === entry && !entry.stands) refused = null;
  };
  let waited = 0;
  // Second by second, so a computer that slept through the wait still gives the app its time after it wakes. Only time
  // with this very token counts. It goes on when the app lost its host for a moment and found the same token again.
  const wait = () => {
    waited += 1;
    if (waited < NEW_TOKEN_WAIT_S) { timer = setTimeout(wait, 1_000); return; }
    entry.stands = true;
    end();
    confirmHostAccount({ baseUrl: originOf(url), token }, null);
  };
  timer = setTimeout(wait, 1_000);
  stops.push(
    subscribeDesktopHostEndpoint(() => {
      clearTimeout(timer);
      const now = given();
      if (now === "another") end();
      else if (now === "this") timer = setTimeout(wait, 1_000);
    }),
    // The host confirmed an account for this very token meanwhile.
    onAccountBoundary(() => { if (hostStorageScope(true, url, token)) end(); }),
  );
  return true;
}
