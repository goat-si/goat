// @vitest-environment jsdom
// Every provider state in the welcome ends in one thing to do, in its own row.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";

const state = vi.hoisted(() => ({ entries: [] as unknown[], call: vi.fn(), save: vi.fn(), client: {} }));
vi.mock("../host/HostProvider.tsx", () => ({ useClient: () => state.client }));
vi.mock("../providers/context.tsx", async (original) => ({
  ...(await original<typeof import("../providers/context.tsx")>()),
  useProviderEntries: () => state.entries,
  useProviderFeed: () => ({ status: "live", refusal: null }),
  useProviderCall: () => state.call,
}));
vi.mock("../providers/ProviderDetail.tsx", () => ({ ProviderDetail: ({ entry }: { entry: { instanceId: string } }) => <div data-detail={entry.instanceId} /> }));
vi.mock("./welcomeSettings.ts", () => ({ setWelcomeDefault: state.save, readWelcomeSettings: () => Promise.resolve({ ok: true, value: {} }) }));
import { WelcomeProviders } from "./WelcomeProviders.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
let cleanup = () => {};
beforeEach(() => {
  setWebLocaleForTest("en");
  state.call.mockReset().mockResolvedValue({});
  state.save.mockReset().mockResolvedValue({ ok: true, value: {} });
});
afterEach(() => {
  cleanup();
  setWebLocaleForTest(null);
  vi.unstubAllGlobals();
});

const provider = (probe: object, extra: object = {}) => ({
  instanceId: "codex", driver: "codex", enabled: true, capabilities: {}, setup: { canAuthenticate: true, canInstall: true }, ...extra,
  probe: { installed: true, version: "1.0.0", status: "ready", auth: { status: "authenticated" }, models: [{ slug: "model-a" }], checkedAt: "2026-12-24T00:00:00Z", ...probe },
});

async function show(...entries: object[]) {
  state.entries = entries;
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  await act(async () => root.render(<WelcomeProviders onContinue={() => {}} />));
  const row = host.querySelector<HTMLElement>('[data-welcome-provider-driver="codex"]');
  if (!row) throw new Error("no Codex row");
  const press = async (label: string) => {
    const button = [...row.querySelectorAll("button")].find((b) => b.textContent === label);
    if (!button) throw new Error("no " + label + " in " + row.textContent);
    await act(async () => button.click());
  };
  return { host, row, press };
}

it("offers a ready provider that cannot report its sign-in as the default, and says when the sign-in is checked", async () => {
  const { host, row } = await show(provider({ auth: { status: "unknown", loginState: "signed_in" } }));
  expect(row.dataset.welcomeStep).toBe("ready_unverified");
  expect(row.textContent).toContain("GOAT checks the sign-in on first use");
  expect(row.textContent).not.toContain("Connected");
  await act(async () => [...host.querySelectorAll("button")].find((b) => b.textContent === "Use as default and continue")!.click());
  expect(state.save).toHaveBeenCalledWith(state.client, { instanceId: "codex", model: "model-a" });
});

it("turns a switched-off provider back on, with what the host stores for it", async () => {
  const { press } = await show(provider({ status: "disabled", version: null, models: [], auth: { status: "unknown" } }, { enabled: false, displayName: "Work" }));
  await press("Turn on");
  expect(state.call).toHaveBeenCalledWith("goat2.setProviderInstance", { instanceId: "codex", driver: "codex", enabled: true, displayName: "Work" });
});

it("says why a broken provider cannot start and reinstalls it", async () => {
  const { row, press } = await show(provider({ status: "error", auth: { status: "unknown" }, message: "codex exited with code 1" }));
  expect(row.textContent).toContain("Needs repair");
  expect(row.textContent).toContain("codex exited with code 1");
  await press("Reinstall");
  expect(state.call).toHaveBeenCalledWith("providerInstall.start", { instanceId: "codex" });
});

it.each([
  ["installing", { installed: false, version: null, cli: "missing", status: "error", auth: { status: "unknown" }, models: [] }, "npm install -g @openai/codex@latest"],
  ["repairing", { status: "error", auth: { status: "unknown" } }, "npm install -g @openai/codex@latest"],
  ["signing in", { auth: { status: "unauthenticated" } }, "codex login"],
])("shows the command and a recheck in the row when %s needs a terminal", async (_what, probe, command) => {
  const writeText = vi.fn().mockResolvedValue(undefined);
  vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
  const { row, press } = await show(provider(probe, { setup: { canAuthenticate: false, canInstall: false } }));
  expect(row.querySelector("code")?.textContent).toBe(command);
  await press("Copy command");
  expect(writeText).toHaveBeenCalledWith(command);
  await press("Check again");
  expect(state.call).toHaveBeenCalledWith("server.refreshProviders", { instanceId: "codex" });
});

it("checks again from the row when the check could not tell", async () => {
  const { row, press } = await show(provider({ status: "error", version: null, models: [], auth: { status: "unknown" }, message: "The check timed out." }));
  expect(row.textContent).toContain("Couldn't check");
  expect(row.textContent).toContain("The check timed out.");
  expect(row.textContent, "the host does not know that").not.toContain("Installed");
  state.call.mockRejectedValueOnce(new Error("Not connected to the host."));
  await press("Check again");
  expect(row.querySelector('[role="alert"]')?.textContent).toContain("Not connected to the host.");
});

it("says when a reinstall failed, not only what was wrong before", async () => {
  const { row } = await show(provider({ status: "error", auth: { status: "unknown" }, message: "codex exited with code 1" }, { install: { driver: "codex", operationId: "op", phase: "failed", downloadedBytes: 0, totalBytes: null, version: null, installedVersion: null, canRemove: false, message: "The download stopped." } }));
  expect(row.textContent).toContain("The download stopped.");
  expect(row.textContent, "a later check can find another fault").toContain("codex exited with code 1");
});

it("keeps the details within reach where neither a command nor a guide is known", async () => {
  const opencode = provider({ auth: { status: "unauthenticated" }, message: "Check the server URL and password." }, { instanceId: "opencode", driver: "opencode", setup: { canAuthenticate: false, canInstall: false, documentationUrl: "https://opencode.example/docs" } });
  const { host } = await show(opencode);
  const row = host.querySelector<HTMLElement>('[data-welcome-provider-driver="opencode"]');
  expect(row?.dataset.welcomeStep).toBe("sign_in_manual");
  expect(row?.textContent).toContain("Check the server URL and password.");
  expect(row?.querySelector("a")?.getAttribute("href")).toBe("https://opencode.example/docs");
  await act(async () => [...(row?.querySelectorAll("button") ?? [])].find((b) => b.textContent === "Set up")?.click());
  expect(host.querySelector('[data-detail="opencode"]')).not.toBeNull();
});

it("offers both a sign-in and a recheck when the check could not tell about the account", async () => {
  const { row, press } = await show(provider({ status: "warning", models: [], auth: { status: "unknown" }, message: "Account access is not checked yet." }));
  expect(row.textContent).toContain("Account access is not checked yet.");
  expect(row.textContent).not.toContain("Sign in needed");
  await press("Check again");
  expect(state.call).toHaveBeenCalledWith("server.refreshProviders", { instanceId: "codex" });
  await press("Connect");
  expect(state.call).toHaveBeenCalledWith("providerAuth.start", { instanceId: "codex" });
});

it("prefers a confirmed sign-in for the default over one that is not confirmed", async () => {
  const { host } = await show(provider({ auth: { status: "unknown" } }), { ...provider({}), instanceId: "grok", driver: "grok" });
  expect(host.querySelector("select")?.value).toBe("grok");
});

it("opens the details for an account GOAT cannot fix here", async () => {
  const { host, row, press } = await show(provider({}, { accountHealth: { closedReason: "paused" } }));
  expect(row.textContent).not.toContain("Connected");
  await press("Set up");
  expect(host.querySelector('[data-detail="codex"]')).not.toBeNull();
});

it("still offers a way on for a provider the host does not list", async () => {
  const { row, press } = await show({ ...provider({}), instanceId: "grok", driver: "grok" });
  expect(row.textContent).toContain("may not include");
  expect(row.querySelector("code")?.textContent).toBe("npm install -g @openai/codex@latest");
  await press("Check again");
  expect(state.call).toHaveBeenCalledWith("server.refreshProviders", {});
});

it("never leaves a row without a ready state, progress or something to press", async () => {
  const states = [
    provider({ auth: { status: "authenticated", expired: true } }),
    provider({ auth: { status: "authenticated", planRequired: true } }),
    provider({ models: [] }),
    provider({ status: "warning", auth: { status: "unknown" } }),
  ];
  for (const e of states) {
    const { row } = await show(e);
    const ways = [...row.querySelectorAll("button, a")].filter((el) => el.textContent !== "Check again");
    expect(ways.length, row.dataset.welcomeStep + " offers more than another check").toBeGreaterThan(0);
    cleanup();
  }
  cleanup = () => {};
});
