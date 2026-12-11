// Refreshes the thread's masking memory with the page's current secret field values (and cookies) before a read whose
// result may carry page text: evaluate, waitForFunction and tab.pdf all run it, so a secret the page shows now is masked
// (or, for a PDF, refuses the print) even if no observe() saw it yet.
import { isSensitiveField } from "@goat2/secret-redaction";
import type { DesktopPreviewTabState } from "../previewContracts.ts";
import { refusal, type AgentTabRef, type AutomationRefusal } from "./AutomationPort.ts";
import type { AutomationTabSource } from "./AutomationPortsContract.ts";
import type { createDeliverySessions } from "./DeliverySession.ts";
import { liveOriginOf } from "./AutomationSecretFence.ts";
import { buildObservationDraft } from "./ObservationDraftBuilder.ts";

export function createSecretRefresher(ctx: {
  readonly threadKey: string;
  readonly tabs: Pick<AutomationTabSource, "observeSources">;
  readonly sessions: ReturnType<typeof createDeliverySessions>;
  readonly live: (ref: AgentTabRef) => { readonly tab: { readonly surfaceGeneration: number }; readonly state: DesktopPreviewTabState } | AutomationRefusal;
}): (ref: AgentTabRef) => Promise<AutomationRefusal | null> {
  return async (ref) => {
    const sources = await ctx.tabs.observeSources(ref.tabId);
    if (sources === "devtools_open") return refusal("devtools_open", "DevTools holds this tab's debugger.");
    if (sources === "unavailable") return refusal("unavailable", "The page secrets could not be read for masking; try again.");
    if (sources === null) return refusal("tab_closed", `Tab ${ref.tabId} has no live page.`);
    const stillLive = ctx.live(ref);
    if ("kind" in stillLive) return stillLive;
    const { sensitiveValues } = buildObservationDraft({
      ref,
      surfaceGeneration: stillLive.tab.surfaceGeneration,
      title: sources.title,
      snapshot: sources.snapshot,
      ax: sources.ax,
      frameTree: sources.frameTree,
      isSensitiveField,
    });
    const origin = liveOriginOf(stillLive.state, null);
    if (!ctx.sessions.remember(ctx.threadKey, sensitiveValues, sources.cookies, { tabId: ref.tabId, ...(origin ? { origin } : {}) })) {
      return refusal("redaction_history_lost", "The masking memory for this thread exceeded its bounds.");
    }
    return null;
  };
}
