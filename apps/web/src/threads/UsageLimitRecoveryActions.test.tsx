// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { UsageLimitRecoveryActions, type UsageLimitRecoveryActionsProps } from "./UsageLimitRecoveryActions";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
afterEach(() => { vi.useRealTimers(); document.body.innerHTML = ""; });

function mount(overrides: Partial<UsageLimitRecoveryActionsProps> = {}) {
  const element = document.createElement("div"); document.body.append(element);
  const root = createRoot(element);
  const onChange = vi.fn<UsageLimitRecoveryActionsProps["onChange"]>().mockResolvedValue(undefined);
  const props: UsageLimitRecoveryActionsProps = { runId: "run", resetAt: "2030-01-01T00:00:10Z", recovery: undefined, snoozedUntil: null, supported: true, onChange, ...overrides };
  act(() => root.render(<UsageLimitRecoveryActions {...props} />));
  const click = (label: string) => {
    const button = [...element.querySelectorAll("button")].find((b) => b.textContent === label);
    expect(button).toBeDefined();
    act(() => button!.click());
  };
  return { element, root, onChange, click };
}
const recovery = { runId: "run", generation: 1, resetAt: "2030-01-01T00:00:10Z", autoResume: true, snooze: true, requestId: "r" };

it("dispatches actions and suppresses double submission while pending", async () => {
  vi.useFakeTimers(); vi.setSystemTime(new Date("2030-01-01T00:00:00Z"));
  let resolve!: () => void;
  const onChange = vi.fn(() => new Promise<void>((r) => { resolve = r; }));
  const view = mount({ onChange });
  view.click("Resume at reset");
  expect(view.element.querySelectorAll("button:disabled")).toHaveLength(2);
  act(() => view.element.querySelector("button")!.click());
  expect(onChange).toHaveBeenCalledOnce(); expect(onChange).toHaveBeenCalledWith("resume_at_reset");
  await act(async () => resolve());
  view.click("Snooze until reset"); expect(onChange).toHaveBeenLastCalledWith("snooze_until_reset");
  act(() => view.root.unmount());
});

it("uses actual recovery ownership and updates when the deadline passes", async () => {
  vi.useFakeTimers(); vi.setSystemTime(new Date("2030-01-01T00:00:00Z"));
  const view = mount({ recovery, snoozedUntil: recovery.resetAt });
  view.click("Cancel auto-resume"); await act(async () => {});
  expect(view.onChange).toHaveBeenCalledWith("cancel_auto_resume");
  view.click("Wake now"); await act(async () => {});
  expect(view.onChange).toHaveBeenCalledWith("wake_now");
  act(() => vi.advanceTimersByTime(10_000));
  expect(view.element.textContent).not.toContain("Wake now");
  expect(view.element.textContent).not.toContain("Snooze until reset");
  act(() => view.root.unmount());
  const later = mount();
  later.click("Resume now"); expect(later.onChange).toHaveBeenCalledWith("resume_now");
  await act(async () => {}); act(() => later.root.unmount());
});

it("shows request errors and hides stale, missing and unsupported states", async () => {
  vi.useFakeTimers(); vi.setSystemTime(new Date("2030-01-01T00:00:00Z"));
  const view = mount({ onChange: async () => { throw new Error("Host unavailable"); } });
  view.click("Resume at reset"); await act(async () => {});
  expect(view.element.querySelector('[role="alert"]')?.textContent).toContain("Host unavailable");
  act(() => view.root.unmount());
  for (const props of [{ supported: false }, { resetAt: null }, { recovery: { ...recovery, runId: "old" } }]) {
    const hidden = mount(props); expect(hidden.element.querySelectorAll("button")).toHaveLength(0); act(() => hidden.root.unmount());
  }
  const unrelated = mount({ recovery, snoozedUntil: "2030-01-01T00:01:00Z" });
  expect(unrelated.element.textContent).toContain("Snooze until reset");
  expect(unrelated.element.textContent).not.toContain("Wake now");
  act(() => unrelated.root.unmount());
});
