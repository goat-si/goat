// Auto-bridges across bare hidden-only history pages in BotChat (internal/audit/tool/watchdog/NO_REPLY runs) so
// opening a chat or scrolling up never stalls on a silent blank void, even against older hosts.
// Uses a HostClient store subscription via `useSyncExternalStore` (zero useEffect hooks, zero ref reads during render).
import { useState, useSyncExternalStore } from "react";
import { botInputNotice } from "@goat2/client/bot-input-notice";
import { isKnownTurnItem } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import type { ThreadView } from "../host/store.ts";
import type { LogLine } from "../host/wire.ts";
import { Spinner } from "../components/ui/spinner.tsx";
import { useWebT } from "../i18n/index.ts";
import { isBotWorkingNote, isSuppressedBotAssistantReply, sanitizeBotAssistantText } from "./botReplySanitizer.ts";
import { isHostNotice } from "./botChatText.ts";

const BRIDGE_PAGE_LIMITS = [100, 200, 400, 500] as const;
/** Max bare pages auto-bridged per burst (100 + 200 + 400 + 9*500 = 5,200+ lines before asking the reader). */
export const MAX_BOT_AUTO_BRIDGE_PAGES = 12;
const WATCHDOG_OR_QUEUE_TEXT = /^\[GOAT (?:watchdog: [A-Z0-9_]+|work queue)\b/;

/** Counts lines in `lines` that will render as visible rows in BotChat (aligned with `botChatRows.ts`). */
export function countVisibleBotChatLines(lines: readonly LogLine[] | undefined): number {
  if (!lines || lines.length === 0) return 0;
  let count = 0;
  for (const line of lines) {
    if (line.type === "session.cleared" || line.type === "request.opened") {
      count += 1;
      continue;
    }
    if (line.type === "user.notified") {
      if (isHostNotice(line)) continue;
      if ((line.kind === "result" || line.kind === "ack") && isSuppressedBotAssistantReply(line.text)) continue;
      if (sanitizeBotAssistantText(line.text).trim().length > 0) count += 1;
      continue;
    }
    if (line.type !== "item.completed" || !isKnownTurnItem(line.item)) continue;
    const item = line.item;
    if (item.type === "user_message") {
      if (item.createdBy === "system" || item.createdBy === "agent") continue;
      const text = item.text ?? "";
      if (botInputNotice({ ...item, text }) !== null) continue;
      const human = item.createdBy === "user" && item.creationSource !== "provider";
      if (!human && WATCHDOG_OR_QUEUE_TEXT.test(text.trim())) continue;
      count += 1;
    } else if (item.type === "assistant_message") {
      if (isBotWorkingNote(item)) continue;
      if (isSuppressedBotAssistantReply(item.text)) continue;
      const hasFiles = Array.isArray(item.attachments) && item.attachments.length > 0;
      if (hasFiles || sanitizeBotAssistantText(item.text).trim().length > 0) count += 1;
    } else if (
      item.type === "error" ||
      item.type === "handoff" ||
      item.type === "user_input_request" ||
      item.type === "approval_request"
    ) {
      count += 1;
    }
  }
  return count;
}

function pageLimitForAttempt(attempt: number): number {
  return BRIDGE_PAGE_LIMITS[Math.min(attempt, BRIDGE_PAGE_LIMITS.length - 1)] ?? 500;
}

interface BridgeSnapshot {
  readonly showBareFallback: boolean;
  readonly bridging: boolean;
}

const IDLE_SNAPSHOT: BridgeSnapshot = { showBareFallback: false, bridging: false };

interface BotHistoryBridgeController {
  readonly client: HostClient;
  readonly chatKey: string | null;
  subscribe: (onStoreChange: () => void) => () => void;
  getSnapshot: () => BridgeSnapshot;
  loadOlder: () => void;
  continueFromFallback: () => void;
}

function createBotHistoryBridgeController(client: HostClient, chatKey: string | null): BotHistoryBridgeController {
  let active = false;
  let baselineVisible = 0;
  let pagesTried = 0;
  let lastProgressKey: string | null = null;
  let exhausted = false;
  let scheduled = false;
  let disposed = false;
  let snapshot: BridgeSnapshot = IDLE_SNAPSHOT;
  const listeners = new Set<() => void>();

  const progressKeyOf = (view: ThreadView | undefined): string => {
    const inh = view?.inherited?.nextCursor;
    return `${view?.lines[0]?.seq ?? "n"}:${view?.lines.length ?? 0}:${inh ? `${inh.segment}:${inh.through}` : ""}`;
  };

  const publish = (next: BridgeSnapshot) => {
    if (snapshot.showBareFallback === next.showBareFallback && snapshot.bridging === next.bridging) return;
    snapshot = next;
    for (const listener of listeners) listener();
  };

  const evaluate = () => {
    if (disposed || !chatKey) {
      publish(IDLE_SNAPSHOT);
      return;
    }
    const clientSnap = client.getSnapshot();
    const view: ThreadView | undefined = clientSnap.state.threads[chatKey];
    const connected = clientSnap.connection === "open";
    const caughtUp = view?.caughtUp === true;
    const hasOlder = view?.hasOlder === true;
    const pageReqId = view?.pageReqId ?? null;
    const pageError = view?.pageError ?? null;
    const subscriptionError = view?.subscriptionError ?? null;
    const progressKey = progressKeyOf(view);
    const hasStreaming = view ? Object.keys(view.streaming).length > 0 : false;
    const visibleCount = countVisibleBotChatLines(view?.lines) + (hasStreaming ? 1 : 0);

    if (active && visibleCount > baselineVisible) {
      active = false;
      exhausted = false;
    }
    if (!hasOlder) {
      active = false;
      exhausted = false;
    }

    if (connected && caughtUp && subscriptionError === null && hasOlder && pageReqId === null && pageError === null) {
      if (!active && !exhausted && visibleCount === 0) {
        active = true;
        baselineVisible = 0;
        pagesTried = 0;
        lastProgressKey = null;
      }
      if (active && !scheduled) {
        if ((pagesTried > 0 && lastProgressKey === progressKey) || pagesTried >= MAX_BOT_AUTO_BRIDGE_PAGES) {
          active = false;
          exhausted = true;
        } else {
          const limit = pageLimitForAttempt(pagesTried);
          pagesTried += 1;
          lastProgressKey = progressKey;
          scheduled = true;
          queueMicrotask(() => {
            scheduled = false;
            if (!disposed) client.readOlder(chatKey, limit);
          });
        }
      }
    }

    const bridging = pageReqId !== null || (active && visibleCount === 0 && hasOlder && pageError === null);
    const showBareFallback =
      Boolean(view && caughtUp && subscriptionError === null && visibleCount === 0 && hasOlder) &&
      (bridging || exhausted || pageError !== null);
    publish({ showBareFallback, bridging });
  };

  const startBurst = (overrideBaseline?: number) => {
    if (!chatKey) return;
    const clientSnap = client.getSnapshot();
    if (clientSnap.connection !== "open") return;
    const view = clientSnap.state.threads[chatKey];
    if (!view?.hasOlder) return;
    const currentVisible = countVisibleBotChatLines(view.lines);
    active = true;
    baselineVisible = overrideBaseline ?? currentVisible;
    pagesTried = 1;
    lastProgressKey = progressKeyOf(view);
    exhausted = false;
    scheduled = false;
    publish({
      showBareFallback: baselineVisible === 0 && currentVisible === 0,
      bridging: true,
    });
    client.readOlder(chatKey, pageLimitForAttempt(0));
  };

  return {
    client,
    chatKey,
    subscribe: (onStoreChange: () => void) => {
      disposed = false;
      listeners.add(onStoreChange);
      const stopClient = client.subscribe(evaluate);
      queueMicrotask(evaluate);
      return () => {
        listeners.delete(onStoreChange);
        stopClient();
        if (listeners.size === 0) disposed = true;
      };
    },
    getSnapshot: () => snapshot,
    loadOlder: () => startBurst(),
    continueFromFallback: () => startBurst(0),
  };
}

export interface BotHistoryBridge {
  readonly loadOlder: () => void;
  readonly continueFromFallback: () => void;
  readonly showBareFallback: boolean;
  readonly bridging: boolean;
}

export function useBotHistoryBridge(input: {
  readonly client: HostClient;
  readonly chatKey: string | null;
  readonly view: ThreadView | undefined;
  readonly hasOlder: boolean;
  readonly connected: boolean;
  readonly hasLocalActivity: boolean;
}): BotHistoryBridge {
  const { client, chatKey, hasLocalActivity } = input;
  const [controller, setController] = useState(() => createBotHistoryBridgeController(client, chatKey));
  let activeController = controller;
  if (controller.client !== client || controller.chatKey !== chatKey) {
    activeController = createBotHistoryBridgeController(client, chatKey);
    setController(activeController);
  }
  const state = useSyncExternalStore(activeController.subscribe, activeController.getSnapshot, () => IDLE_SNAPSHOT);

  return {
    loadOlder: activeController.loadOlder,
    continueFromFallback: activeController.continueFromFallback,
    showBareFallback: !hasLocalActivity && state.showBareFallback,
    bridging: !hasLocalActivity && state.bridging,
  };
}

/** Calm inline fallback shown when loaded tail holds only hidden internal logs while earlier visible messages exist. */
export function BotBareHistoryFallback({
  loading,
  error,
  onLoadEarlier,
}: {
  readonly loading: boolean;
  readonly error: string | null;
  readonly onLoadEarlier: () => void;
}) {
  const t = useWebT();
  return (
    <div
      data-bot-bare-history=""
      style={{
        position: "absolute",
        inset: 0,
        display: "flex",
        flexDirection: "column",
        alignItems: "center",
        justifyContent: "center",
        gap: 12,
        padding: 24,
        pointerEvents: "none",
      }}
    >
      {loading ? (
        <p role="status" className="flex items-center gap-2 text-xs text-muted-foreground" style={{ pointerEvents: "auto" }}>
          <span aria-hidden="true" className="inline-flex">
            <Spinner size="xs" tone="muted" />
          </span>
          <span>{t("timeline.history.loadingEarlier")}</span>
        </p>
      ) : (
        <div
          style={{
            display: "flex",
            flexDirection: "column",
            alignItems: "center",
            gap: 10,
            pointerEvents: "auto",
            textAlign: "center",
            wordBreak: "keep-all",
          }}
        >
          {error ? (
            <p role="alert" className="text-xs text-muted-foreground">
              {error}
            </p>
          ) : null}
          <button
            type="button"
            data-bot-bare-history-action=""
            onClick={onLoadEarlier}
            className="inline-flex min-h-11 cursor-pointer items-center justify-center rounded-full border border-border bg-card px-4 text-xs font-medium text-foreground transition-colors hover:bg-muted/60 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
          >
            {error ? t("timeline.history.retry") : t("timeline.history.loadEarlier")}
          </button>
        </div>
      )}
    </div>
  );
}
