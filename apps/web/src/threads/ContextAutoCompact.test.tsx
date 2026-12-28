// @vitest-environment jsdom
// The Claude auto-compact window in the context usage popover: who sees it, what it writes and to which machine.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ServerProviderEntry } from "../providers/wire.ts";
import type { HostProviderPort } from "../providers/hostProviderPort.ts";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { ProvidersProvider } from "../providers/context.tsx";
import { formatAutoCompactWindow, savedAutoCompactWindow } from "../providers/AutoCompactPresets.tsx";
import { ContextUsageRing, contextUsageTone, summarizeContextUsage } from "./ContextUsageRing.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const remote = vi.hoisted(() => ({ client: {}, port: null as unknown, machines: [] as unknown[] }));
vi.mock("../host/HostProvider.tsx", async (original) => ({ ...(await original<object>()), useOptionalHostClient: () => remote.client }));
vi.mock("../providers/hostProviderPort.ts", async (original) => ({
  ...(await original<object>()),
  hostProviderPort: (_client: unknown, machine: unknown) => { remote.machines.push(machine); return remote.port; },
}));

const base = demoProviderEntries("2026-12-24T00:00:00Z");
const claude = (extra: Partial<ServerProviderEntry> = {}): ServerProviderEntry =>
  ({ ...base.find((entry) => entry.driver === "claudeAgent")!, displayName: "Work", config: [], ...extra });
const codex = base.find((entry) => entry.driver === "codex")!;
const USAGE = { usedTokens: 275_000, maxTokens: 1_000_000, autoCompactThreshold: 367_000, compactsAutomatically: true };

function fakePort(first: ServerProviderEntry[] | null, answer: (payload: unknown) => Promise<unknown> = async () => undefined) {
  const listeners = new Set<(list: ServerProviderEntry[]) => void>();
  let list = first;
  const dispose = vi.fn();
  const call = vi.fn((_method: string, payload: unknown) => answer(payload));
  const port = {
    subscribe: (listener: (next: ServerProviderEntry[]) => void) => { listeners.add(listener); if (list) listener(list); return () => listeners.delete(listener); },
    onRefused: () => () => {},
    watchState: () => () => {},
    dispose,
    call,
  } as unknown as HostProviderPort;
  return { port, call, dispose, publish: (next: ServerProviderEntry[]) => { list = next; for (const listener of listeners) listener(next); } };
}

let cleanup = () => {};
beforeEach(() => { remote.machines.length = 0; });
afterEach(() => { cleanup(); vi.useRealTimers(); });

function mount(port: HostProviderPort | null, props: Parameters<typeof ContextUsageRing>[0]) {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const render = (next: typeof props) => act(() => root.render(
    <ProvidersProvider port={port}>{createElement(ContextUsageRing, next)}</ProvidersProvider>,
  ));
  render(props);
  cleanup = () => { act(() => root.unmount()); host.remove(); cleanup = () => {}; };
  act(() => ring().click());
  return render;
}
const ring = () => document.querySelector<HTMLButtonElement>("[data-context-usage-btn]")!;
const popover = () => document.querySelector<HTMLElement>("[data-context-usage-popover]");
const preset = (id: string) => document.querySelector<HTMLButtonElement>('[data-auto-compact-preset="' + id + '"]')!;
const pressed = () => [...document.querySelectorAll('[data-auto-compact-preset][aria-pressed="true"]')].map((node) => node.textContent);
const note = () => document.querySelector("[data-context-auto-compact-note]")?.textContent;

describe("the saved window", () => {
  it("reads auto, a value, and an older host that only names the setting", () => {
    expect(savedAutoCompactWindow(claude())).toBeNull();
    expect(savedAutoCompactWindow(claude({ config: ["autoCompactWindow"], autoCompactWindow: 300_000 }))).toBe(300_000);
    expect(savedAutoCompactWindow(claude({ config: ["autoCompactWindow"] }))).toBe("unknown");
    expect([200_000, 1_000_000, 123_456].map(formatAutoCompactWindow)).toEqual(["200k", "1M", "123.5k"]);
  });

  it("turns amber close to compaction and stays neutral without a threshold", () => {
    const tone = (usedTokens: number, autoCompactThreshold?: number) =>
      contextUsageTone(summarizeContextUsage({ usedTokens, maxTokens: 1_000_000, ...(autoCompactThreshold ? { autoCompactThreshold } : {}) }));
    expect(tone(275_000, 367_000)).toBe("neutral");
    expect(tone(340_000, 367_000)).toBe("warning");
    expect(tone(340_000)).toBe("neutral");
    expect(tone(850_000)).toBe("warning");
    expect(tone(950_000)).toBe("danger");
  });
});

describe("the popover's auto-compact control", () => {
  it("shows for a Claude account only and puts the pin at the reported threshold", () => {
    const { port } = fakePort([claude({ config: ["autoCompactWindow"], autoCompactWindow: 400_000 }), codex]);
    const render = mount(port, { usage: USAGE, provider: claude() });
    expect(pressed()).toEqual(["400k"]);
    expect(popover()?.getAttribute("role")).toBe("dialog");
    expect(document.querySelector<HTMLElement>("[data-context-meter-pin]")?.style.insetInlineStart).toBe("36.7%");
    expect(popover()?.textContent).toContain("Auto-compacts at 367k (36.7%)");
    render({ usage: { usedTokens: 116_000, maxTokens: 272_000 }, provider: codex });
    expect(document.querySelector("[data-context-auto-compact]")).toBeNull();
    expect(document.querySelector("[data-context-meter-pin]")).toBeNull();
  });

  it("saves only this setting and says when the running chat picks it up", async () => {
    const entry = claude();
    const { port, call, publish } = fakePort([entry]);
    mount(port, { usage: USAGE, provider: entry });
    expect(note()).toBe("For all chats on this Claude account");
    await act(async () => preset("200000").click());
    expect(call).toHaveBeenCalledExactlyOnceWith("goat2.setProviderInstance", {
      instanceId: "claudeAgent", driver: "claudeAgent", enabled: entry.enabled, displayName: "Work", config: { autoCompactWindow: "200000" },
    });
    // The list can come after the answer: the pick stays until then.
    expect(pressed()).toEqual(["200k"]);
    act(() => publish([claude({ config: ["autoCompactWindow"], autoCompactWindow: 200_000 })]));
    expect(pressed()).toEqual(["200k"]);
    expect(note()).toContain("the next time Claude starts");
    // Closing keeps the note.
    act(() => document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })));
    act(() => ring().click());
    expect(note()).toContain("the next time Claude starts");
  });

  it("trusts a newer list over the pick, also from an older host that only names the setting", async () => {
    const { port, publish } = fakePort([claude()]);
    mount(port, { usage: USAGE, provider: claude() });
    await act(async () => preset("400000").click());
    expect(pressed()).toEqual(["400k"]);
    act(() => publish([claude({ config: ["autoCompactWindow"] })]));
    expect(pressed()).toEqual([]);
    expect(document.querySelector("[data-context-auto-compact-custom]")?.textContent).toBe("Configured");
    act(() => publish([codex]));
    expect(note()).toBe("This account is no longer available.");
  });

  it("shows a custom value as text, clears it with Auto, and promises nothing to a chat that has not run", async () => {
    const entry = claude({ config: ["autoCompactWindow"], autoCompactWindow: 300_000 });
    const { port, call } = fakePort([entry]);
    mount(port, { usage: null, provider: entry });
    expect(pressed()).toEqual([]);
    expect(document.querySelector("[data-context-auto-compact-custom]")?.textContent).toBe("300k");
    await act(async () => preset("auto").click());
    expect(call.mock.calls[0]![1]).toMatchObject({ config: { autoCompactWindow: null } });
    expect(note()).toBe("For all chats on this Claude account");
  });

  it("keeps the old value and shows the reason when the host refuses", async () => {
    const { port } = fakePort([claude()], async () => { throw new Error("The settings file is read-only."); });
    mount(port, { usage: USAGE, provider: claude() });
    await act(async () => preset("400000").click());
    expect(pressed()).toEqual(["Auto"]);
    expect(popover()?.querySelector('[role="alert"]')?.textContent).toContain("read-only");
  });

  it("writes to the chat's machine, only once that machine's own list is here", async () => {
    const local = fakePort([claude({ enabled: false, displayName: "This Mac" })]);
    const there = fakePort(null);
    remote.port = there.port;
    const machine = { nodeId: "node-b", name: "Studio" };
    mount(local.port, { usage: USAGE, provider: claude(), machine });
    expect(remote.machines).toEqual([machine]);
    expect(note()).toBe("Connecting to Studio…");
    await act(async () => preset("400000").click());
    expect(there.call).not.toHaveBeenCalled();
    act(() => there.publish([claude({ enabled: true, displayName: "Studio account" })]));
    await act(async () => preset("400000").click());
    expect(there.call.mock.calls[0]![1]).toMatchObject({ enabled: true, displayName: "Studio account", config: { autoCompactWindow: "400000" } });
    expect(local.call).not.toHaveBeenCalled();
  });

  it("keeps the other machine's connection until its answer, although the popover closed", async () => {
    let refuse = (_error: Error) => {};
    const there = fakePort([claude()], () => new Promise((_resolve, reject) => { refuse = reject; }));
    remote.port = there.port;
    mount(fakePort([]).port, { usage: USAGE, provider: claude(), machine: { nodeId: "node-b", name: "Studio" } });
    await act(async () => preset("400000").click());
    act(() => document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })));
    expect(popover()).toBeNull();
    expect(there.dispose).not.toHaveBeenCalled();
    await act(async () => refuse(new Error("The settings file is read-only.")));
    expect(there.dispose).toHaveBeenCalled();
    act(() => ring().click());
    expect(popover()?.querySelector('[role="alert"]')?.textContent).toContain("read-only");
    expect(pressed()).toEqual(["Auto"]);
  });

  it("shows the auto-compact control for any provider whose host entry advertises autoCompactWindow", async () => {
    const antigravity = {
      ...base.find((entry) => entry.driver === "antigravity")!,
      displayName: "AGY Work",
      config: ["autoCompactWindow"],
      autoCompactWindow: 400_000,
    };
    const { port, call } = fakePort([antigravity]);
    mount(port, { usage: USAGE, provider: antigravity });
    expect(document.querySelector("[data-context-auto-compact]")).not.toBeNull();
    expect(popover()?.getAttribute("role")).toBe("dialog");
    expect(pressed()).toEqual(["400k"]);
    await act(async () => preset("200000").click());
    expect(call).toHaveBeenCalledExactlyOnceWith("goat2.setProviderInstance", {
      instanceId: "antigravity",
      driver: "antigravity",
      enabled: antigravity.enabled,
      displayName: "AGY Work",
      config: { autoCompactWindow: "200000" },
    });
  });
});
