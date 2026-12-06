// Renderer-bound bridge for person-owned `window.prompt()` JS dialogs (B-P0-2).
// Routes prompt requests to a listening renderer dialog UI over IPC and always fails closed
// (`{ accepted: false }`) when cancelled, timed out, torn down, or when no renderer listener is active.
import { randomUUID } from "node:crypto";
import type {
  DesktopPreviewPromptRequest,
  DesktopPreviewPromptResponse,
  DesktopPreviewPromptSettledEvent,
  DesktopPreviewPromptSettledReason,
} from "./previewContracts.ts";

export interface BrowserPromptBridgeDeps {
  readonly hasPromptListener: () => boolean;
  readonly onRequest: (request: DesktopPreviewPromptRequest) => void;
  readonly onSettled?: (event: DesktopPreviewPromptSettledEvent) => void;
  readonly now?: () => number;
  readonly createId?: () => string;
  readonly timeoutMs?: number;
  readonly setTimer?: (callback: () => void, ms: number) => unknown;
  readonly clearTimer?: (handle: unknown) => void;
}

export interface BrowserPromptInput {
  readonly webContentsId: number;
  readonly tabId?: string | undefined;
  readonly origin: string;
  readonly message: string;
  readonly defaultPromptText: string;
}

export interface BrowserPromptBridge {
  requestPrompt(input: BrowserPromptInput): Promise<DesktopPreviewPromptResponse>;
  respond(requestId: string, response: DesktopPreviewPromptResponse): boolean;
  listPending(): ReadonlyArray<DesktopPreviewPromptRequest>;
  cancelPending(reason?: DesktopPreviewPromptSettledReason): void;
  cancelForWebContents(webContentsId: number, reason?: DesktopPreviewPromptSettledReason): void;
}

interface PendingPrompt {
  readonly request: DesktopPreviewPromptRequest;
  readonly resolve: (response: DesktopPreviewPromptResponse) => void;
  readonly timer: unknown;
  settled: boolean;
}

const DEFAULT_PROMPT_TIMEOUT_MS = 120_000;
const MAX_PROMPT_VALUE_CHARS = 65_536;

export function createBrowserPromptBridge(deps: BrowserPromptBridgeDeps): BrowserPromptBridge {
  const now = deps.now ?? Date.now;
  const createId = deps.createId ?? randomUUID;
  const timeoutMs = deps.timeoutMs ?? DEFAULT_PROMPT_TIMEOUT_MS;
  const setTimer = deps.setTimer ?? ((cb, ms) => setTimeout(cb, ms));
  const clearTimer = deps.clearTimer ?? ((handle) => clearTimeout(handle as ReturnType<typeof setTimeout>));
  const pending = new Map<string, PendingPrompt>();

  const settle = (
    requestId: string,
    response: DesktopPreviewPromptResponse,
    reason: DesktopPreviewPromptSettledReason,
  ): boolean => {
    const entry = pending.get(requestId);
    if (!entry || entry.settled) return false;
    entry.settled = true;
    pending.delete(requestId);
    if (entry.timer !== undefined) clearTimer(entry.timer);
    entry.resolve(response);
    try {
      deps.onSettled?.({ requestId, reason });
    } catch {
      // Settled observers must never break prompt settlement.
    }
    return true;
  };

  return {
    requestPrompt(input: BrowserPromptInput): Promise<DesktopPreviewPromptResponse> {
      if (!deps.hasPromptListener()) {
        return Promise.resolve({ accepted: false });
      }
      const requestId = createId();
      const request: DesktopPreviewPromptRequest = {
        requestId,
        webContentsId: input.webContentsId,
        ...(input.tabId !== undefined ? { tabId: input.tabId } : {}),
        origin: input.origin,
        message: input.message,
        defaultPromptText: input.defaultPromptText,
        createdAt: now(),
      };
      return new Promise<DesktopPreviewPromptResponse>((resolve) => {
        const timer =
          timeoutMs > 0
            ? setTimer(() => {
                settle(requestId, { accepted: false }, "timeout");
              }, timeoutMs)
            : undefined;
        pending.set(requestId, { request, resolve, timer, settled: false });
        try {
          deps.onRequest(request);
        } catch {
          settle(requestId, { accepted: false }, "no-listener");
        }
      });
    },

    respond(requestId: string, response: DesktopPreviewPromptResponse): boolean {
      const normalized: DesktopPreviewPromptResponse = response.accepted
        ? {
            accepted: true,
            value: typeof response.value === "string" ? response.value.slice(0, MAX_PROMPT_VALUE_CHARS) : "",
          }
        : { accepted: false };
      return settle(requestId, normalized, normalized.accepted ? "accepted" : "cancelled");
    },

    listPending(): ReadonlyArray<DesktopPreviewPromptRequest> {
      return [...pending.values()].map((entry) => entry.request);
    },

    cancelPending(reason: DesktopPreviewPromptSettledReason = "no-listener"): void {
      for (const requestId of [...pending.keys()]) {
        settle(requestId, { accepted: false }, reason);
      }
    },

    cancelForWebContents(
      webContentsId: number,
      reason: DesktopPreviewPromptSettledReason = "requester-closed",
    ): void {
      for (const [requestId, entry] of [...pending.entries()]) {
        if (entry.request.webContentsId === webContentsId) {
          settle(requestId, { accepted: false }, reason);
        }
      }
    },
  };
}
