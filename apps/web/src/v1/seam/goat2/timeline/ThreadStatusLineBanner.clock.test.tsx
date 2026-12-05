// @vitest-environment jsdom
import { act, isValidElement } from "react";
import { createRoot } from "react-dom/client";
import { renderToString } from "react-dom/server";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { demoWorld } from "../../../../host/demoWorld";
import type { ThreadCard } from "../../../../host/wire";
import { loadWebLocale, setWebLocaleForTest } from "../../../../i18n/index";
import { useUiStateStore } from "../../uiStateStore";
import { useThreadStatusLineNode } from "./ThreadStatusLineBanner";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
let view: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
let renders: number;
let clockMinute: unknown;
const base = demoWorld().threads["t-mem"]!.card;
const active: ThreadCard = { ...base, settledOverride: "active", settledAt: null, snoozedUntil: null, lastSnoozeWakeAt: null, updatedAt: "2026-12-05T11:00:00Z", latestRunCompletedAt: null };

function Owner({ card }: { card: ThreadCard | null }) {
  renders++;
  const node = useThreadStatusLineNode({ card, client: null });
  clockMinute = isValidElement<{ clockMinute?: string }>(node) ? node.props.clockMinute : undefined;
  return <>{node}</>;
}
function draw(card: ThreadCard | null) { act(() => root.render(<Owner card={card} />)); }
function tick() { act(() => vi.advanceTimersByTime(60_000)); }

beforeEach(async () => {
  await loadWebLocale("en");
  setWebLocaleForTest("en");
  vi.useFakeTimers();
  vi.setSystemTime(new Date("2026-12-05T12:00:00Z"));
  useUiStateStore.setState({ threadLastVisitedAtById: {} });
  renders = 0;
  clockMinute = undefined;
  view = document.createElement("div");
  document.body.appendChild(view);
  root = createRoot(view);
});
afterEach(() => {
  act(() => root.unmount());
  view.remove();
  vi.restoreAllMocks();
  vi.useRealTimers();
  setWebLocaleForTest(null);
});

it("does not rerender the no-status owner on the minute and follows later status transitions", () => {
  draw(active);
  expect(view.querySelector('[data-chat-thread-status-line]')).toBeNull();
  const initialRenders = renders;
  tick();
  expect(renders).toBe(initialRenders);
  expect(view.querySelector('[data-chat-thread-status-line]')).toBeNull();

  const snoozed: ThreadCard = { ...active, status: "idle", snoozedUntil: "2026-12-05T12:03:00Z" };
  draw(snoozed);
  expect(view.textContent).toContain("Snoozed");
  expect(clockMinute).toBe("2026-12-05T12:01:00.000Z");
  expect(view.querySelector("button")?.disabled).toBe(true);
  tick();
  expect(clockMinute).toBe("2026-12-05T12:02:00.000Z");
  view.style.display = "none"; // The owner remains mounted while its timeline is offscreen.
  tick();
  view.style.display = "";
  expect(view.textContent).toContain("Woke from snooze");
  expect(clockMinute).toBeUndefined();
  act(() => view.querySelector("button")!.click());
  expect(view.querySelector('[data-chat-thread-status-line]')).toBeNull();

  draw({ ...active, settledOverride: "settled", settledAt: "2026-12-05T12:01:00Z" });
  expect(view.textContent).toContain(new Intl.RelativeTimeFormat("en", { style: "narrow", numeric: "always" }).format(-2, "minute"));
  expect(clockMinute).toBe("2026-12-05T12:03:00.000Z");
  tick();
  expect(view.textContent).toContain(new Intl.RelativeTimeFormat("en", { style: "narrow", numeric: "always" }).format(-3, "minute"));
  expect(clockMinute).toBe("2026-12-05T12:04:00.000Z");
  draw(active);
  const afterUnsubscribe = renders;
  tick();
  expect(renders).toBe(afterUnsubscribe);
});

it("shares a ticker, cleans up the last subscriber, and reopens at the current time", () => {
  const setIntervalSpy = vi.spyOn(window, "setInterval");
  const clearIntervalSpy = vi.spyOn(window, "clearInterval");
  const settled: ThreadCard = { ...active, settledOverride: "settled", settledAt: "2026-12-05T11:58:00Z" };
  act(() => root.render(<><Owner card={settled} /><Owner card={settled} /></>));
  expect(setIntervalSpy.mock.calls.filter(([, delay]) => delay === 60_000)).toHaveLength(1);
  act(() => root.render(<Owner card={settled} />));
  expect(clearIntervalSpy).not.toHaveBeenCalled();
  draw(null);
  expect(clearIntervalSpy).toHaveBeenCalledTimes(1);
  tick();
  draw(settled);
  expect(clockMinute).toBe("2026-12-05T12:01:00.000Z");
  expect(view.textContent).toContain(new Intl.RelativeTimeFormat("en", { style: "narrow", numeric: "always" }).format(-3, "minute"));
  draw(null);
  expect(clearIntervalSpy).toHaveBeenCalledTimes(2);
  setIntervalSpy.mockRestore();
  clearIntervalSpy.mockRestore();
});

it("renders on the server without starting a ticker", () => {
  const spy = vi.spyOn(window, "setInterval");
  expect(renderToString(<Owner card={active} />)).toBe("");
  expect(renderToString(<Owner card={{ ...active, settledOverride: "settled", settledAt: "2026-12-05T11:58:00Z" }} />)).toContain("Settled");
  expect(spy).not.toHaveBeenCalled();
  spy.mockRestore();
});
