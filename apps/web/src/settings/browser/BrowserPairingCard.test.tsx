// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { BrowserPairingCard } from "./BrowserPairingCard.tsx";
import type { BrowserPairingStatus } from "./browserPairing.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let generation = 0;
let unmount = () => {};
afterEach(() => {
  unmount();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

const OFF: BrowserPairingStatus = {
  enabled: false, port: 17831, error: null, browsers: [], codeWaits: false, remote: { enabled: false, error: null },
};

/** A card on a host that answers with what `answer` returns for each request to the pairing route. */
async function show(answer: (action: Record<string, unknown> | null) => unknown | Promise<unknown>, remoteMachineId: string | null = null) {
  vi.useFakeTimers();
  window.history.replaceState(null, "", "/?host=ws://127.0.0.1:4242");
  const asked: string[] = [];
  vi.spyOn(globalThis, "fetch").mockImplementation(async (url, init) => {
    if (!String(url).includes("/chrome-bridge/ws")) return Response.json({}, { status: 500 });
    asked.push(String(url));
    const reply = await answer(init?.body ? JSON.parse(String(init.body)) : null);
    return Response.json(reply, { status: "enabled" in (reply as object) ? 200 : 501 });
  });
  const container = document.body.appendChild(document.createElement("div"));
  const root = createRoot(container);
  const settle = (ms = 0) => act(() => vi.advanceTimersByTimeAsync(ms));
  await act(async () =>
    root.render(createElement(BrowserPairingCard, { remoteMachineId, isAllEnvironments: false, hostAvailable: true, scopeGeneration: (generation += 1) })),
  );
  await settle();
  unmount = () => {
    act(() => root.unmount());
    container.remove();
  };
  const press = async (name: string) => {
    const button = [...container.querySelectorAll("button")].find((one) => (one.getAttribute("aria-label") ?? one.textContent) === name);
    expect(button, name).toBeDefined();
    await act(async () => button!.click());
    await settle();
  };
  const codeState = () => container.querySelector("[data-browser-pairing-code]")?.getAttribute("data-browser-pairing-code");
  return { container, press, settle, asked, codeState };
}

it("shows a code while it works, says how it ended, and removes a browser", async () => {
  let host = OFF;
  const actions: unknown[] = [];
  const { container, press, settle, codeState } = await show((action) => {
    if (action !== null) actions.push(action);
    if (action?.action === "enable") host = { ...host, enabled: true };
    if (action?.action === "remove") host = { ...host, browsers: [] };
    if (action?.action !== "pair") return host;
    host = { ...host, codeWaits: true };
    return { ...host, pairing: { code: "ABC234" } };
  });
  expect(container.textContent).not.toContain("Pair a browser");
  await press("Allow pairing by code");
  expect(codeState()).toBe("");
  await press("Pair a browser");
  expect([codeState(), container.textContent]).toEqual(["waits", expect.stringContaining("ABC234")]);

  host = { ...host, codeWaits: false };
  await settle(3_000);
  expect(codeState(), "the pairing may still be saved").toBe("waits");
  await settle(1_500);
  expect(codeState()).toBe("ended");
  expect(container.textContent).not.toContain("ABC234");

  await press("New code");
  host = { ...host, codeWaits: false, browsers: [{ id: "b1", profileKey: "chrome:01234567", pairedAtMs: Date.UTC(2026, 0, 2) }] };
  await settle(1_500);
  expect(codeState()).toBe("paired");
  await act(async () => container.querySelector<HTMLButtonElement>("[data-paired-browser] button")!.click());
  await settle();
  expect(container.querySelector("[data-paired-browser]")).toBeNull();
  expect([codeState(), document.activeElement?.id]).toEqual(["", "browser-pairing"]);
  expect(actions).toEqual([{ action: "enable" }, { action: "pair" }, { action: "pair" }, { action: "remove", id: "b1" }]);
});

it("keeps what the person did over an older reading, and names another machine's limit", async () => {
  let release = (_: unknown) => {};
  let reads = 0;
  const on = { ...OFF, enabled: true, error: "in use" };
  const { container, press, settle } = await show((action) => {
    if (action !== null) return on;
    return ++reads === 2 ? new Promise((resolve) => (release = resolve)) : OFF;
  });
  await settle(5_000);
  await press("Allow pairing by code");
  release(OFF);
  await settle();
  expect(container.querySelector('[role="switch"]')?.getAttribute("aria-checked")).toBe("true");
  expect(container.querySelector("[data-browser-pairing-port-error]")?.textContent).toContain("17831");
  unmount();

  const there = await show(() => ({ error: { code: "local_only", message: "raw" } }), "mac-studio");
  expect(there.asked[0]).toContain("?machine=mac-studio");
  expect(there.container.querySelector("[data-browser-pairing-problem]")?.textContent).toContain("Open GOAT on that machine");
  expect(there.container.querySelector<HTMLButtonElement>('[role="switch"]')?.disabled).toBe(true);
});
