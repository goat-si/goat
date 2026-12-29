import { cardsSubscribeOf } from "../../lib/cardsSubscribe.ts";
import { useWebT, webT } from "../../i18n/index.ts";
// Seam (lane F, wp7 / Wave 2C / G25-5): replaces v1 apps/web/src/components/chat/MarkdownThreadLink.tsx @916b5cc.
// - Standard `goat-thread://v1/<id>` links resolve the target thread title from GOAT 2's card store (useThreadShell)
//   and navigate to that thread via GOAT 2's v1 router navigator on click.
// - Antigravity `conversation://<uuid>` links render as Light/Dark theme-aware interactive conversation chips and
//   resolve deterministically: matching thread card -> matching subagent -> Right Panel Agents tab -> calm info toast.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { useState, useSyncExternalStore } from "react";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import type { MachineRef, ThreadCard } from "@goat2/contracts-rs";
import {
  formatConversationLink,
  formatThreadLink,
  parseConversationLinkHref,
  parseScopedThreadLinkToken,
  percentDecodedThreadLinkId,
} from "~/lib/threadLinks.ts";
import { codexSessionOfHref } from "@goat2/client/thread-link-paste";
import { useNavigate } from "~/npm-shims/tanstack-react-router.tsx";
import type { HostClient } from "../../host/client.ts";
import { BotIdentityFace } from "../../face/BotIdentityFace.tsx";
import { useBotOfThread } from "../../host/botIdentity.ts";
import { useOptionalHostClient } from "../../host/HostProvider.tsx";
import { THREAD_LINK_AMBIGUOUS, threadKey, threadKeyParts } from "../../host/threadIdentity.ts";
import { GOAT2_ENVIRONMENT_ID } from "../../environment.ts";
import { ContextChip, ContextChipLabel } from "../ContextChip.tsx";
import { MessagesSquareIcon } from "../solar";
import { toastManager } from "../ui/toast.tsx";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip.tsx";
import {
  resolveConversationLink,
} from "../../timeline/conversationLinks.ts";
import { useTimelineConversationLink } from "../../timeline/threadContext.ts";
import { useThreadShell } from "../../state/entities.ts";
import "../../i18n/groups/threadView.ts";

const EMPTY_CARDS: Readonly<Record<string, ThreadCard>> = {};
const NO_SUBSCRIBE = () => () => {};
const AMBIGUOUS_MATCH = Symbol("ambiguous");

interface CardLinkLookupIndex {
  readonly byId: ReadonlyMap<string, string | typeof AMBIGUOUS_MATCH>;
  readonly byCodexSession: ReadonlyMap<string, string | typeof AMBIGUOUS_MATCH>;
}

const cardLinkIndexCache = new WeakMap<Readonly<Record<string, ThreadCard>>, CardLinkLookupIndex>();

/** Lazily indexes cards by bare id and codex session once per published cards map so mounted markdown links resolve in O(1). */
function getCardLinkIndex(cards: Readonly<Record<string, ThreadCard>>): CardLinkLookupIndex {
  const hit = cardLinkIndexCache.get(cards);
  if (hit !== undefined) return hit;
  const byId = new Map<string, string | typeof AMBIGUOUS_MATCH>();
  const byCodexSession = new Map<string, string | typeof AMBIGUOUS_MATCH>();
  for (const key in cards) {
    const card = cards[key];
    if (!card) continue;
    const cardKey = threadKey(card.id, card.machine);
    const prevId = byId.get(card.id);
    if (prevId === undefined) byId.set(card.id, cardKey);
    else if (prevId !== cardKey) byId.set(card.id, AMBIGUOUS_MATCH);
    if (card.engineRef?.driver === "codex" && typeof card.engineRef.id === "string") {
      const session = card.engineRef.id;
      const prevSession = byCodexSession.get(session);
      if (prevSession === undefined) byCodexSession.set(session, cardKey);
      else byCodexSession.set(session, AMBIGUOUS_MATCH);
    }
  }
  const index: CardLinkLookupIndex = { byId, byCodexSession };
  cardLinkIndexCache.set(cards, index);
  return index;
}

/** O(1) amortized equivalent of resolveThreadLinkKey returning a primitive snapshot key ("h:<key>", "a", or null). */
function resolveThreadLinkSnapshot(
  cards: Readonly<Record<string, ThreadCard>>,
  ids: readonly string[],
  contextNodeId: string | null,
): string | null {
  for (const id of ids) {
    if (threadKeyParts(id) !== null) return cards[id] !== undefined ? `h:${id}` : null;
  }
  for (const id of ids) {
    const key = contextNodeId === null ? id : threadKey(id, { nodeId: contextNodeId });
    if (cards[key] !== undefined) return `h:${key}`;
  }
  const { byId } = getCardLinkIndex(cards);
  for (const id of ids) {
    const match = byId.get(id);
    if (match === AMBIGUOUS_MATCH) return "a";
    if (match !== undefined) return `h:${match}`;
  }
  return null;
}

/** O(1) amortized equivalent of codexThreadLinkKey using the shared WeakMap card index. */
function resolveCodexLinkKey(
  cards: Readonly<Record<string, ThreadCard>>,
  session: string,
  contextNodeId: string | null,
): string | null {
  const imported = resolveThreadLinkSnapshot(cards, ["codex-" + session], contextNodeId);
  if (imported === "a") return null;
  if (imported !== null) return imported.slice(2);
  const match = getCardLinkIndex(cards).byCodexSession.get(session);
  return typeof match === "string" ? match : null;
}

function encodeConversationResolution(
  resolution: ReturnType<typeof resolveConversationLink>,
): string {
  if (resolution.kind === "thread") return `t\0${resolution.threadId}\0${resolution.title ?? ""}`;
  if (resolution.kind === "subagent") return `s\0${resolution.agentKey}\0${resolution.title ?? ""}`;
  if (resolution.kind === "agents_panel") return "a";
  return "u";
}

function decodeConversationResolution(
  encoded: string,
): ReturnType<typeof resolveConversationLink> {
  if (encoded === "a") return { kind: "agents_panel" };
  if (encoded === "u") return { kind: "unlinked" };
  const firstSep = encoded.indexOf("\0");
  const secondSep = encoded.indexOf("\0", firstSep + 1);
  const id = encoded.slice(firstSep + 1, secondSep);
  const rawTitle = encoded.slice(secondSep + 1);
  const title = rawTitle.length > 0 ? rawTitle : null;
  return encoded.startsWith("t")
    ? { kind: "thread", threadId: id, title }
    : { kind: "subagent", agentKey: id, title };
}

function MarkdownStandardThreadLink(props: {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly label: string;
}) {
  const t = useWebT();
  const navigate = useNavigate();
  const client = useOptionalHostClient();
  const scoped = parseScopedThreadLinkToken(props.threadId);
  const rawThreadId = scoped ? ThreadId.make(scoped.threadId) : props.threadId;
  // A scoped link's id is already decoded once from its URI-encoded form (parseComposerThreadLinkHref); decoding it
  // again would turn an id holding a percent escape into another id.
  const decodedId = scoped ? null : percentDecodedThreadLinkId(rawThreadId);
  // The message's own machine (null: this one). A scoped link names its machine itself.
  const contextNodeId = scoped ? scoped.host : props.environmentId === GOAT2_ENVIRONMENT_ID ? null : String(props.environmentId);
  // GOAT 1 (MarkdownThreadLink.tsx:20-41 @916b5ccc, threadLinks.ts:171 resolveThreadLinkRef) and the phone
  // (mobileThreadLinks.ts resolveMobileThreadLink): the message's own machine, then the one other machine holding the
  // id (none when two do), and it opens the matched thread's machine (resolveThreadLinkKey).
  const resolvedKey = useSyncExternalStore(
    client ? cardsSubscribeOf(client) : NO_SUBSCRIBE,
    () => {
      if (!client) return null;
      const cards = client.getSnapshot().state.cards;
      const ids = decodedId === null ? [rawThreadId] : [rawThreadId, decodedId];
      // A scoped link names its machine and resolves there only, never to another machine's card with that id.
      if (scoped) {
        for (const id of ids) {
          const key = contextNodeId === null || contextNodeId === GOAT2_ENVIRONMENT_ID ? id : threadKey(id, { nodeId: contextNodeId });
          if (cards[key]) return `h:${key}`;
        }
        return null;
      }
      // Both the written and the decoded id at each step (GOAT 1 threadLinks.ts:175-181).
      return resolveThreadLinkSnapshot(cards, ids, contextNodeId);
    },
    () => null,
  );
  const resolvedAmbiguous = resolvedKey === "a";
  const heldKey = resolvedKey !== null && resolvedKey.startsWith("h:") ? resolvedKey.slice(2) : null;
  const parts = heldKey === null ? null : threadKeyParts(heldKey);
  const targetEnvId = parts ? EnvironmentId.make(parts.nodeId) : heldKey !== null ? GOAT2_ENVIRONMENT_ID : scoped ? EnvironmentId.make(scoped.host) : props.environmentId;
  const heldId = heldKey === null ? null : ThreadId.make(parts?.threadId ?? heldKey);
  const thread = useThreadShell(heldId === null ? null : scopeThreadRef(targetEnvId, heldId));
  const resolvedId = thread?.id ?? heldId ?? decodedId ?? rawThreadId;
  const displayLabel = props.label.replace(/^(?:Thread|Bot):\s+/, "");
  // A bot's chip (composer-bot) is drawn for a thread that is a bot's, whatever the link's own text claims.
  const bot = useBotOfThread(heldId ?? rawThreadId, parts?.nodeId ?? (scoped ? scoped.host : undefined));
  const title = bot?.name ?? (thread?.title.trim() || displayLabel || resolvedId);
  const copyMarkdown = scoped
    ? `[Thread: ${title}](thread:${encodeURIComponent(scoped.host)}:${encodeURIComponent(resolvedId)})`
    : formatThreadLink(resolvedId, title);
  const [locating, setLocating] = useState(false);

  const go = (environmentId: EnvironmentId, threadId: string) => {
    void navigate({ to: `/${encodeURIComponent(environmentId)}/${encodeURIComponent(threadId)}` });
  };
  const handleOpen = () => {
    // Two machines other than the message's own hold the id: open neither (GOAT 1 threadLinks.ts:183-190). The host
    // cannot settle it: locate_thread answers "local" whenever this machine holds the id (goat2-host-ws
    // locate_thread.rs locate), so asking it would open this machine's thread anyway (review round 2 P1).
    if (resolvedAmbiguous) {
      toastManager.add({ type: "error", title: webT("chat.threadAmbiguous") });
      return;
    }
    // A held card or a scoped link opens its machine.
    if (heldKey !== null || scoped || !client) {
      go(targetEnvId, resolvedId);
      return;
    }
    // No card here names the id, even inside a thread on another machine (audit P1-2: opening that machine blindly
    // waited forever when the thread ran elsewhere): the host asks the machines it is linked to (locate_thread,
    // bounded and cached; it also pins a cold card of a linked machine) and names the owners when more than one has it.
    if (locating) return;
    setLocating(true);
    void client.locateThread(decodedId ?? rawThreadId).then((answer) => {
      setLocating(false);
      const outcome = locateOutcome(answer);
      if (outcome.kind === "open") {
        go(outcome.environmentId, outcome.threadId);
        return;
      }
      // A host without locate_thread (an older host refuses it as unsupported): inside a thread on another machine
      // the thread most likely runs there, as the phone's last step opens it (mobileThreadLinks.ts step 5); the open
      // view links that machine and says so when the card does not arrive. Any other failure says so.
      if (!answer.ok && answer.error.reason === "unsupported" && contextNodeId !== null) {
        go(targetEnvId, resolvedId);
        return;
      }
      toastManager.add({ type: outcome.kind === "error" ? "error" : "info", title: outcome.title, ...(outcome.description ? { description: outcome.description } : {}) });
    });
  };

  const remoteHost = scoped?.host ?? parts?.nodeId;
  const tooltipLabel = remoteHost
    ? `${t("chat.openThread", { title })} · ${remoteHost}`
    : t("chat.openThread", { title });

  return (
    <Tooltip>
      <TooltipTrigger
        data-slot="context-chip"
        render={
          <ContextChip
            kind="thread"
            render={
              <button
                type="button"
                data-markdown-thread-link={resolvedId}
                data-markdown-bot-link={bot?.botId}
                data-markdown-thread-host={remoteHost}
                data-markdown-copy={copyMarkdown}
                aria-label={tooltipLabel}
                aria-busy={locating || undefined}
                onClick={handleOpen}
              />
            }
          />
        }
      >
        {bot ? <BotIdentityFace bot={bot} size={14} /> : <MessagesSquareIcon aria-hidden="true" />}
        <ContextChipLabel>{title}</ContextChipLabel>
      </TooltipTrigger>
      <TooltipPopup side="top">{tooltipLabel}</TooltipPopup>
    </Tooltip>
  );
}

export { THREAD_LINK_AMBIGUOUS };

const machineName = (machine: MachineRef) => machine.name.trim() || machine.nodeId;

/** What a link does with the host's locate_thread answer. */
export function locateOutcome(answer: Awaited<ReturnType<HostClient["locateThread"]>>):
  | { readonly kind: "open"; readonly environmentId: EnvironmentId; readonly threadId: string }
  | { readonly kind: "info" | "error"; readonly title: string; readonly description?: string } {
  if (!answer.ok) return { kind: "error", title: webT("chat.threadLookupFailed"), description: answer.error.message };
  const location = answer.value;
  if (location.outcome === "local") return { kind: "open", environmentId: GOAT2_ENVIRONMENT_ID, threadId: location.threadId };
  if (location.outcome === "remote" && location.machine) return { kind: "open", environmentId: EnvironmentId.make(location.machine.nodeId), threadId: location.threadId };
  if (location.outcome === "ambiguous") {
    const owners = (location.owners ?? []).map(machineName);
    return { kind: "error", title: webT("chat.threadAmbiguous"), ...(owners.length > 0 ? { description: owners.join(", ") } : {}) };
  }
  const unreachable = (location.unreachable ?? []).map((machine) => webT("chat.machineUnreachable", { machine: machineName(machine) }));
  // Past the answer's 16 names the host counts the other machines that did not answer (locate_thread.rs fold).
  if ((location.unreachableOmitted ?? 0) > 0) unreachable.push(webT("chat.machinesUnreachableMore", { count: String(location.unreachableOmitted) }));
  return { kind: "info", title: webT("chat.threadNotFound"), ...(unreachable.length > 0 ? { description: unreachable.join("\n") } : {}) };
}

function MarkdownConversationLink(props: {
  readonly environmentId: EnvironmentId;
  readonly rawToken: string;
  readonly conversationId: string;
  readonly label: string;
}) {
  const t = useWebT();
  const navigate = useNavigate();
  const client = useOptionalHostClient();
  const timelineContext = useTimelineConversationLink();
  const subagents = timelineContext?.subagents ?? [];
  const canOpenAgentsPanel = timelineContext?.onOpenAgentsPanel !== undefined;
  const readResolution = () =>
    encodeConversationResolution(
      resolveConversationLink({
        conversationId: props.conversationId,
        cards: client ? client.getSnapshot().state.cards : EMPTY_CARDS,
        subagents,
        canOpenAgentsPanel,
      }),
    );
  const resolutionSnapshot = useSyncExternalStore(
    client ? cardsSubscribeOf(client) : NO_SUBSCRIBE,
    readResolution,
    readResolution,
  );
  const resolution = decodeConversationResolution(resolutionSnapshot);

  const hasExplicitLabel =
    props.label.trim().length > 0 && props.label.trim().toLowerCase() !== props.rawToken;
  const resolvedTitle =
    resolution.kind === "thread" || resolution.kind === "subagent" ? resolution.title : null;
  const displayLabel = hasExplicitLabel
    ? props.label
    : (resolvedTitle ?? props.conversationId.slice(0, 8));
  const copyMarkdown = formatConversationLink(props.conversationId, displayLabel);

  const tooltip =
    resolution.kind === "thread"
      ? t("chat.openThread", { title: resolution.title ?? resolution.threadId })
      : resolution.kind === "subagent"
        ? t("chat.openSubagent", { title: resolution.title ?? props.conversationId })
        : resolution.kind === "agents_panel"
          ? t("chat.showSubagents", { id: props.conversationId })
          : t("chat.subagentConversation", { id: props.conversationId });

  const handleOpen = () => {
    if (resolution.kind === "thread") {
      if (timelineContext?.onOpenThread) {
        timelineContext.onOpenThread(resolution.threadId);
      } else {
        void navigate({
          to: `/${encodeURIComponent(props.environmentId)}/${encodeURIComponent(resolution.threadId)}`,
        });
      }
      return;
    }
    if (resolution.kind === "subagent") {
      timelineContext?.onOpenAgentsPanel?.(resolution.agentKey);
      return;
    }
    if (resolution.kind === "agents_panel") {
      timelineContext?.onOpenAgentsPanel?.();
      return;
    }
    toastManager.add({
      type: "info",
      title: webT("threadView.conversationUnlinked"),
    });
  };

  return (
    <Tooltip>
      <TooltipTrigger
        data-slot="context-chip"
        render={
          <ContextChip
            kind="thread"
            render={
              <button
                type="button"
                data-markdown-conversation-link={props.conversationId}
                data-markdown-copy={copyMarkdown}
                aria-label={tooltip}
                onClick={handleOpen}
              />
            }
          />
        }
      >
        <MessagesSquareIcon aria-hidden="true" />
        <ContextChipLabel>{displayLabel}</ContextChipLabel>
      </TooltipTrigger>
      <TooltipPopup side="top">{tooltip}</TooltipPopup>
    </Tooltip>
  );
}

/** A Codex app link (#7315): the thread that session is here, or the link's own text when there is none. */
function MarkdownCodexThreadLink(props: { readonly environmentId: EnvironmentId; readonly session: string; readonly label: string }) {
  const client = useOptionalHostClient();
  const nodeId = props.environmentId === GOAT2_ENVIRONMENT_ID ? null : String(props.environmentId);
  const key = useSyncExternalStore(
    client ? cardsSubscribeOf(client) : NO_SUBSCRIBE,
    () => (client ? resolveCodexLinkKey(client.getSnapshot().state.cards, props.session, nodeId) : null),
    () => null,
  );
  if (key === null) return <span data-markdown-codex-link={props.session}>{props.label}</span>;
  const parts = threadKeyParts(key);
  return (
    <MarkdownStandardThreadLink
      environmentId={GOAT2_ENVIRONMENT_ID}
      threadId={ThreadId.make(parts ? `thread:${encodeURIComponent(parts.nodeId)}:${encodeURIComponent(parts.threadId)}` : key)}
      label={props.label}
    />
  );
}

export function MarkdownThreadLink(props: {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly label: string;
  readonly markdown: string;
}) {
  const conversationId = parseConversationLinkHref(props.threadId);
  if (conversationId !== null) {
    return (
      <MarkdownConversationLink
        environmentId={props.environmentId}
        rawToken={props.threadId}
        conversationId={conversationId}
        label={props.label}
      />
    );
  }
  const session = codexSessionOfHref(props.threadId);
  if (session !== null) return <MarkdownCodexThreadLink environmentId={props.environmentId} session={session} label={props.label} />;
  return (
    <MarkdownStandardThreadLink
      environmentId={props.environmentId}
      threadId={props.threadId}
      label={props.label}
    />
  );
}
