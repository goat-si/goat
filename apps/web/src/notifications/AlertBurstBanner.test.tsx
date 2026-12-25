// @vitest-environment jsdom
import { act, useSyncExternalStore } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { ALERT_BURST_COUNT, alertBursts, botAlertSource, MUTE_MS } from "./alertBurst.ts";
import { AlertBurstBanner } from "./AlertBurstBanner.tsx";
import { MutedAlertRows } from "./MutedAlertRows.tsx";

vi.mock("gt-react", async (original) => ({ ...await original<typeof import("gt-react")>(), useGT: () => (value: string) => value, useMessages: () => (value: string) => value }));

const scout = botAlertSource("scout", "Scout");
let root: Root, box: HTMLDivElement;
// Each test on a day of its own: a dismissed offer stays away for ten minutes.
let day = 0;
function Page() {
  const burst = useSyncExternalStore(alertBursts.subscribe, alertBursts.get, alertBursts.get);
  return <><AlertBurstBanner burst={burst} now={Date.now} /><MutedAlertRows /></>;
}
beforeEach(async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"], now: Date.parse("2026-12-24T12:00:00Z") + day++ * 86_400_000 });
  setWebLocaleForTest("en");
  alertBursts.unmute(scout.key);
  box = document.body.appendChild(document.createElement("div"));
  root = createRoot(box);
  await act(async () => root.render(<Page />));
  await act(async () => { for (let i = 0; i < ALERT_BURST_COUNT; i++) alertBursts.record(scout, Date.now()); });
});
afterEach(async () => { await act(async () => root.unmount()); document.body.innerHTML = ""; alertBursts.unmute(scout.key); setWebLocaleForTest(null); vi.useRealTimers(); });
const click = (selector: string) => act(async () => { box.querySelector<HTMLElement>(selector)!.click(); });
const banner = () => box.querySelector("[data-alert-burst]");

it("mutes with one click, says until when, and unmutes with one more", async () => {
  expect(banner()?.getAttribute("role")).toBe("status");
  expect(banner()?.textContent).toContain("Scout sent 10 alerts in a minute.");
  await click("[data-alert-mute]");
  expect(banner()?.textContent).toMatch(/Scout is muted until .*Requests that need you still show without sound\./);
  expect(alertBursts.isMuted(scout.key, Date.now())).toBe(true);
  await click("[data-alert-unmute]");
  expect(alertBursts.isMuted(scout.key, Date.now())).toBe(false);
  expect(banner()).toBeNull();
});

it("lists the mute in Settings after the banner is dismissed, and unmutes from there", async () => {
  await click("[data-alert-mute]");
  await click("[data-alert-dismiss]");
  expect(banner()).toBeNull();
  expect(alertBursts.isMuted(scout.key, Date.now())).toBe(true);
  await click("[data-muted-alert]");
  expect(alertBursts.isMuted(scout.key, Date.now())).toBe(false);
  expect(box.querySelector("[data-muted-alert]")).toBeNull();
});

it("goes away when the mute ends", async () => {
  await click("[data-alert-mute]");
  await act(async () => { vi.advanceTimersByTime(MUTE_MS); });
  expect(banner()).toBeNull();
  expect(alertBursts.isMuted(scout.key, Date.now())).toBe(false);
});
