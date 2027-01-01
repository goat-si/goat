// Active-tab observation and redacted `active_tab.changed` emission for local sidebar preview.
// Emits zero frames while no preview viewer is subscribed.

import type { DebuggerManager } from "./debugger.ts";
import type { NativePortManager } from "./nativePort.ts";
import { PROTOCOL_VERSION, type ActiveTabChangedFrame } from "./protocol.ts";
import { classifySensitivePageUrl } from "./sensitiveSurface.ts";
import type { TabLifecycleManager } from "./tabLifecycle.ts";
import type { UrlGuard } from "./urlGuard.ts";

export interface ActiveTabTrackerDeps {
  readonly api: ChromeGlobalApi;
  readonly urlGuard: UrlGuard;
  readonly debuggerManager: DebuggerManager;
  readonly tabLifecycle: TabLifecycleManager;
  readonly nativePort: NativePortManager;
  readonly isFileSchemeAllowed: () => boolean;
}

function redactSingleUrl(raw: string): { readonly url?: string; readonly sensitive?: boolean } {
  try {
    const parsed = new URL(raw);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
      return { url: `${parsed.protocol}//`, sensitive: true };
    }
    const sensitive = classifySensitivePageUrl(raw) !== null;
    return { url: `${parsed.origin}${parsed.pathname}`, ...(sensitive ? { sensitive: true } : {}) };
  } catch {
    return { sensitive: true };
  }
}

export function redactActiveTabMetadata(tab: chrome.tabs.Tab): {
  readonly url?: string;
  readonly sensitive?: boolean;
} {
  if (tab.incognito) {
    return { sensitive: true };
  }
  const committed = (tab.url ?? "").trim();
  const pending = (tab.pendingUrl ?? "").trim();
  // Fail closed if EITHER the painted committed URL or the pending navigation URL is sensitive/internal.
  const committedMeta = committed.length > 0 ? redactSingleUrl(committed) : undefined;
  const pendingMeta = pending.length > 0 ? redactSingleUrl(pending) : undefined;
  if (committedMeta?.sensitive || pendingMeta?.sensitive) {
    return {
      ...(committedMeta?.url !== undefined
        ? { url: committedMeta.url }
        : pendingMeta?.url !== undefined
          ? { url: pendingMeta.url }
          : {}),
      sensitive: true,
    };
  }
  return committedMeta ?? pendingMeta ?? {};
}

export class ActiveTabTracker {
  private lastFrameKey: string | null = null;
  private followOpEpoch = 0;
  private readonly deps: ActiveTabTrackerDeps;

  constructor(deps: ActiveTabTrackerDeps) {
    this.deps = deps;
  }

  reset(): void {
    this.followOpEpoch += 1;
    this.lastFrameKey = null;
  }

  bindListeners(readyPromise: Promise<void>, onWindowsChanged: () => void): void {
    this.deps.api.tabs.onActivated?.addListener((activeInfo) => {
      void readyPromise.then(() => this.onTabActivated(activeInfo.tabId));
    });
    this.deps.api.windows.onFocusChanged?.addListener((windowId) => {
      onWindowsChanged();
      void readyPromise.then(() => this.onWindowFocused(windowId));
    });
  }

  async setFollowActive(enabled: boolean): Promise<Record<string, unknown>> {
    const epoch = ++this.followOpEpoch;
    this.lastFrameKey = null;
    if (!enabled) {
      await this.deps.debuggerManager.setFollowActivePreview(false);
      return { enabled: false };
    }
    const tabs = await this.deps.api.tabs
      .query({ active: true, lastFocusedWindow: true })
      .catch(() => []);
    if (epoch !== this.followOpEpoch) return { enabled: false };
    const activeTab =
      tabs[0] ?? (await this.deps.api.tabs.query({ active: true }).catch(() => []))[0];
    if (epoch !== this.followOpEpoch) return { enabled: false };
    if (!activeTab || activeTab.id === undefined) {
      await this.deps.debuggerManager.setFollowActivePreview(true, null);
      return { enabled: true };
    }
    const frame = await this.buildAndSync(activeTab, this.deps.isFileSchemeAllowed(), true, epoch);
    if (epoch !== this.followOpEpoch) return { enabled: false };
    return {
      enabled: true,
      activeTab: {
        tabId: frame.tabId,
        windowId: frame.windowId,
        ...(frame.url !== undefined ? { url: frame.url } : {}),
        ...(frame.status !== undefined ? { status: frame.status } : {}),
        ...(frame.sensitive === true ? { sensitive: true } : {}),
        ...(frame.incognito === true ? { incognito: true } : {}),
      },
    };
  }

  async onTabUpdated(tabId: number, tab: chrome.tabs.Tab, allowFile: boolean): Promise<void> {
    if (!this.deps.debuggerManager.hasActivePreviewViewers()) return;
    if (tab.active && this.deps.debuggerManager.isFollowActiveEnabled()) {
      await this.observe(tab, allowFile);
      return;
    }
    if (
      this.deps.debuggerManager.isPassiveMirrored(tabId) &&
      !this.deps.tabLifecycle.getTrackedTabIds().has(tabId)
    ) {
      const redacted = redactActiveTabMetadata(tab);
      this.deps.nativePort.sendFrame({
        v: PROTOCOL_VERSION,
        t: "tab.updated",
        tabId,
        ...(redacted.url !== undefined ? { url: redacted.url } : {}),
        ...(tab.status !== undefined ? { status: tab.status } : {}),
        ...(redacted.sensitive === true ? { sensitive: true } : {}),
        discarded: tab.discarded === true,
      });
    }
  }

  async onTabActivated(tabId: number): Promise<void> {
    if (!this.deps.debuggerManager.hasActivePreviewViewers()) return;
    const tab = await this.deps.api.tabs.get(tabId).catch(() => null);
    if (tab) await this.observe(tab, this.deps.isFileSchemeAllowed());
  }

  async onWindowFocused(windowId: number): Promise<void> {
    if (!this.deps.debuggerManager.hasActivePreviewViewers()) return;
    if (typeof windowId !== "number" || windowId < 0) return;
    const tabs = await this.deps.api.tabs.query({ active: true, windowId }).catch(() => []);
    if (tabs[0]) await this.observe(tabs[0], this.deps.isFileSchemeAllowed());
  }

  private async observe(tab: chrome.tabs.Tab, allowFileScheme: boolean): Promise<void> {
    if (!this.deps.debuggerManager.hasActivePreviewViewers() || tab.id === undefined) return;
    const frame = await this.buildAndSync(tab, allowFileScheme, false);
    const dedupeKey = JSON.stringify([
      frame.tabId,
      frame.windowId,
      frame.url ?? "",
      frame.status ?? "",
      frame.sensitive === true,
      frame.incognito === true,
    ]);
    if (dedupeKey === this.lastFrameKey) return;
    this.lastFrameKey = dedupeKey;
    this.deps.nativePort.sendFrame(frame);
  }

  private async buildAndSync(
    tab: chrome.tabs.Tab,
    allowFileScheme: boolean,
    enabling: boolean,
    expectedEpoch?: number,
  ): Promise<ActiveTabChangedFrame> {
    const tabId = tab.id ?? -1;
    const redacted = redactActiveTabMetadata(tab);
    const urlCheck =
      tab.incognito || redacted.sensitive
        ? { allowed: false }
        : this.deps.urlGuard.checkTab(tab, { allowFileScheme, allowAboutBlank: true });
    const isSensitive = redacted.sensitive === true || !urlCheck.allowed;
    const nextFollowTabId = !tab.incognito && !isSensitive && tab.discarded !== true ? tabId : null;
    if (enabling) {
      if (expectedEpoch === undefined || expectedEpoch === this.followOpEpoch) {
        await this.deps.debuggerManager.setFollowActivePreview(true, nextFollowTabId);
      }
    } else if (this.deps.debuggerManager.isFollowActiveEnabled()) {
      await this.deps.debuggerManager.switchFollowActiveTab(nextFollowTabId);
    }
    return {
      v: PROTOCOL_VERSION,
      t: "active_tab.changed",
      tabId,
      windowId: tab.windowId,
      ...(redacted.url !== undefined ? { url: redacted.url } : {}),
      ...(tab.status !== undefined ? { status: tab.status } : {}),
      ...(isSensitive ? { sensitive: true } : {}),
      ...(tab.incognito ? { incognito: true } : {}),
    };
  }
}
