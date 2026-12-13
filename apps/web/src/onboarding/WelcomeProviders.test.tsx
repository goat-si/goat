// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
const state = vi.hoisted(() => ({ entries: [] as unknown[], feed: { status: "live", refusal: null } as { status: string; refusal: string | null }, save: vi.fn(), call: vi.fn(), client: {} }));
vi.mock("../host/HostProvider.tsx", () => ({ useClient: () => state.client }));
vi.mock("../providers/context.tsx", async (original) => ({ ...await original<typeof import("../providers/context.tsx")>(), useProviderEntries: () => state.entries, useProviderFeed: () => state.feed, useProviderCall: () => state.call }));
vi.mock("../providers/ProviderDetail.tsx", () => ({ ProviderDetail: ({ entry }: { entry: { instanceId: string } }) => <div data-detail={entry.instanceId}>Setup</div> }));
vi.mock("./welcomeSettings.ts", () => ({ setWelcomeDefault: state.save }));
import { WelcomeProviders } from "./WelcomeProviders.tsx";
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const entry = (driver: string) => ({ instanceId: driver, driver, enabled: true, capabilities: {}, probe: { installed: true, status: "ready", auth: { status: "authenticated" }, models: [{ slug: "model-a" }], checkedAt: "2026-01-01T00:00:00Z" } });
let cleanup = () => {};
afterEach(() => { cleanup(); state.save.mockReset(); state.call.mockReset(); });
function mount() { state.entries = [entry("codex"), entry("grok")]; state.feed = { status: "live", refusal: null }; const node = document.createElement("div"); document.body.append(node); const root = createRoot(node); const next = vi.fn(); act(() => root.render(<WelcomeProviders onContinue={next} />)); cleanup = () => { act(() => root.unmount()); node.remove(); }; return { node, next }; }
function button(node: HTMLElement, text: string) { return [...node.querySelectorAll("button")].find(b => b.textContent === text)!; }
it("shows detected extras and opens their setup", () => { const { node } = mount(); for (const name of ["Claude", "Codex", "Antigravity", "Grok"]) expect(node.textContent).toContain(name); const row = [...node.querySelectorAll("li")].find(e => e.textContent?.includes("Grok"))!; act(() => row.querySelector("button")!.click()); expect(node.querySelector('[data-detail="grok"]')).not.toBeNull(); });
it("skip does not save a default", () => { const { node, next } = mount(); act(() => button(node, "Skip for now").click()); expect(next).toHaveBeenCalledOnce(); expect(state.save).not.toHaveBeenCalled(); });
it("requires an explicit model and reports save failure", async () => { const { node, next } = mount(); expect(button(node, "Use as default and continue").disabled).toBe(true); const choose = node.querySelector("select")!; await act(async () => { choose.value = "codex"; choose.dispatchEvent(new Event("change", { bubbles: true })); }); const model = node.querySelectorAll("select")[1]!; await act(async () => { model.value = "model-a"; model.dispatchEvent(new Event("change", { bubbles: true })); }); state.save.mockResolvedValue({ ok: false, error: "write refused" }); await act(async () => button(node, "Use as default and continue").click()); expect(state.save).toHaveBeenCalledWith(state.client, { instanceId: "codex", model: "model-a" }); expect(node.textContent).toContain("write refused"); expect(next).not.toHaveBeenCalled(); });
it("shows a failed recheck without claiming a connection", async () => { const { node } = mount(); state.call.mockRejectedValue(new Error("probe refused")); await act(async () => button(node, "Check again").click()); expect(state.call).toHaveBeenCalledWith("server.refreshProviders", {}); expect(node.textContent).toContain("probe refused"); });
it("reports a refused provider feed and offers skip", () => { state.entries = []; state.feed = { status: "refused", refusal: "not available" }; const node = document.createElement("div"); document.body.append(node); const root = createRoot(node); const next = vi.fn(); act(() => root.render(<WelcomeProviders onContinue={next} />)); cleanup = () => { act(() => root.unmount()); node.remove(); }; expect(node.textContent).toContain("not available"); expect(button(node, "Check again").disabled).toBe(true); act(() => button(node, "Skip for now").click()); expect(next).toHaveBeenCalledOnce(); expect(state.save).not.toHaveBeenCalled(); });
it("continues only after the chosen default is saved", async () => { const { node, next } = mount(); const choose = node.querySelector("select")!; await act(async () => { choose.value = "codex"; choose.dispatchEvent(new Event("change", { bubbles: true })); }); const model = node.querySelectorAll("select")[1]!; await act(async () => { model.value = "model-a"; model.dispatchEvent(new Event("change", { bubbles: true })); }); state.save.mockResolvedValue({ ok: true, value: {} }); await act(async () => button(node, "Use as default and continue").click()); expect(state.save).toHaveBeenCalledOnce(); expect(next).toHaveBeenCalledOnce(); });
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
