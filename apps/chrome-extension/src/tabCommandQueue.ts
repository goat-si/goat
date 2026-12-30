// The commands of one tab, one after the other, and the lane beside them for the page's own questions.

import type { CommandExecContext } from "./debuggerCommandExec.ts";
import { mapCdpCommandError } from "./debuggerPolicy.ts";
import type { ClockAdapter } from "./nativePort.ts";
import { BridgeOperationError } from "./protocol.ts";
import { classifySensitivePageUrl, sensitiveSurfaceRefusal } from "./sensitiveSurface.ts";

/** Throws once nobody waits for the command any more. Checked before it starts and again before it is sent. */
export type AssertWanted = () => void;

export class TabCommandQueue {
  private readonly tails = new Map<number, Promise<void>>();
  private connection = 0;
  private readonly clock: ClockAdapter;

  constructor(clock: ClockAdapter) {
    this.clock = clock;
  }

  /** The host is gone: its waiting commands are never sent, not even when it comes back. */
  dropHostCommands(): void {
    this.connection += 1;
  }

  /** Runs after the tab's earlier work. A budget marks a host command, which is given up once that is spent. */
  run<T>(tabId: number, op: (assertWanted: AssertWanted) => Promise<T>, budgetMs?: number): Promise<T> {
    const connection = this.connection;
    const deadline = budgetMs === undefined ? undefined : this.clock.monoNow() + budgetMs;
    const assertWanted = (): void => {
      if (deadline === undefined) return;
      const disconnected = connection !== this.connection;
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
  for (const url of [tab.url, ...runtime.pendingDialogs.map((dialog) => dialog.url)]) {
    const kind = classifySensitivePageUrl(url);
    if (kind !== null) throw sensitiveSurfaceRefusal(kind);
  }
  ctx.resetIdleTimer(runtime);
  try {
    return (await ctx.api.sendCommand(sessionId ? { tabId, sessionId } : { tabId }, method, params)) ?? {};
  } catch (err) {
    throw mapCdpCommandError(method, err);
  }
}
