// The view of a thread a link opened that this app does not hold (#5910): never the new-thread composer, which would
// let the person type into a thread they did not choose. The host is asked where the thread is (locate_thread): on
// another machine it opens there, here its card is on the way (the card replaces this view; past LOCAL_CARD_WAIT_MS
// it reads as missing), nowhere it says the thread is not found, and a lookup that failed or could not reach every
// machine says so (as RemoteThreadPending does). Either way the person leaves with an explicit action.
// A thread that was open and went away while the person was in it (deleted on another device) ends here too, with the
// message they had not sent: to copy, or to go on with in a new thread. Its images and files do not go along, and it says so.
import { Suspense, use, useSyncExternalStore } from "react";
import type { ThreadLocation } from "@goat2/contracts-rs";
import { composerDraftKeyForThread, useComposerDraft } from "../../composer/composerDraftStore.ts";
import { composerAttachmentDraftKey, readComposerAttachmentDraft, subscribeComposerAttachmentDrafts } from "../../composerAttachmentDrafts.ts";
import { unwrapLargePasteIntoText } from "../../composer/largePaste.ts";
import { useCopyToClipboard } from "../../hooks/useCopyToClipboard";
import { useClient, useHostSelector } from "../../host/HostProvider.tsx";
import { hostDraftScope } from "../../host/hostIdentity.ts";
import { threadKey, threadKeyParts } from "../../host/threadIdentity.ts";
import { useWebLocale, webT } from "../../i18n/index.ts";
import { Button } from "../../providers/ui.tsx";
import { textDirection } from "@goat2/client/text-direction";

const LOCAL_CARD_WAIT_MS = 10_000;

/** `not_here`: this machine does not have it, and not every other machine answered. */
type Answer = "missing" | "not_here" | "failed" | "moved";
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
  const asked: Promise<Answer> = client.locateThread(threadKeyParts(threadId)?.threadId ?? threadId).then(async (result): Promise<Answer> => {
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
    return location.outcome !== "not_found" ? "failed" : partial ? "not_here" : "missing";
  }, (): Answer => "failed").finally(() => {
    answered.add(asked);
    redirects.delete(threadId);
  });
  byId.set(threadId, asked);
  return asked;
}

/** The message still waiting in the thread's composer, its pasted texts written out. */
function useUnsentText(threadId: string): string {
  const { text, largePastes } = useComposerDraft(composerDraftKeyForThread(threadId));
  return largePastes.reduce((all, chip) => {
    const joined = unwrapLargePasteIntoText(all, chip);
    return joined.ok ? joined.text : all + "\n\n" + chip.text;
  }, text).trim();
}

/** How many images and files wait in the thread's composer. A pasted text is one of them too, but goes along as text. */
function useStagedFiles(threadId: string): number {
  const client = useClient();
  const remote = threadKeyParts(threadId);
  const key = composerAttachmentDraftKey(null, remote?.threadId ?? threadId, remote?.nodeId ?? null, hostDraftScope(client));
  const read = () => readComposerAttachmentDraft(client, key);
  return useSyncExternalStore(subscribeComposerAttachmentDrafts, read, read).filter((entry) => entry.pasteChipId === undefined).length;
}

/** The composer the person wrote in went away with the focus: it goes on here, before workspaceFocus.ts gives it to the
 * whole conversation area. Focus that is anywhere else stays where it is. */
function takeLostFocus(element: HTMLElement | null) {
  if (!element) return;
  const active = document.activeElement;
  if (active === null || active === document.body || (active !== element && active.matches("[data-workspace-area]") && active.contains(element)))
    element.focus({ preventScroll: true });
}

function UnsentText({ unsent }: { unsent: string }) {
  const locale = useWebLocale();
  if (unsent === "") return null;
  return (
    <div style={{ boxSizing: "border-box", display: "flex", flexDirection: "column", gap: 6, marginTop: 8, maxWidth: 560, textAlign: "start", width: "100%" }}>
      <div style={{ color: "var(--goat2-muted)", fontSize: 12, lineHeight: "17px" }}>{webT("thread.deleted.unsent", undefined, locale)}</div>
      <div data-thread-unsent-text="" tabIndex={0} dir={textDirection(unsent)} style={{ backgroundColor: "var(--surface-code-well)", borderRadius: "var(--radius-control)", color: "var(--goat2-ink)", fontSize: 14, lineHeight: "20px", maxHeight: "40dvh", overflowWrap: "anywhere", overflowY: "auto", padding: "10px 12px", userSelect: "text", whiteSpace: "pre-wrap" }}>{unsent}</div>
    </div>
  );
}

function Searching({ wasOpen, unsent }: { wasOpen: boolean; unsent: string }) {
  const locale = useWebLocale();
  return (
    <div data-thread-not-found-pending="" style={{ alignItems: "center", display: "flex", flex: 1, flexDirection: "column", justifyContent: "center", minHeight: 0, padding: 24 }}>
      <div ref={wasOpen ? takeLostFocus : undefined} tabIndex={-1} role="status" style={{ color: "var(--goat2-faint)", fontSize: 12, outline: "none" }}>{webT("thread.notFound.searching", undefined, locale)}</div>
      <UnsentText unsent={unsent} />
    </div>
  );
}

function Located({ lookup, wasOpen, wasHere, unsent, files, onNewThread }: { lookup: Promise<Answer>; wasOpen: boolean; wasHere: boolean; unsent: string; files: number; onNewThread: () => void }) {
  const answer = use(lookup);
  const locale = useWebLocale();
  const { copyToClipboard, isCopied } = useCopyToClipboard({ target: "text" });
  if (answer === "moved") return <Searching wasOpen={wasOpen} unsent={unsent} />;
  // A thread this machine held until now needs no other machine's word to be deleted.
  const deleted = wasOpen && (answer === "missing" || (wasHere && answer === "not_here"));
  const failed = !deleted && answer !== "missing";
  const canGoBack = typeof window !== "undefined" && window.history.length > 1;
  return (
    <div data-thread-not-found={failed ? "failed" : "missing"} role="alert" style={{ alignItems: "center", display: "flex", flex: 1, flexDirection: "column", gap: 8, justifyContent: "center", minHeight: 0, padding: 24, textAlign: "center" }}>
      <h2 ref={wasOpen ? takeLostFocus : undefined} tabIndex={-1} style={{ color: "var(--goat2-ink)", fontSize: 14, fontWeight: 600, margin: 0, outline: "none" }}>{webT(failed ? "thread.notFound.failedTitle" : deleted ? "thread.deleted.title" : "thread.notFound.title", undefined, locale)}</h2>
      <div style={{ color: "var(--goat2-muted)", fontSize: 12, lineHeight: "17px", maxWidth: 420 }}>{webT(failed ? "thread.notFound.failedBody" : deleted ? "thread.deleted.body" : "thread.notFound.body", undefined, locale)}</div>
      <UnsentText unsent={unsent} />
      {files > 0 ? <div data-thread-files-stay="" style={{ color: "var(--goat2-ink)", fontSize: 12, lineHeight: "17px", maxWidth: 420 }}>{webT(files === 1 ? "thread.deleted.filesStayOne" : "thread.deleted.filesStayOther", { count: files }, locale)}</div> : null}
      <div style={{ display: "flex", flexWrap: "wrap", gap: 8, justifyContent: "center", marginTop: 4 }}>
        {canGoBack ? <Button onClick={() => window.history.back()}>{webT("thread.notFound.back", undefined, locale)}</Button> : null}
        {unsent !== "" ? <Button onClick={() => copyToClipboard(unsent)}>{webT(isCopied ? "thread.deleted.copied" : "thread.deleted.copy", undefined, locale)}</Button> : null}
        <Button primary onClick={onNewThread}>{webT(unsent !== "" ? "thread.deleted.continue" : "thread.notFound.newThread", undefined, locale)}</Button>
      </div>
    </div>
  );
}

export function ThreadNotFound({ threadId, wasOpen = false, onRedirect, onNewThread }: {
  threadId: string;
  /** The person had it open: when the host no longer has it, it was deleted. */
  wasOpen?: boolean;
  onRedirect: (key: string) => void;
  /** `unsent`: the message to go on with in the new thread, empty when there is none. */
  onNewThread: (unsent: string) => void;
}) {
  const client = useClient() as unknown as Locator;
  // Asked once the host answers: a lookup sent while disconnected would only fail.
  const connected = useHostSelector((s) => s.connection === "open", Object.is);
  const unsent = useUnsentText(threadId);
  const files = useStagedFiles(threadId);
  const known = lookups.get(client)?.get(threadId);
  if (known === undefined || !answered.has(known)) redirects.set(threadId, onRedirect);
  // Leaving through Start a new thread forgets the answer, so the same link opened later asks again.
  const startNew = () => { lookups.get(client)?.delete(threadId); redirects.delete(threadId); onNewThread(unsent); };
  if (!connected && (known === undefined || !answered.has(known))) return <Searching wasOpen={wasOpen} unsent={unsent} />;
  return (
    <Suspense fallback={<Searching wasOpen={wasOpen} unsent={unsent} />}>
      <Located lookup={locate(client, threadId)} wasOpen={wasOpen} wasHere={threadKeyParts(threadId) === null} unsent={unsent} files={files} onNewThread={startNew} />
    </Suspense>
  );
}
