// The view of a thread a link opened that this app does not hold (#5910): never the new-thread composer, which would
// let the person type into a thread they did not choose. The host is asked where the thread is (locate_thread): on
// another machine it opens there, here its card is on the way (the card replaces this view; past LOCAL_CARD_WAIT_MS
// it reads as missing), nowhere it says the thread is not found, and a lookup that failed or could not reach every
// machine says so (as RemoteThreadPending does). Either way the person leaves with an explicit action.
import { Suspense, use } from "react";
import type { ThreadLocation } from "@goat2/contracts-rs";
import { useClient, useHostSelector } from "../../host/HostProvider.tsx";
import { threadKey } from "../../host/threadIdentity.ts";
import { useWebLocale, webT } from "../../i18n/index.ts";
import { Button } from "../../providers/ui.tsx";

const LOCAL_CARD_WAIT_MS = 10_000;

type Answer = "missing" | "failed" | "moved";
type Locator = { readonly locateThread: (threadId: string) => Promise<{ ok: true; value: ThreadLocation } | { ok: false }> };

/** One lookup per client and thread id while its view shows (a lookup outlives renders, so no effect runs it). */
const lookups = new WeakMap<object, Map<string, Promise<Answer>>>();
/** Where each view whose lookup is still out opens a thread found on another machine: the latest handler it rendered with.
 * An answered lookup needs none, and a kept handler would hold everything its render closed over. */
const redirects = new Map<string, (key: string) => void>();
const answered = new WeakSet<Promise<Answer>>();

function locate(client: Locator, threadId: string): Promise<Answer> {
  let byId = lookups.get(client);
  if (!byId) { byId = new Map(); lookups.set(client, byId); }
  const known = byId.get(threadId);
  if (known) return known;
  const asked: Promise<Answer> = client.locateThread(threadId).then(async (result): Promise<Answer> => {
    if (!result.ok) return "failed";
    const location = result.value;
    if (location.outcome === "remote" && location.machine) {
      redirects.get(threadId)?.(threadKey(threadId, location.machine));
      return "moved";
    }
    if (location.outcome === "local") {
      await new Promise((resolve) => setTimeout(resolve, LOCAL_CARD_WAIT_MS));
      return "missing";
    }
    const partial = (location.unreachable?.length ?? 0) > 0 || (location.unreachableOmitted ?? 0) > 0;
    return location.outcome === "not_found" && !partial ? "missing" : "failed";
  }, (): Answer => "failed").finally(() => {
    answered.add(asked);
    redirects.delete(threadId);
  });
  byId.set(threadId, asked);
  return asked;
}

function Searching() {
  const locale = useWebLocale();
  return <div data-thread-not-found-pending="" role="status" style={{ alignItems: "center", color: "var(--goat2-faint)", display: "flex", flex: 1, fontSize: 12, justifyContent: "center", minHeight: 0 }}>{webT("thread.notFound.searching", undefined, locale)}</div>;
}

function Located({ lookup, onNewThread }: { lookup: Promise<Answer>; onNewThread: () => void }) {
  const answer = use(lookup);
  const locale = useWebLocale();
  if (answer === "moved") return <Searching />;
  const failed = answer === "failed";
  const canGoBack = typeof window !== "undefined" && window.history.length > 1;
  return (
    <div data-thread-not-found={answer} role="alert" style={{ alignItems: "center", display: "flex", flex: 1, flexDirection: "column", gap: 8, justifyContent: "center", minHeight: 0, padding: 24, textAlign: "center" }}>
      <div style={{ color: "var(--goat2-ink)", fontSize: 14, fontWeight: 600 }}>{webT(failed ? "thread.notFound.failedTitle" : "thread.notFound.title", undefined, locale)}</div>
      <div style={{ color: "var(--goat2-muted)", fontSize: 12, lineHeight: "17px", maxWidth: 420 }}>{webT(failed ? "thread.notFound.failedBody" : "thread.notFound.body", undefined, locale)}</div>
      <div style={{ display: "flex", gap: 8, marginTop: 4 }}>
        {canGoBack ? <Button onClick={() => window.history.back()}>{webT("thread.notFound.back", undefined, locale)}</Button> : null}
        <Button primary onClick={onNewThread}>{webT("thread.notFound.newThread", undefined, locale)}</Button>
      </div>
    </div>
  );
}

export function ThreadNotFound({ threadId, onRedirect, onNewThread }: { threadId: string; onRedirect: (key: string) => void; onNewThread: () => void }) {
  const client = useClient() as unknown as Locator;
  // Asked once the host answers: a lookup sent while disconnected would only fail.
  const connected = useHostSelector((s) => s.connection === "open", Object.is);
  const known = lookups.get(client)?.get(threadId);
  if (known === undefined || !answered.has(known)) redirects.set(threadId, onRedirect);
  // Leaving through Start a new thread forgets the answer, so the same link opened later asks again.
  const startNew = () => { lookups.get(client)?.delete(threadId); redirects.delete(threadId); onNewThread(); };
  if (!connected) return <Searching />;
  return (
    <Suspense fallback={<Searching />}>
      <Located lookup={locate(client, threadId)} onNewThread={startNew} />
    </Suspense>
  );
}
