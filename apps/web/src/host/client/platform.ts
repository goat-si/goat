// The browser platform of the host client core (@goat2/client hostClient/platform.ts): the browser's timers, animation
// frames and visibility, the perf hook, send traces, the page's HTTP base, the web provider sanitizer, webT copy, the
// bot rows the UI already indexes, the computer use stop event and the console. Each member looks its global or module
// up when it is called, so fake timers and stubs a test installs later are seen.
import type { HostClientPlatform } from "@goat2/client";
import { getWebLocale } from "../../i18n/index.ts";
import { sanitizeProviderEntries } from "../../providers/sanitize.ts";
import { hostHttpBase } from "../hostHttpBase.ts";
import { goat2PerfHook } from "../perfHook.ts";
import { remoteProviderFlowsOutdatedError } from "../remoteSettingsFeeds.ts";
import { remoteThreadContextUnsupportedError } from "../remoteThreadContextCapability.ts";
import { recordCardsReset, recordSendTrace, sendTraceDigest } from "../sendTrace.ts";
import { botRows } from "../store.ts";

export const browserHostClientPlatform: HostClientPlatform = {
  timers: { setTimeout: (run, ms) => setTimeout(run, ms), clearTimeout: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>) },
  queueMicrotask: (run) => queueMicrotask(run),
  hasAnimationFrames: () => typeof requestAnimationFrame === "function",
  requestAnimationFrame: (run) => requestAnimationFrame(run),
  cancelAnimationFrame: (handle) => { if (typeof cancelAnimationFrame === "function") cancelAnimationFrame(handle); },
  documentHidden: () => typeof document !== "undefined" && document.visibilityState === "hidden",
  perfHook: () => goat2PerfHook(),
  monotonicNow: () => performance.now(),
  recordSendTrace: (event) => recordSendTrace(event),
  sendTraceDigest: (id) => sendTraceDigest(id),
  recordCardsReset: (count, machineNodeId) => recordCardsReset(count, machineNodeId),
  hostHttpBase: () => hostHttpBase(),
  sanitizeProviders: (raw) => sanitizeProviderEntries(raw),
  remoteThreadContextError: (records, supported) => remoteThreadContextUnsupportedError(records, supported, getWebLocale()),
  remoteProviderFlowsOutdatedError: (machine) => remoteProviderFlowsOutdatedError(machine),
  botSessionThreadId: (state, botId) => botRows(state).find((row) => row.botId === botId)?.threadId ?? null,
  computerUseStopped: (reason) => {
    if (typeof window !== "undefined") window.dispatchEvent(new CustomEvent("goat2:cua-emergency-stop", { detail: { reason } }));
  },
  warn: (...args) => console.warn(...args),
  error: (...args) => console.error(...args),
};
