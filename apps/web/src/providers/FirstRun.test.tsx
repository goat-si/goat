// @vitest-environment jsdom
// Settings > Providers with nothing added: always a way on, and no provider dropped without a word.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import type { ServerProviderEntry } from "./wire.ts";

const state = vi.hoisted(() => ({ call: vi.fn(), toast: vi.fn() }));
vi.mock("./context.tsx", async (original) => ({ ...(await original<typeof import("./context.tsx")>()), useProviderCall: () => state.call }));
vi.mock("../components/ui/toast.tsx", () => ({ toastManager: { add: state.toast } }));
import { FirstRun } from "./FirstRun.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
let cleanup = () => {};
beforeEach(() => {
  setWebLocaleForTest("en");
  state.call.mockReset().mockResolvedValue({});
  state.toast.mockReset();
});
afterEach(() => {
  cleanup();
  setWebLocaleForTest(null);
});

const found = (driver: string) => ({
  instanceId: driver, driver, enabled: false, capabilities: {},
  probe: { installed: true, version: "1.0.0", status: "ready", auth: { status: "authenticated" }, models: [], checkedAt: "2026-12-24T00:00:00Z" },
}) as unknown as ServerProviderEntry;

function show(entries: ServerProviderEntry[]) {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  const onAdded = vi.fn();
  act(() => root.render(<FirstRun entries={entries} keptOff={[]} hidden={[]} onAdded={onAdded} onBrowse={() => {}} />));
  const press = async (label: string) => {
    const button = [...host.querySelectorAll("button")].find((b) => b.textContent === label);
    if (!button) throw new Error("no " + label + " in " + host.textContent);
    await act(async () => button.click());
  };
  return { host, onAdded, press };
}

it("checks again when nothing was found, and says when that failed", async () => {
  const { host, press } = show([]);
  state.call.mockRejectedValueOnce(new Error("Not connected to the host."));
  await press("Check again");
  expect(state.call).toHaveBeenCalledWith("server.refreshProviders", {});
  expect(host.textContent).toContain("Not connected to the host.");
});

it("adds what it can, goes on to it, and names what was refused", async () => {
  state.call.mockImplementation((_method: string, body: { instanceId: string }) => (body.instanceId === "codex" ? Promise.reject(new Error("refused")) : Promise.resolve({})));
  const { onAdded, press } = show([found("codex"), found("claudeAgent")]);
  await press("Add all 2");
  expect(state.call).toHaveBeenCalledTimes(2);
  expect(onAdded).toHaveBeenCalledExactlyOnceWith("claudeAgent");
  expect(state.toast).toHaveBeenCalledExactlyOnceWith({ type: "error", title: "Couldn't add Codex", description: "refused" });
});

it("stays with the reason when nothing could be added", async () => {
  state.call.mockRejectedValue(new Error("refused"));
  const { host, onAdded, press } = show([found("codex")]);
  await press("Add");
  expect(onAdded).not.toHaveBeenCalled();
  expect(host.textContent).toContain("refused");
});
