// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
const state = vi.hoisted(() => ({ entries: [] as unknown[], feed: { status: "live", refusal: null } as { status: string; refusal: string | null }, save: vi.fn(), call: vi.fn(), client: {}, read: vi.fn() }));
vi.mock("../host/HostProvider.tsx", () => ({ useClient: () => state.client }));
vi.mock("../providers/context.tsx", async (original) => ({ ...await original<typeof import("../providers/context.tsx")>(), useProviderEntries: () => state.entries, useProviderFeed: () => state.feed, useProviderCall: () => state.call }));
vi.mock("../providers/ProviderDetail.tsx", () => ({ ProviderDetail: ({ entry }: { entry: { instanceId: string } }) => <div data-detail={entry.instanceId}>Setup</div> }));
vi.mock("./welcomeSettings.ts", () => ({ setWelcomeDefault: state.save, readWelcomeSettings: state.read }));
import { WelcomeProviders } from "./WelcomeProviders.tsx";
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const entry = (driver: string) => ({ instanceId: driver, driver, enabled: true, capabilities: {}, probe: { installed: true, status: "ready", auth: { status: "authenticated" }, models: [{ slug: "model-a" }], checkedAt: "2026-01-01T00:00:00Z" } });
let cleanup = () => {};
beforeEach(() => { state.read.mockReset().mockResolvedValue({ ok: true, value: {} }); });
afterEach(() => { cleanup(); state.save.mockReset(); state.call.mockReset(); });
function mount() { state.entries = [entry("codex"), entry("grok")]; state.feed = { status: "live", refusal: null }; const node = document.createElement("div"); document.body.append(node); const root = createRoot(node); const next = vi.fn(); act(() => root.render(<WelcomeProviders onContinue={next} />)); cleanup = () => { act(() => root.unmount()); node.remove(); }; return { node, next }; }
function button(node: HTMLElement, text: string) { return [...node.querySelectorAll("button")].find(b => b.textContent === text)!; }
it("shows detected extras and opens their setup", () => { const { node } = mount(); for (const name of ["Claude", "Codex", "Antigravity", "Grok"]) expect(node.textContent).toContain(name); const row = [...node.querySelectorAll("li")].find(e => e.textContent?.includes("Grok"))!; act(() => row.querySelector("button")!.click()); expect(node.querySelector('[data-detail="grok"]')).not.toBeNull(); });
it("skip does not save a default", () => { const { node, next } = mount(); act(() => button(node, "Skip for now").click()); expect(next).toHaveBeenCalledOnce(); expect(state.save).not.toHaveBeenCalled(); });
it("saves the preselected default and reports a save failure", async () => { const { node, next } = mount(); await answered(); expect(button(node, "Use as default and continue").disabled).toBe(false); state.save.mockResolvedValue({ ok: false, error: "write refused" }); await act(async () => button(node, "Use as default and continue").click()); expect(state.save).toHaveBeenCalledWith(state.client, { instanceId: "codex", model: "model-a" }); expect(node.textContent).toContain("write refused"); expect(next).not.toHaveBeenCalled(); });
it("shows a failed recheck without claiming a connection", async () => { const { node } = mount(); state.call.mockRejectedValue(new Error("probe refused")); await act(async () => button(node, "Check again").click()); expect(state.call).toHaveBeenCalledWith("server.refreshProviders", {}); expect(node.textContent).toContain("probe refused"); });
it("continues only after the chosen default is saved", async () => { const { node, next } = mount(); await answered(); const choose = node.querySelector("select")!; await act(async () => { choose.value = "codex"; choose.dispatchEvent(new Event("change", { bubbles: true })); }); const model = node.querySelectorAll("select")[1]!; await act(async () => { model.value = "model-a"; model.dispatchEvent(new Event("change", { bubbles: true })); }); state.save.mockResolvedValue({ ok: true, value: {} }); await act(async () => button(node, "Use as default and continue").click()); expect(state.save).toHaveBeenCalledOnce(); expect(next).toHaveBeenCalledOnce(); });
it("does not offer setup on the connected primary Codex row", () => { const { node } = mount(); const row = [...node.querySelectorAll("li")].find(e => e.textContent?.includes("Codex"))!; expect(row.querySelector("button")).toBeNull(); });
it("starts installation from the primary Install action", async () => { state.entries = [{ ...entry("codex"), setup: { canInstall: true }, probe: { ...entry("codex").probe, installed: false, auth: { status: "unknown" } } }]; state.feed = { status: "live", refusal: null }; const host = document.createElement("div"); document.body.append(host); const mounted = createRoot(host); act(() => mounted.render(<WelcomeProviders onContinue={() => {}} />)); cleanup = () => { act(() => mounted.unmount()); host.remove(); }; state.call.mockResolvedValue(undefined); const row = [...host.querySelectorAll("li")].find(e => e.textContent?.includes("Codex"))!; await act(async () => row.querySelector("button")!.click()); expect(state.call).toHaveBeenCalledWith("providerInstall.start", { instanceId: "codex" }); });
it("starts sign-in from the primary Connect action", async () => { state.entries = [{ ...entry("codex"), setup: { canAuthenticate: true }, probe: { ...entry("codex").probe, auth: { status: "unauthenticated" } } }]; state.feed = { status: "live", refusal: null }; const host = document.createElement("div"); document.body.append(host); const root = createRoot(host); act(() => root.render(<WelcomeProviders onContinue={() => {}} />)); cleanup = () => { act(() => root.unmount()); host.remove(); }; state.call.mockResolvedValue({}); const row = [...host.querySelectorAll("li")].find(e => e.textContent?.includes("Codex"))!; await act(async () => row.querySelector("button")!.click()); expect(state.call).toHaveBeenCalledWith("providerAuth.start", { instanceId: "codex" }); });

it("shows a manual sign-in command when managed authentication is unavailable", async () => { state.entries = [{ ...entry("codex"), setup: { canAuthenticate: false }, probe: { ...entry("codex").probe, auth: { status: "unauthenticated" } } }]; state.feed = { status: "live", refusal: null }; const host = document.createElement("div"); document.body.append(host); const root = createRoot(host); act(() => root.render(<WelcomeProviders onContinue={() => {}} />)); cleanup = () => { act(() => root.unmount()); host.remove(); }; const row = [...host.querySelectorAll("li")].find(e => e.textContent?.includes("Codex"))!; act(() => row.querySelector("button")!.click()); expect(host.textContent).toContain("codex login"); expect(state.call).not.toHaveBeenCalled(); });
it("reports a failed sign-in start without opening setup", async () => { state.entries = [{ ...entry("codex"), setup: { canAuthenticate: true }, probe: { ...entry("codex").probe, auth: { status: "unauthenticated" } } }]; state.feed = { status: "live", refusal: null }; const host = document.createElement("div"); document.body.append(host); const root = createRoot(host); act(() => root.render(<WelcomeProviders onContinue={() => {}} />)); cleanup = () => { act(() => root.unmount()); host.remove(); }; state.call.mockRejectedValue(new Error("sign-in refused")); const row = [...host.querySelectorAll("li")].find(e => e.textContent?.includes("Codex"))!; await act(async () => row.querySelector("button")!.click()); expect(host.textContent).toContain("sign-in refused"); expect(host.querySelector('[data-detail="codex"]')).toBeNull(); });
it("offers an installation guide when managed installation is unavailable", () => { state.entries = [{ ...entry("codex"), setup: { canInstall: false }, probe: { ...entry("codex").probe, installed: false, auth: { status: "unknown" } } }]; state.feed = { status: "live", refusal: null }; const host = document.createElement("div"); document.body.append(host); const root = createRoot(host); act(() => root.render(<WelcomeProviders onContinue={() => {}} />)); cleanup = () => { act(() => root.unmount()); host.remove(); }; const row = [...host.querySelectorAll("li")].find(e => e.textContent?.includes("Codex"))!; expect(row.querySelector("a")?.getAttribute("href")).toBe("https://developers.openai.com/codex/quickstart/"); expect(state.call).not.toHaveBeenCalled(); });
it("reports an installation failure without opening setup", async () => { state.entries = [{ ...entry("codex"), setup: { canInstall: true }, probe: { ...entry("codex").probe, installed: false, auth: { status: "unknown" } } }]; state.feed = { status: "live", refusal: null }; const host = document.createElement("div"); document.body.append(host); const root = createRoot(host); act(() => root.render(<WelcomeProviders onContinue={() => {}} />)); cleanup = () => { act(() => root.unmount()); host.remove(); }; state.call.mockRejectedValue(new Error("install refused")); const row = [...host.querySelectorAll("li")].find(e => e.textContent?.includes("Codex"))!; await act(async () => row.querySelector("button")!.click()); expect(host.textContent).toContain("install refused"); expect(host.querySelector('[data-detail="codex"]')).toBeNull(); });
it("replaces the provider list with setup and returns to the list on close", () => { const { node } = mount(); const row = [...node.querySelectorAll("li")].find(e => e.textContent?.includes("Grok"))!; act(() => row.querySelector("button")!.click()); expect(node.querySelector('[data-detail="grok"]')).not.toBeNull(); expect(node.querySelector(".welcome-provider-list")).toBeNull(); expect(node.querySelector(".welcome-provider-default")).toBeNull(); act(() => button(node, "Close setup").click()); expect(node.querySelector(".welcome-provider-list")).not.toBeNull(); });
it("copies the manual sign-in command", async () => { state.entries = [{ ...entry("codex"), setup: { canAuthenticate: false }, probe: { ...entry("codex").probe, auth: { status: "unauthenticated" } } }]; state.feed = { status: "live", refusal: null }; const host = document.createElement("div"); document.body.append(host); const root = createRoot(host); act(() => root.render(<WelcomeProviders onContinue={() => {}} />)); cleanup = () => { act(() => root.unmount()); host.remove(); vi.unstubAllGlobals(); }; const writeText = vi.fn().mockResolvedValue(undefined); vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } }); const row = [...host.querySelectorAll("li")].find(e => e.textContent?.includes("Codex"))!; act(() => row.querySelector("button")!.click()); await act(async () => button(host, "Copy").click()); expect(writeText).toHaveBeenCalledWith("codex login"); });
it("does not restart a provider install or sign-in already in progress", () => { state.entries = [{ ...entry("codex"), setup: { canInstall: true }, install: { phase: "downloading" }, probe: { ...entry("codex").probe, installed: false, auth: { status: "unknown" } } }, { ...entry("claudeAgent"), authFlow: { phase: "waiting" }, probe: { ...entry("claudeAgent").probe, auth: { status: "unauthenticated" } } }]; state.feed = { status: "live", refusal: null }; const host = document.createElement("div"); document.body.append(host); const root = createRoot(host); act(() => root.render(<WelcomeProviders onContinue={() => {}} />)); cleanup = () => { act(() => root.unmount()); host.remove(); }; for (const [name, id] of [["Codex", "codex"], ["Claude", "claudeAgent"]]) { const row = [...host.querySelectorAll("li")].find(e => e.textContent?.includes(name!))!; act(() => row.querySelector("button")!.click()); expect(state.call).not.toHaveBeenCalled(); expect(host.querySelector(`[data-detail="${id}"]`)).not.toBeNull(); act(() => button(host, "Close setup").click()); } });
it("marks a provider that needs sign-in without hiding its status text", () => { state.entries = [{ ...entry("claudeAgent"), probe: { ...entry("claudeAgent").probe, auth: { status: "unauthenticated" } } }]; state.feed = { status: "live", refusal: null }; const host = document.createElement("div"); document.body.append(host); const root = createRoot(host); act(() => root.render(<WelcomeProviders onContinue={() => {}} />)); cleanup = () => { act(() => root.unmount()); host.remove(); }; const row = [...host.querySelectorAll("li")].find(e => e.textContent?.includes("Claude"))!; expect(row.querySelector(".welcome-provider-signin-dot")).not.toBeNull(); expect(row.textContent).toContain("Sign in needed"); });
it("offers the install guide for the actual missing Claude wire probe", () => { state.entries = [{ ...entry("claudeAgent"), setup: { canInstall: false, canAuthenticate: true }, probe: { ...entry("claudeAgent").probe, installed: false, cli: "missing", status: "error", auth: { status: "unknown" } } }]; state.feed = { status: "live", refusal: null }; const host = document.createElement("div"); document.body.append(host); const root = createRoot(host); act(() => root.render(<WelcomeProviders onContinue={() => {}} />)); cleanup = () => { act(() => root.unmount()); host.remove(); }; const row = [...host.querySelectorAll("li")].find(e => e.textContent?.includes("Claude"))!; expect(row.textContent).toContain("Not installed"); expect(row.querySelector("a")?.getAttribute("href")).toBe("https://code.claude.com/docs/en/setup"); });
it("uses manual sign-in if the host did not advertise authentication", () => { state.entries = [{ ...entry("codex"), probe: { ...entry("codex").probe, auth: { status: "unauthenticated" } } }]; state.feed = { status: "live", refusal: null }; const host = document.createElement("div"); document.body.append(host); const root = createRoot(host); act(() => root.render(<WelcomeProviders onContinue={() => {}} />)); cleanup = () => { act(() => root.unmount()); host.remove(); }; const row = [...host.querySelectorAll("li")].find(e => e.textContent?.includes("Codex"))!; act(() => row.querySelector("button")!.click()); expect(host.textContent).toContain("codex login"); expect(state.call).not.toHaveBeenCalled(); });
it("shows the CLI guide for the actual missing Antigravity probe", () => { state.entries = [{ ...entry("antigravity"), setup: { canInstall: false, canAuthenticate: true }, probe: { ...entry("antigravity").probe, installed: false, status: "error", auth: { status: "unknown" }, message: "Antigravity ACP runtime is not installed. Install it in this environment's provider settings or set a custom ACP executable path. The Antigravity app, IDE, and CLI are separate installations." } }]; state.feed = { status: "live", refusal: null }; const host = document.createElement("div"); document.body.append(host); const root = createRoot(host); act(() => root.render(<WelcomeProviders onContinue={() => {}} />)); cleanup = () => { act(() => root.unmount()); host.remove(); }; const row = [...host.querySelectorAll("li")].find(e => e.textContent?.includes("Antigravity"))!; expect(row.textContent).toContain("Not installed"); expect(row.querySelector("a")?.getAttribute("href")).toBe("https://antigravity.google/docs/getting-started?tab=cli"); });
it("opens settings for an installed primary provider with an unknown failed health check", () => { state.entries = [{ ...entry("antigravity"), probe: { ...entry("antigravity").probe, status: "error", auth: { status: "unknown" } } }]; state.feed = { status: "live", refusal: null }; const host = document.createElement("div"); document.body.append(host); const root = createRoot(host); act(() => root.render(<WelcomeProviders onContinue={() => {}} />)); cleanup = () => { act(() => root.unmount()); host.remove(); }; const row = [...host.querySelectorAll("li")].find(e => e.textContent?.includes("Antigravity"))!; expect(row.textContent).toContain("Status unknown"); act(() => row.querySelector("button")!.click()); expect(host.querySelector('[data-detail="antigravity"]')).not.toBeNull(); expect(state.call).not.toHaveBeenCalled(); });
it("names a confirmed missing CLI's guide action Install, while an unknown provider keeps Install guide", () => { state.entries = [{ ...entry("claudeAgent"), setup: { canInstall: false, canAuthenticate: true }, probe: { ...entry("claudeAgent").probe, installed: false, cli: "missing", status: "error", auth: { status: "unknown" } } }]; state.feed = { status: "live", refusal: null }; const host = document.createElement("div"); document.body.append(host); const root = createRoot(host); act(() => root.render(<WelcomeProviders onContinue={() => {}} />)); cleanup = () => { act(() => root.unmount()); host.remove(); }; const row = (name: string) => [...host.querySelectorAll("li")].find(e => e.textContent?.includes(name))!; expect(row("Claude").querySelector("a")?.textContent).toBe("Install"); expect(row("Codex").querySelector("a")?.textContent).toBe("Install guide"); });

it("shows detection badges, 3-CLI summary, and checking skeleton only while connecting", () => {
  state.entries = [];
  state.feed = { status: "connecting", refusal: null };
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  cleanup = () => { act(() => root.unmount()); host.remove(); };
  act(() => root.render(<WelcomeProviders onContinue={() => {}} />));
  expect(host.querySelectorAll("[data-welcome-provider-skeleton]").length).toBe(3);

  state.entries = [
    { ...entry("claudeAgent"), probe: { ...entry("claudeAgent").probe, version: "2.1.10" } },
    { ...entry("codex"), setup: { canInstall: true }, probe: { ...entry("codex").probe, installed: false, cli: "missing", status: "error", auth: { status: "unknown" } } },
    entry("grok"),
  ];
  state.feed = { status: "live", refusal: null };
  act(() => root.render(<WelcomeProviders onContinue={() => {}} />));
  expect(host.querySelectorAll("[data-welcome-provider-skeleton]").length).toBe(0);
  expect(host.textContent).toContain("1 of 3 CLIs detected");
  const claudeRow = [...host.querySelectorAll("li")].find(e => e.textContent?.includes("Claude"))!;
  expect(claudeRow.querySelector('[data-detection-badge="installed"]')?.textContent).toContain("Installed");
  expect(claudeRow.querySelector('[data-detection-badge="installed"]')?.textContent).toContain("v2.1.10");
  const codexRow = [...host.querySelectorAll("li")].find(e => e.textContent?.includes("Codex"))!;
  expect(codexRow.querySelector('[data-detection-badge="not_installed"]')?.textContent).toContain("Not installed");
});

it("stays inline on 1-click install, shows progressbar + Cancel, and supports Retry + Copy command on failure", async () => {
  const writeText = vi.fn().mockResolvedValue(undefined);
  vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
  state.entries = [
    {
      ...entry("codex"),
      setup: { canInstall: true },
      install: { driver: "codex", operationId: "op-42", phase: "downloading", downloadedBytes: 40, totalBytes: 100, version: "0.50.0", installedVersion: null, canRemove: false, message: null },
      probe: { ...entry("codex").probe, installed: false, cli: "missing", status: "error", auth: { status: "unknown" } },
    },
    {
      ...entry("claudeAgent"),
      setup: { canInstall: true },
      install: { driver: "claudeAgent", operationId: "op-43", phase: "failed", downloadedBytes: 0, totalBytes: null, version: null, installedVersion: null, canRemove: false, message: "curl timed out" },
      probe: { ...entry("claudeAgent").probe, installed: false, cli: "missing", status: "error", auth: { status: "unknown" } },
    },
  ];
  state.feed = { status: "live", refusal: null };
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  cleanup = () => { act(() => root.unmount()); host.remove(); vi.unstubAllGlobals(); };
  act(() => root.render(<WelcomeProviders onContinue={() => {}} />));

  // Codex row shows inline progressbar + Cancel button
  const codexRow = [...host.querySelectorAll("li")].find(e => e.textContent?.includes("Codex"))!;
  const bar = codexRow.querySelector('[role="progressbar"]');
  expect(bar?.getAttribute("aria-valuenow")).toBe("40");
  const cancelBtn = [...codexRow.querySelectorAll("button")].find(b => b.textContent === "Cancel")!;
  state.call.mockResolvedValue({});
  await act(async () => cancelBtn.click());
  expect(state.call).toHaveBeenCalledWith("providerInstall.cancel", { instanceId: "codex", operationId: "op-42" });

  // Claude row shows inline error alert + Retry + Copy command fallback
  const claudeRow = [...host.querySelectorAll("li")].find(e => e.textContent?.includes("Claude"))!;
  expect(claudeRow.querySelector('[role="alert"]')?.textContent).toContain("curl timed out");
  const retryBtn = [...claudeRow.querySelectorAll("button")].find(b => b.textContent === "Retry")!;
  await act(async () => retryBtn.click());
  expect(state.call).toHaveBeenCalledWith("providerInstall.start", { instanceId: "claudeAgent" });
  const copyCmdBtn = [...claudeRow.querySelectorAll("button")].find(b => b.textContent === "Copy command")!;
  await act(async () => copyCmdBtn.click());
  expect(writeText).toHaveBeenCalledWith("curl -fsSL https://claude.ai/install.sh | bash");
});

it("offers copy-command fallback when managed install is unavailable on a missing primary CLI", async () => {
  const writeText = vi.fn().mockResolvedValue(undefined);
  vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
  state.entries = [
    {
      ...entry("antigravity"),
      setup: { canInstall: false, canAuthenticate: true },
      probe: { ...entry("antigravity").probe, installed: false, status: "error", auth: { status: "unknown" } },
    },
  ];
  state.feed = { status: "live", refusal: null };
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  cleanup = () => { act(() => root.unmount()); host.remove(); vi.unstubAllGlobals(); };
  act(() => root.render(<WelcomeProviders onContinue={() => {}} />));

  const agyRow = [...host.querySelectorAll("li")].find(e => e.textContent?.includes("Antigravity"))!;
  const copyCmdBtn = [...agyRow.querySelectorAll("button")].find(b => b.textContent === "Copy command")!;
  await act(async () => copyCmdBtn.click());
  expect(writeText).toHaveBeenCalledWith("curl -fsSL https://antigravity.google/cli/install.sh | bash");
});

it("surfaces cancel failure inline during install and shows fresh Retry RPC errors over stale host failure messages", async () => {
  state.entries = [
    {
      ...entry("codex"),
      setup: { canInstall: true },
      install: { driver: "codex", operationId: "op-99", phase: "downloading", downloadedBytes: 10, totalBytes: 100, version: null, installedVersion: null, canRemove: false, message: null },
      probe: { ...entry("codex").probe, installed: false, cli: "missing", status: "error", auth: { status: "unknown" } },
    },
    {
      ...entry("claudeAgent"),
      setup: { canInstall: true },
      install: { driver: "claudeAgent", operationId: "op-100", phase: "failed", downloadedBytes: 0, totalBytes: null, version: null, installedVersion: null, canRemove: false, message: "old timeout" },
      probe: { ...entry("claudeAgent").probe, installed: false, cli: "missing", status: "error", auth: { status: "unknown" } },
    },
  ];
  state.feed = { status: "live", refusal: null };
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  cleanup = () => { act(() => root.unmount()); host.remove(); };
  act(() => root.render(<WelcomeProviders onContinue={() => {}} />));

  // Cancel rejection surfaces inline inside the installing progress panel
  state.call.mockRejectedValueOnce(new Error("cancel refused"));
  const codexRow = [...host.querySelectorAll("li")].find(e => e.textContent?.includes("Codex"))!;
  const cancelBtn = [...codexRow.querySelectorAll("button")].find(b => b.textContent === "Cancel")!;
  await act(async () => cancelBtn.click());
  expect(codexRow.querySelector('[role="alert"]')?.textContent).toContain("cancel refused");

  // Retry rejection replaces stale "old timeout" with the fresh RPC error
  state.call.mockRejectedValueOnce(new Error("host offline"));
  const claudeRow = [...host.querySelectorAll("li")].find(e => e.textContent?.includes("Claude"))!;
  const retryBtn = [...claudeRow.querySelectorAll("button")].find(b => b.textContent === "Retry")!;
  await act(async () => retryBtn.click());
  expect(claudeRow.querySelector('[role="alert"]')?.textContent).toContain("host offline");
});

/** Lets the host's settings answer arrive. */
const answered = () => act(async () => { await Promise.resolve(); await Promise.resolve(); });
const savedDefault = (selection: unknown) => state.read.mockResolvedValue({ ok: true, value: { defaultModelSelection: selection } });
function render(entries: unknown[], feed: { status: string; refusal: string | null } = { status: "live", refusal: null }) {
  state.entries = entries;
  state.feed = feed;
  const node = document.createElement("div");
  document.body.append(node);
  const root = createRoot(node);
  const next = vi.fn();
  const show = () => act(() => root.render(<WelcomeProviders onContinue={next} onBack={() => {}} />));
  show();
  cleanup = () => { act(() => root.unmount()); node.remove(); };
  return { node, next, update: (nextEntries: unknown[], nextFeed = state.feed) => { state.entries = nextEntries; state.feed = nextFeed; show(); } };
}
const withModels = (driver: string, models: unknown[]) => ({ ...entry(driver), probe: { ...entry(driver).probe, models } });
const signedOut = (driver: string) => ({ ...entry(driver), setup: { canAuthenticate: true }, probe: { ...entry(driver).probe, auth: { status: "unauthenticated" } } });
const selects = (node: HTMLElement) => [...node.querySelectorAll("select")];
const pick = (select: HTMLSelectElement, value: string) => act(() => { select.value = value; select.dispatchEvent(new Event("change", { bubbles: true })); });
const PRIMARY = "Use as default and continue";

it("preselects the first ready provider and its default model, by friendly name", async () => {
  const { node, next } = render([signedOut("claudeAgent"), withModels("codex", [{ slug: "model-a", name: "Model A" }, { slug: "model-b", name: "Model B", isDefault: true }, { slug: "model-c" }]), entry("grok")]);
  await answered();
  const [agent, model] = selects(node);
  expect(agent!.value).toBe("codex");
  expect(model!.value).toBe("model-b");
  // A model without a name shows its slug; nothing asks to choose what is already chosen.
  expect([...model!.options].map((o) => o.textContent)).toEqual(["Model A", "Model B", "model-c"]);
  expect([...agent!.options].map((o) => o.value)).toEqual(["codex", "grok"]);
  state.save.mockResolvedValue({ ok: true, value: {} });
  await act(async () => button(node, PRIMARY).click());
  expect(state.save).toHaveBeenCalledWith(state.client, { instanceId: "codex", model: "model-b" });
  expect(next).toHaveBeenCalledOnce();
});

it("moves to the picked provider's own default model", async () => {
  const { node } = render([entry("codex"), withModels("grok", [{ slug: "grok-1" }, { slug: "grok-2", isDefault: true }])]);
  await answered();
  pick(selects(node)[0]!, "grok");
  expect(selects(node)[1]!.value).toBe("grok-2");
});

it("keeps the default a person already saved, options included, when the welcome is replayed", async () => {
  const saved = { instanceId: "grok", model: "grok-2", options: [{ id: "reasoningEffort", value: "high" }] };
  savedDefault(saved);
  const { node } = render([entry("codex"), withModels("grok", [{ slug: "grok-1", isDefault: true }, { slug: "grok-2" }])]);
  await answered();
  expect(selects(node).map((s) => s.value)).toEqual(["grok", "grok-2"]);
  state.save.mockResolvedValue({ ok: true, value: {} });
  await act(async () => button(node, PRIMARY).click());
  expect(state.save).toHaveBeenCalledWith(state.client, saved);
});

it.each([
  ["signed out", [signedOut("grok")]],
  ["still being checked", [{ ...entry("grok"), probe: { ...entry("grok").probe, status: "warning", auth: { status: "unknown" } } }]],
  ["missing from the list", []],
])("never offers another provider in place of a saved default that is %s", async (_why, others) => {
  savedDefault({ instanceId: "grok", model: "model-a" });
  const { node, update } = render([entry("codex"), ...others]);
  await answered();
  expect(selects(node).map((s) => s.value)).toEqual([""]);
  expect(button(node, PRIMARY).disabled).toBe(true);
  // Ready again before anything was picked: the saved default is back.
  update([entry("codex"), entry("grok")]);
  expect(selects(node).map((s) => s.value)).toEqual(["grok", "model-a"]);
  expect(button(node, PRIMARY).disabled).toBe(false);
});

it("asks for the model when the saved one left the catalog, and finds one saved by an alias", async () => {
  savedDefault({ instanceId: "codex", model: "model-old" });
  const { node, update } = render([withModels("codex", [{ slug: "model-a", isDefault: true }])]);
  await answered();
  expect(selects(node).map((s) => s.value)).toEqual(["codex", ""]);
  expect(button(node, PRIMARY).disabled).toBe(true);
  update([withModels("codex", [{ slug: "model-a", isDefault: true }, { slug: "model-new", aliases: ["model-old"] }])]);
  expect(selects(node).map((s) => s.value)).toEqual(["codex", "model-new"]);
});

it.each([
  ["has not answered yet", () => new Promise(() => {})],
  ["could not be read", () => Promise.resolve({ ok: false, error: "timed out", unsupported: false })],
])("preselects nothing while the saved default %s, but takes an explicit choice", async (_why, read) => {
  state.read.mockImplementation(read);
  const { node } = render([entry("codex"), entry("grok")]);
  await answered();
  expect(selects(node).map((s) => s.value)).toEqual([""]);
  expect(button(node, PRIMARY).disabled).toBe(true);
  pick(selects(node)[0]!, "grok");
  expect(selects(node)[1]!.value).toBe("");
  expect(button(node, PRIMARY).disabled).toBe(true);
  pick(selects(node)[1]!, "model-a");
  state.save.mockResolvedValue({ ok: true, value: {} });
  await act(async () => button(node, PRIMARY).click());
  expect(state.save).toHaveBeenCalledWith(state.client, { instanceId: "grok", model: "model-a" });
});

it("keeps an explicit choice when the saved default is answered late", async () => {
  let answer!: (value: unknown) => void;
  state.read.mockReturnValue(new Promise((resolve) => { answer = resolve; }));
  const { node } = render([withModels("codex", [{ slug: "model-a" }, { slug: "model-b" }]), entry("grok")]);
  pick(selects(node)[0]!, "codex");
  pick(selects(node)[1]!, "model-b");
  await act(async () => { answer({ ok: true, value: { defaultModelSelection: { instanceId: "grok", model: "model-a" } } }); });
  expect(selects(node).map((s) => s.value)).toEqual(["codex", "model-b"]);
});

it("stays on the shown provider after only its model was changed", async () => {
  const { node, update } = render([withModels("codex", [{ slug: "model-a" }, { slug: "model-b" }])]);
  await answered();
  pick(selects(node)[1]!, "model-b");
  update([entry("claudeAgent"), withModels("codex", [{ slug: "model-a" }, { slug: "model-b" }])]);
  expect(selects(node).map((s) => s.value)).toEqual(["codex", "model-b"]);
});

it("never offers an account the host would refuse, and guides when it is the only one", async () => {
  const refused = { ...entry("claudeAgent"), accountHealth: { closedReason: "needs_reauth" } };
  const { node, update } = render([refused, entry("codex")]);
  await answered();
  expect(selects(node)[0]!.value).toBe("codex");
  expect([...selects(node)[0]!.options].map((o) => o.value)).toEqual(["codex"]);
  update([refused]);
  expect(selects(node)).toHaveLength(0);
  expect(button(node, PRIMARY)).toBeUndefined();
  expect(node.querySelector("[data-welcome-providers-skip-note]")?.textContent).toContain("No agents are ready to use yet.");
});

it("forgets what was saved when the connection drops: an unread answer preselects nothing", async () => {
  const { node, update } = render([entry("codex"), entry("grok")]);
  await answered();
  expect(selects(node)[0]!.value).toBe("codex");
  update([entry("codex"), entry("grok")], { status: "disconnected", refusal: null });
  // Another window saved a default meanwhile, and this window's new read fails.
  state.read.mockResolvedValue({ ok: false, error: "timed out", unsupported: false });
  update([entry("codex"), entry("grok")], { status: "live", refusal: null });
  await answered();
  expect(state.read).toHaveBeenCalledTimes(2);
  expect(selects(node).map((s) => s.value)).toEqual([""]);
  expect(button(node, PRIMARY).disabled).toBe(true);
});

it("keeps a failed save on screen across a reconnect", async () => {
  const { node, next, update } = render([entry("codex")]);
  await answered();
  state.save.mockResolvedValue({ ok: false, error: "The connection closed before the host answered." });
  await act(async () => button(node, PRIMARY).click());
  update([entry("codex")], { status: "disconnected", refusal: null });
  update([entry("codex")], { status: "live", refusal: null });
  await answered();
  expect(node.textContent).toContain("The connection closed before the host answered.");
  expect(next).not.toHaveBeenCalled();
});

it("asks again instead of switching silently when the picked provider goes away", async () => {
  const { node, update } = render([entry("codex"), entry("grok")]);
  await answered();
  pick(selects(node)[0]!, "grok");
  update([entry("codex"), signedOut("grok")]);
  expect(selects(node)[0]!.value).toBe("");
  expect(button(node, PRIMARY).disabled).toBe(true);
  pick(selects(node)[0]!, "codex");
  expect(button(node, PRIMARY).disabled).toBe(false);
});

it("with no ready provider, guides to connect or skip without dead controls", () => {
  const { node, next } = render([signedOut("codex")]);
  expect(selects(node)).toHaveLength(0);
  expect(node.querySelector(".welcome-provider-default")).toBeNull();
  expect(button(node, PRIMARY)).toBeUndefined();
  expect(node.querySelector("[data-welcome-providers-skip-note]")).not.toBeNull();
  expect([...node.querySelectorAll("button")].filter((b) => b.disabled)).toHaveLength(0);
  const last = [...node.querySelectorAll<HTMLButtonElement>(".welcome-provider-actions button")].at(-1)!;
  expect(last.textContent).toBe("Skip for now");
  act(() => last.click());
  expect(next).toHaveBeenCalledOnce();
  expect(state.save).not.toHaveBeenCalled();
});

it.each([
  ["refused", "providers module missing", "providers module missing"],
  ["disconnected", null, "Disconnected"],
] as const)("offers one enabled Retry when the provider feed is %s", async (status, refusal, said) => {
  // The last list from before the drop is still held: none of it can be chosen until the feed is back.
  const { node, next, update } = render([entry("codex")], { status, refusal });
  expect(node.querySelector('[role="alert"]')?.textContent).toContain(said);
  expect(node.textContent).not.toContain("Checking");
  expect(selects(node)).toHaveLength(0);
  const retries = [...node.querySelectorAll("button")].filter((b) => b.textContent === "Retry" || b.textContent === "Check again");
  expect(retries).toHaveLength(1);
  expect(retries[0]!.disabled).toBe(false);
  state.call.mockRejectedValueOnce(new Error("Not connected to the host."));
  await act(async () => retries[0]!.click());
  expect(state.call).toHaveBeenCalledWith("server.refreshProviders", {});
  expect(node.textContent).toContain("Not connected to the host.");
  expect(retries[0]!.disabled).toBe(false);
  // Back online: the old failure goes away and the default can be chosen.
  update([entry("codex")], { status: "live", refusal: null });
  await answered();
  expect(node.textContent).not.toContain("Not connected to the host.");
  expect(button(node, PRIMARY).disabled).toBe(false);
  act(() => button(node, "Skip for now").click());
  expect(next).toHaveBeenCalledOnce();
});

it("lets a person leave while a check hangs", () => {
  const { node, next } = render([], { status: "disconnected", refusal: null });
  state.call.mockReturnValue(new Promise(() => {}));
  act(() => button(node, "Retry").click());
  // A disabled button would lose the keyboard focus to the dialog.
  expect(button(node, "Retry").disabled).toBe(false);
  expect(node.querySelector(".welcome-provider-toolbar [role='status']")?.textContent).toBe("Checking…");
  expect(button(node, "Back").disabled).toBe(false);
  act(() => button(node, "Skip for now").click());
  expect(next).toHaveBeenCalledOnce();
});
