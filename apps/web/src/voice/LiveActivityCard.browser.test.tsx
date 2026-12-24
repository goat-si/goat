// The approval card of a host job in real Chromium with GOAT 2 tokens (Light & Dark): the exact text, however long,
// stays readable inside the card, and both answers stay reachable.
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import "./liveVoicePanel.css";
import "../i18n/groups/liveVoiceOrb.ts";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import type { LiveV2ServerFrame } from "@goat2/contracts-rs";
import golden from "../../../../crates/goat2-client-core/tests/fixtures/live-v2-approval.json";
import { LiveActivityCard } from "./LiveActivityCard";
import { dispatchLiveTimeline, liveTimelineNow, resetLiveTimeline } from "./liveVoiceTimeline";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const SHOT_DIR = "../../../../.vitest/live-voice-shots";
const frame = golden.withApproval as unknown as LiveV2ServerFrame & { payload: { jobId: string; approval: { text: string } } };

let root: Root | null = null;
let host: HTMLElement | null = null;
afterEach(() => {
  if (root) act(() => root?.unmount());
  host?.remove();
  root = host = null;
  resetLiveTimeline();
  document.documentElement.classList.remove("dark");
});

for (const theme of ["light", "dark"] as const) {
  it(theme + ": a host job shows the whole text it would send, with both answers in reach", async () => {
    await page.viewport(420, 420);
    document.documentElement.classList.toggle("dark", theme === "dark");
    document.documentElement.style.colorScheme = theme;
    resetLiveTimeline({ sessionId: frame.sessionId, epoch: frame.epoch, scopeRevision: frame.scopeRevision });
    dispatchLiveTimeline({ kind: "frame", frame, atMs: liveTimelineNow() });
    host = document.createElement("div");
    host.style.cssText = "width:372px;padding:24px;background:var(--surface-well);color:var(--fg-primary);font:14px system-ui";
    document.body.appendChild(host);
    root = createRoot(host);
    act(() => root?.render(createElement(LiveActivityCard, { id: frame.payload.jobId, spin: false, onPreviewThread: vi.fn() })));
    // The transcript commits in steps.
    await expect.poll(() => host?.querySelector("[data-live-voice-confirm-text]")).toBeTruthy();
    const text = host.querySelector<HTMLElement>("[data-live-voice-confirm-text]")!;
    expect(text.textContent).toBe(frame.payload.approval.text);
    expect(text.scrollWidth).toBeLessThanOrEqual(text.clientWidth);
    const card = host.querySelector<HTMLElement>("[data-live-activity]")!.getBoundingClientRect();
    for (const button of host.querySelectorAll<HTMLElement>(".goat2-live-actions button")) {
      expect(button.getBoundingClientRect().right).toBeLessThanOrEqual(card.right);
    }
    expect(host.querySelectorAll(".goat2-live-actions button")).toHaveLength(2);
    await page.elementLocator(host).screenshot({ path: SHOT_DIR + "/host-approval-" + theme + ".png" });
  });
}
