// An agent's tab.reload() (live retro 2026-12-11). The guest reloads itself (AutomationTabSource.reload:
// webContents.reload / reloadIgnoringCache) and the receipt waits, bounded, for the commit. A CDP Page.reload is never
// used: on a <webview> guest it reloads the embedding window and destroys the guest, which left the tab listed as
// loaded with no live page and every later read answering tab_closed.
import { createDocIdentityReader } from "./AutomationSecretFence.ts";
import { DispatchExpiredError, refusal, relayDeadlinePassed, type AgentTabRef, type AutomationReceipt } from "./AutomationPort.ts";
import type { ActionContext } from "./AutomationActions.ts";

export function createReloadActions(ctx: ActionContext): {
  reload(requestId: string, ref: AgentTabRef, options?: { readonly ignoreCache?: boolean; readonly deadlineAt?: number }): Promise<AutomationReceipt>;
} {
  const readDoc = createDocIdentityReader(ctx.tabs);
  const learnDoc = async (runtimeTabId: string) => {
    if (ctx.fence.hasTabFence(runtimeTabId)) await ctx.fence.learnCurrentDoc(runtimeTabId, readDoc);
  };
  return {
    async reload(requestId, ref, options) {
      const checked = ctx.live(ref);
      if ("kind" in checked) return checked;
      const reloadTab = ctx.tabs.reload;
      if (!reloadTab) return refusal("unavailable", "Reload is not wired on this desktop build.");
      const deadlineAt = options?.deadlineAt;
      const ignoreCache = options?.ignoreCache === true;
      return ctx.effect(
        requestId,
        `reload|${ref.tabId}|${ignoreCache}`,
        ref,
        async () => {
          await learnDoc(ref.tabId);
          // A cancel or the deadline can land while the document is read: check again before the tab reloads.
          if (relayDeadlinePassed(requestId, deadlineAt)) throw new DispatchExpiredError();
          let notSent = false;
          try {
            await reloadTab(ref.tabId, ignoreCache, deadlineAt, () => ctx.agentTabs.get(ref.tabId)?.generation === ref.generation);
          } catch (error) {
            // The deadline passed before the guest reloaded: the document is the same one.
            notSent = error instanceof DispatchExpiredError;
            throw error;
          } finally {
            // A reload commits a new document at the same URL (the state listener only counts URL changes), possibly
            // after the bounded wait gave up: earlier element references and observation diffs belong to the old one.
            const tab = ctx.agentTabs.get(ref.tabId);
            const state = ctx.tabs.state(ref.tabId);
            if (!notSent && tab !== undefined && !tab.closed && tab.generation === ref.generation && state !== null) {
              tab.surfaceGeneration += 1;
              ctx.emitState(ref.tabId, tab, state);
            }
            await learnDoc(ref.tabId);
          }
        },
        deadlineAt,
      );
    },
  };
}
