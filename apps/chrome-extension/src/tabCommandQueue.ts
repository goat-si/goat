// The commands of one tab, one after the other, and beside them the questions its page asks.

import type { CommandExecContext } from "./debuggerCommandExec.ts";
import { mapCdpCommandError, sanitizeCdpDialogLocation, type AttachedTabRuntime } from "./debuggerPolicy.ts";
import type { SessionHelperContext } from "./debuggerSessions.ts";
import type { ClockAdapter } from "./nativePort.ts";
import { BridgeOperationError, isRecord } from "./protocol.ts";
import { classifySensitivePageUrl, sensitiveSurfaceRefusal } from "./sensitiveSurface.ts";

/** Throws once nobody waits for the command any more. Checked before it starts and again before it is sent. */
export type AssertWanted = () => void;

export class TabCommandQueue {
  private readonly tails = new Map<number, Promise<void>>();
  private connection = 0;
  private readonly drops = new Map<number, number>();
  private readonly clock: ClockAdapter;

  constructor(clock: ClockAdapter) {
    this.clock = clock;
  }

  /** The host is gone: its waiting commands are never sent, not even when it comes back. */
  dropHostCommands(): void {
    this.connection += 1;
  }

  /** The tab is let go beside its queue: what waits in it must not take the tab up again. */
  dropTabCommands(tabId: number): void {
    this.drops.set(tabId, (this.drops.get(tabId) ?? 0) + 1);
  }

  /** Runs after the tab's earlier work. A budget marks a host command, which is given up once that is spent. */
  run<T>(tabId: number, op: (assertWanted: AssertWanted) => Promise<T>, budgetMs?: number): Promise<T> {
    // Both numbers only grow, so the sum changes with either.
    const age = (): number => this.connection + (this.drops.get(tabId) ?? 0);
    const queuedAt = age();
    const deadline = budgetMs === undefined ? undefined : this.clock.monoNow() + budgetMs;
    const assertWanted = (): void => {
      if (deadline === undefined) return;
      const disconnected = queuedAt !== age();
      if (!disconnected && this.clock.monoNow() < deadline) return;
      throw new BridgeOperationError({
        code: disconnected ? "disconnected" : "timeout",
        message: "The command waited too long behind other work on this tab and was not sent.",
        nothingSent: true,
      });
    };
    const next = (this.tails.get(tabId) ?? Promise.resolve()).then(() => {
      assertWanted();
      return op(assertWanted);
    });
    const settled = next.then(
      () => undefined,
      () => undefined,
    );
    this.tails.set(tabId, settled);
    void settled.finally(() => {
      if (this.tails.get(tabId) === settled) this.tails.delete(tabId);
    });
    return next;
  }
}

/** Keeps the questions the page asks now, and answers the number of a new one. */
export function trackDialog(
  ctx: Pick<SessionHelperContext, "nextDialogSeq">,
  runtime: AttachedTabRuntime,
  sessionId: string | undefined,
  method: string,
  params: Record<string, unknown>,
): number | undefined {
  const dialogs = runtime.pendingDialogs;
  if (method === "Page.javascriptDialogOpening") {
    const dialogSeq = ctx.nextDialogSeq();
    const location = sanitizeCdpDialogLocation(params["url"]);
    dialogs.push({
      dialogSeq,
      ...(sessionId !== undefined ? { sessionId } : {}),
      pageKind: classifySensitivePageUrl(typeof params["url"] === "string" ? params["url"] : undefined),
      type: typeof params["type"] === "string" ? params["type"] : "alert",
      message: typeof params["message"] === "string" ? params["message"] : "",
      ...(location.origin !== undefined ? { origin: location.origin } : {}),
      ...(location.url !== undefined ? { url: location.url } : {}),
    });
    return dialogSeq;
  }
  if (method === "Page.javascriptDialogClosed") {
    // Only the question this session asked first: the next one may be open already.
    const closed = dialogs.findIndex((dialog) => dialog.sessionId === sessionId);
    if (closed !== -1) dialogs.splice(closed, 1);
  } else if (method === "Target.detachedFromTarget") {
    const left = dialogs.filter((dialog) => dialog.sessionId !== params["sessionId"]);
    dialogs.splice(0, dialogs.length, ...left);
  } else if (method === "Page.frameNavigated" && sessionId === undefined && isRecord(params["frame"]) && params["frame"]["parentId"] === undefined) {
    dialogs.length = 0;
  }
  return undefined;
}

/**
 * Answers the question a page asks. It never waits for the tab's other commands, because they wait for the answer, and
 * it runs nothing in the page, which stands still until then.
 */
export async function answerDialog(
  ctx: CommandExecContext,
  tabId: number,
  params: Record<string, unknown> = {},
  sessionId?: string,
): Promise<Record<string, unknown>> {
  const method = "Page.handleJavaScriptDialog";
  const assertAllowed = (): void => ctx.humanYield.assertCommandAllowed(tabId, method, params);
  assertAllowed();
  const runtime = ctx.attachedTabs.get(tabId);
  const asked = runtime?.pendingDialogs[0];
  const [tab, allowFileScheme] = await Promise.all([
    ctx.api.getTab(tabId),
    ctx.api.isAllowedFileSchemeAccess().catch(() => false),
  ]);
  assertAllowed();
  if (!tab || !runtime || ctx.attachedTabs.get(tabId) !== runtime || (sessionId && !runtime.childSessions.has(sessionId))) {
    throw new BridgeOperationError({ code: "tab_closed", message: `Tab ${tabId} is not attached.`, nothingSent: true });
  }
  const decision = ctx.urlGuard.checkTab(tab, { allowFileScheme, allowAboutBlank: true });
  if (!decision.allowed) {
    throw new BridgeOperationError({ code: decision.code, message: decision.message, nothingSent: true });
  }
  if (runtime.pendingDialogs[0] !== asked) {
    const message = "No dialog is showing that this answers: the page asks something else now.";
    throw new BridgeOperationError({ code: "cdp_error", message, nothingSent: true });
  }
  const titled = /checkout|payment/iu.test(tab.title ?? "") ? "payment" : null;
  const kind = classifySensitivePageUrl(tab.url) ?? titled ?? runtime.pendingDialogs.find((dialog) => dialog.pageKind)?.pageKind;
  if (kind) throw sensitiveSurfaceRefusal(kind);
  ctx.resetIdleTimer(runtime);
  try {
    return (await ctx.api.sendCommand(sessionId ? { tabId, sessionId } : { tabId }, method, params)) ?? {};
  } catch (err) {
    throw mapCdpCommandError(method, err);
  }
}
