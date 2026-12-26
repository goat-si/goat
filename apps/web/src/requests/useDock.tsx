// The needs-you dock in GOAT 2's composers (docs/structure/70): wraps surfaces.ts useV1RequestDock with the host client.
// The drawer and v1's primary actions render inside a V1Boundary (display: contents), so v1's CSS applies only to them.
import { useEffect, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { V1Boundary, useV1RequestDock, type ThreadComputerUseDockState } from "../surfaces.ts";
import { deriveThreadCached, useClient, useHostSelector } from "../host/HostProvider.tsx";
import type { RequestOpened, TurnItem } from "../host/wire.ts";
import { webT, type WebLocale } from "../i18n/index.ts";
import { dockRequests } from "../dock/requests.ts";
import { LoadWholeRequestContext } from "./ApprovalIncompleteNote.tsx";
import { classifyChatApproval } from "./chatApproval.ts";
import { CodeCellApprovalContext } from "./CodeCellApprovalContext.tsx";
import { useWholeRequest } from "./useWholeRequest.ts";
import type { MachineRef } from "@goat2/contracts-rs";
import { newId } from "../host/client.ts";
import { dockKeys, useDockLoading } from "../dock/keptDocks.ts";
import { useHostConnectionEpoch } from "../host/useHostConnectionEpoch.ts";
import { threadKey, threadKeyParts } from "../host/threadIdentity.ts";

export interface ComposerDock {
  readonly active: "approval" | "question" | null;
  readonly activeRequestId: string | null;
  readonly drawer: ReactNode;
  /** Names a request that arrived while another was open (pendingList); always mounted, outside the drawer. */
  readonly arrival: ReactNode;
  readonly primary: ReactNode;
  readonly placeholder: string | null;
  readonly inputDisabled: boolean;
  /** The kept dock is still being read back: the field may hold an answer, so nothing of it may be sent or run. */
  readonly loading: boolean;
  readonly error: string | null;
  /** An open request's waiting item is in an older page: its card can only be dismissed until that page is here. */
  readonly missingItems: boolean;
  /** The card shows all of this approval's text, so a typed "yes" may approve it. */
  readonly showsWhole: (requestId: string) => boolean;
  /** Active Computer Use dock status derived from open permission / pause / approval requests. */
  readonly cuaState: ThreadComputerUseDockState;
  /** Resolves an active "Paused, you used the screen" prompt with accept (when one is open). */
  readonly resumeComputerUsePause?: () => void;
  /** The composer's onChange: while a question is active the text is its answer. */
  readonly onInput: (text: string) => void;
  /**
   * Send from the composer: the dock answers first; true when the draft (or text, a message from elsewhere such as the
   * side chat's Send to main thread) should still go out as a message. A typed "yes" never declines an approval: it stays in
   * the box, with a hint. `takesYes`: the composer tried it as an answer already (chatApproval.ts), and it is a message now.
   */
  readonly beforeSend: (text?: string, takesYes?: boolean) => Promise<boolean>;
}

export function useComposerDock(input: {
  threadId: string | null;
  machine?: MachineRef;
  /** Where typed answers are kept across a remount when the thread's machine is not passed for routing (P1-04.1). */
  draftScope?: string | null;
  /** The composer draft store key of the person's message, whose quote stays with it. */
  messageDraftKey?: string | null;
  openRequests: ReadonlyArray<RequestOpened>;
  requestItems: Readonly<Record<string, TurnItem>>;
  /** The thread has lines before the loaded ones (a request's item may be there). */
  hasOlder: boolean;
  draft: string;
  setDraft: (text: string) => void;
  /** The composer holds a queued message being edited: the dock leaves the text alone. */
  suspended?: boolean;
  /** Display name of the bot requesting computer use (defaults to "GOAT"). */
  botName?: string;
  /** Opens Settings > Computer use from a permission-needed dock card. */
  onOpenComputerUseSettings?: () => void;
  /** Optional locale override for Computer Use dock copy. */
  locale?: WebLocale;
  /** List every open request in place of the pager (bot chat). */
  pendingList?: boolean;
  /** Optional handler to implement a proposed plan in a new thread (defaults to forking the active thread). */
  onImplementPlanInNewThread?: () => void;
}): ComposerDock {
  const client = useClient();
  const uncertainAnswer = useRef<{ body: string; key: string; requestId: string } | null>(null);
  const epoch = useHostConnectionEpoch(client);
  const key = input.threadId ? threadKey(input.threadId, input.machine) : null;
  const ready = useHostSelector((s) => key !== null && s.state.threads[key]?.caughtUp === true, Object.is);
  const live = epoch >= 0 && ready;
  const { threadId, hasOlder, onImplementPlanInNewThread } = input;
  // The host takes a typed answer to a durable decision (host_status decisionFreeText); read again on each status.
  const decisionFreeText = useSyncExternalStore(
    (onChange: () => void) => client.watchHostStatus(() => onChange()),
    () => client.decisionFreeText() === true,
  );
  // A verified desktop owner's answers go with the drafts through a host restart and an app quit; others end with the client.
  const kept = threadId === null ? null : dockKeys(client, [input.machine?.nodeId, input.draftScope ?? threadId]);
  const loading = useDockLoading(kept?.draftKey);
  const { requestItems, load } = useWholeRequest({ client, threadId, machine: input.machine, scope: key, openRequests: input.openRequests, requestItems: input.requestItems });
  const dock = useV1RequestDock({
    threadId,
    ...(input.machine ? { machine: input.machine } : {}),
    // A remote thread's id can repeat on another machine: its typed answers are kept under both (node id, stable).
    draftScope: kept?.key ?? null,
    keptDraftKey: kept?.draftKey ?? null,
    messageDraftKey: input.messageDraftKey ?? null,
    openRequests: live ? input.openRequests : [],
    requestItems: live ? requestItems : {},
    draft: input.draft,
    setDraft: input.setDraft,
    disabled: !live,
    suspended: input.suspended === true,
    decisionFreeText,
    ...(input.botName !== undefined ? { botName: input.botName } : {}),
    ...(input.onOpenComputerUseSettings !== undefined
      ? { onOpenComputerUseSettings: input.onOpenComputerUseSettings }
      : {}),
    ...(input.locale !== undefined ? { locale: input.locale } : {}),
    ...(input.pendingList ? { pendingList: true } : {}),
    ...(onImplementPlanInNewThread ? { onImplementPlanInNewThread } : {}),
    renderCodeCellApproval: (meta) => <CodeCellApprovalContext threadId={input.threadId} meta={meta} />,
    resolve: async (body) => {
      if (!threadId) return webT("dock.error.noHostThread");
      const snapshot = client.getSnapshot();
      if (!live || snapshot.accessRefused || snapshot.connection !== "open" || snapshot.disconnectCount !== epoch ||
          !snapshot.state.threads[threadKey(threadId, input.machine)]?.caughtUp ||
          !deriveThreadCached(snapshot.state.threads[threadKey(threadId, input.machine)]).openRequests.some((r) => r.requestId === body.requestId)) return webT("inbox.error.notConnected");
      const command = { type: "resolve_request" as const, threadId, ...body, ...(input.machine ? { machine: input.machine } : {}) };
      // An uncertain answer whose request is no longer open has settled one way or the other: forget its key.
      if (uncertainAnswer.current && !input.openRequests.some((request) => request.requestId === uncertainAnswer.current?.requestId)) uncertainAnswer.current = null;
      const fingerprint = input.machine ? JSON.stringify(command) : null;
      if (fingerprint && uncertainAnswer.current && uncertainAnswer.current.body !== fingerprint) return webT("appError.previousAnswerPending");
      const key = fingerprint ? (uncertainAnswer.current?.body === fingerprint ? uncertainAnswer.current.key : newId()) : undefined;
      const r = await client.command(command, key);
      if (fingerprint && key) uncertainAnswer.current = !r.ok && r.error?.code === "unknown_outcome" ? { body: fingerprint, key, requestId: body.requestId } : null;
      const remote = input.machine ?? (threadId ? client.getSnapshot().state.cards[threadId]?.machine : undefined);
      if (!r.ok && r.error?.reason === "remote_outdated" && (remote || threadKeyParts(threadId))) {
        return webT("inbox.updateRemote", { machine: remote?.name || remote?.nodeId || threadKeyParts(threadId)?.nodeId || "" }, input.locale);
      }
      return r.ok ? null : (r.error?.message ?? webT("dock.error.hostRefused"));
    },
  });
  // A request's waiting item may sit in an older page: load pages until it is here (the dock fails closed meanwhile).
  // ratchet-allow react-effect-hooks -- Loads older thread pages while an open request's waiting item is not yet in memory.
  useEffect(() => {
    if (dock.missingItems && hasOlder && key) client.readOlder(key); // the store key: a remote thread's bare id finds nothing
  }, [dock.missingItems, hasOlder, key, client, input.requestItems]);
  const showsWhole = (requestId: string) => dockRequests(input.openRequests, requestItems).approvals.some((approval) => approval.requestId === requestId && !approval.incomplete);
  const isIncomplete = (requestId: string) => dockRequests(input.openRequests, requestItems).approvals.some((approval) => approval.requestId === requestId && approval.incomplete !== undefined);
  // The hint for a typed "yes", until the person writes on or the request is another one.
  const [yesHint, setYesHint] = useState<{ readonly requestId: string; readonly message: string } | null>(null);
  const beforeSend = async (text?: string, takesYes = false): Promise<boolean> => {
    if (loading) return false;
    if (!dock.active) return true;
    const requestId = dock.activeRequestId;
    if (dock.active === "approval" && requestId !== null && classifyChatApproval(text ?? input.draft) === "accept") {
      const incomplete = isIncomplete(requestId);
      if (incomplete || !takesYes) {
        setYesHint({ requestId, message: webT(incomplete ? "dock.approval.incomplete" : "dock.approval.useButton", undefined, input.locale) });
        return false;
      }
    }
    return dock.submit(text);
  };
  const wrap = (node: ReactNode) => (node ? <V1Boundary style={{ display: "contents" }}>{node}</V1Boundary> : null);
  // The drawer fills the composer frame (board 2TLS-3), so v1's attachment inset is 0 (seam dock.css drops its tuck).
  const drawer = dock.drawer ? (
    <V1Boundary data-goat2-dock="" style={{ display: "contents", ["--chat-composer-drawer-inset" as string]: "0px" }}><LoadWholeRequestContext value={load}>{dock.drawer}</LoadWholeRequestContext></V1Boundary>
  ) : null;
  return {
    active: dock.active,
    activeRequestId: dock.activeRequestId,
    drawer,
    arrival: dock.arrival,
    primary: wrap(dock.primary),
    placeholder: dock.placeholder,
    inputDisabled: dock.inputDisabled,
    loading,
    error: dock.error ?? (yesHint !== null && yesHint.requestId === dock.activeRequestId ? yesHint.message : null),
    missingItems: dock.missingItems,
    showsWhole,
    cuaState: dock.cuaState,
    ...(dock.resumeComputerUsePause ? { resumeComputerUsePause: dock.resumeComputerUsePause } : {}),
    onInput: (text) => { if (yesHint !== null) setYesHint(null); dock.onInput(text); },
    beforeSend,
  };
}
