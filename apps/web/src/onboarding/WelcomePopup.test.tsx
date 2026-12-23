// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { HostClient } from "../host/client.ts";
import type { MachineIdentity } from "@goat2/contracts-rs";
import { WelcomePopup } from "./WelcomePopup.tsx";
import { readWelcomeDismissed, WELCOME_DISMISSED_KEY } from "./welcomeProgress.ts";

const bridge = vi.hoisted(() => ({ read: vi.fn(), write: vi.fn() }));
vi.mock("./welcomeSettings.ts", () => ({ readWelcomeSettings: bridge.read, writeWelcomeSettings: bridge.write }));
vi.mock("./WelcomeShell.tsx", () => ({ WelcomeShell: ({ children, onClose }: { children: React.ReactNode; onClose: () => void }) => <div role="dialog" onKeyDown={(e) => { if (e.key === "Escape") onClose(); }}><button onClick={onClose}>×</button>{children}</div> }));
vi.mock("./WelcomeMachines.tsx", () => ({ WelcomeMachines: ({ onContinue }: { onContinue: () => void }) => <button onClick={onContinue}>Machines next</button> }));
vi.mock("./WelcomeProviders.tsx", () => ({ WelcomeProviders: ({ onContinue }: { onContinue: () => void }) => <button onClick={onContinue}>Providers next</button> }));
vi.mock("./WelcomePreferences.tsx", () => ({ WelcomePreferences: ({ onContinue }: { onContinue: () => void }) => <button onClick={onContinue}>Preferences next</button> }));
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const identity: MachineIdentity = { machineName: "my-computer", suggestedOwnerName: "Owner", account: "anonymous", tailscale: "running", machines: 1, needsConfirmation: true };
let root: Root; let container: HTMLDivElement;
const home = vi.fn(); const close = vi.fn(); const save = vi.fn().mockResolvedValue({ ok: true });
async function click(text: string) {
  const button = [...container.querySelectorAll("button")].find((b) => b.textContent === text);
  expect(button, text).toBeDefined();
  await act(async () => { button!.click(); await Promise.resolve(); });
}
async function mount(replay = false) {
  container = document.createElement("div"); document.body.appendChild(container); root = createRoot(container);
  await act(async () => { root.render(<WelcomePopup client={{} as HostClient} identity={identity} save={save} replay={replay} onClose={close} onHome={home} />); await Promise.resolve(); });
}
beforeEach(() => { localStorage.clear(); bridge.read.mockReset().mockResolvedValue({ ok: true, value: {} }); bridge.write.mockReset().mockResolvedValue({ ok: true, value: {} }); home.mockReset(); close.mockReset(); });
afterEach(() => { act(() => root.unmount()); container.remove(); });
it("persists completion before opening Bot Home and retries a failed write", async () => {
  bridge.write.mockResolvedValueOnce({ ok: true, value: {} }).mockResolvedValueOnce({ ok: false, error: "offline", unsupported: false }).mockResolvedValueOnce({ ok: true, value: {} });
  await mount(); await click("Use without an account on this computer"); await click("Continue"); await click("Machines next"); await click("Providers next"); await click("Preferences next");
  await click("Go to Bot Home"); expect(home).not.toHaveBeenCalled(); expect(container.querySelector('[role="alert"]')).not.toBeNull();
  await click("Go to Bot Home"); expect(home).toHaveBeenCalledOnce(); expect(close).toHaveBeenCalledOnce(); expect(bridge.write).toHaveBeenCalledTimes(3);
});
it("suppresses a previously completed welcome", async () => {
  bridge.read.mockResolvedValue({ ok: true, value: { onboardingCompletedAt: "2026-01-01T00:00:00Z" } });
  await mount(); expect(container.querySelector('[role="dialog"]')).toBeNull();
});
it("replays providers and preferences without changing completion", async () => {
  await mount(true); expect(bridge.read).not.toHaveBeenCalled(); await click("Providers next"); await click("Preferences next");
  expect(close).toHaveBeenCalledOnce(); expect(home).not.toHaveBeenCalled(); expect(bridge.write).not.toHaveBeenCalled();
});
it("keeps transient read failures visible and retries", async () => {
  bridge.read.mockResolvedValueOnce({ ok: false, error: "offline", unsupported: false }).mockResolvedValueOnce({ ok: true, value: {} });
  await mount(); expect(container.querySelector('[role="alert"]')).not.toBeNull(); await click("Try again"); expect(container.querySelector('[data-welcome-step="greeting"]')).not.toBeNull();
});
it("falls back to the identity editor only when the host explicitly lacks settings", async () => {
  bridge.read.mockResolvedValue({ ok: false, error: "unsupported", unsupported: true });
  await mount(); expect(container.querySelector('[data-onboarding-step="j0"]')).not.toBeNull();
});
it("dismisses an older host's failed identity save without navigating or completing", async () => {
  bridge.read.mockResolvedValue({ ok: false, error: "unsupported", unsupported: true });
  save.mockResolvedValueOnce({ ok: false, message: "identity_save failed" });
  await mount(); await click("Continue");
  expect(container.querySelector('[role="alert"]')?.textContent).toContain("identity_save failed");
  await click("×");
  expect(close).toHaveBeenCalledOnce(); expect(home).not.toHaveBeenCalled(); expect(bridge.write).not.toHaveBeenCalled();
});

it("ignores a late completion after dismissing while the write is pending", async () => {
  let resolve!: (value: { ok: true; value: object }) => void;
  bridge.write.mockResolvedValueOnce({ ok: true, value: {} }).mockReturnValueOnce(new Promise((r) => { resolve = r; }));
  await mount(); await click("Use without an account on this computer"); await click("Continue"); await click("Machines next"); await click("Providers next"); await click("Preferences next");
  await click("Go to Bot Home"); await click("×");
  await act(async () => { resolve({ ok: true, value: {} }); await Promise.resolve(); });
  expect(home).not.toHaveBeenCalled(); expect(close).toHaveBeenCalledOnce();
});
it("dismisses the older host failed save with Escape", async () => {
  bridge.read.mockResolvedValue({ ok: false, error: "unsupported", unsupported: true });
  save.mockResolvedValueOnce({ ok: false, message: "identity_save failed" });
  await mount(); await click("Continue");
  const dialog = container.querySelector('[role="dialog"]')!;
  act(() => dialog.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })));
  expect(close).toHaveBeenCalledOnce(); expect(home).not.toHaveBeenCalled(); expect(bridge.write).not.toHaveBeenCalled();
});
it("acknowledges starting welcome before opening identity and retries failures", async () => {
  bridge.write.mockResolvedValueOnce({ ok: false, error: "offline", unsupported: false }).mockResolvedValueOnce({ ok: true, value: {} });
  await mount(); await click("Use without an account on this computer");
  expect(bridge.write).toHaveBeenCalledWith(expect.anything(), { onboardingStartedAt: expect.any(String) });
  expect(container.querySelector('[data-onboarding-step="j0"]')).toBeNull();
  expect(container.querySelector('[role="alert"]')).not.toBeNull();
  await click("Use without an account on this computer");
  expect(container.querySelector('[data-onboarding-step="j0"]')).not.toBeNull();
});
it("records the start only after the affirmative choice and waits for acknowledgement", async () => {
  let resolve!: (value: { ok: true; value: object }) => void;
  bridge.write.mockReturnValue(new Promise((r) => { resolve = r; }));
  await mount(); expect(bridge.write).not.toHaveBeenCalled();
  await click("Use without an account on this computer");
  expect(bridge.write).toHaveBeenCalledWith(expect.anything(), { onboardingStartedAt: expect.any(String) });
  expect(container.querySelector('[data-onboarding-step="j0"]')).toBeNull();
  await act(async () => { resolve({ ok: true, value: {} }); await Promise.resolve(); });
  expect(container.querySelector('[data-onboarding-step="j0"]')).not.toBeNull();
});

it("dismisses before choosing without a write", async () => {
  await mount(); await click("×");
  expect(bridge.write).not.toHaveBeenCalled(); expect(home).not.toHaveBeenCalled();
});
it("ignores a late start acknowledgement after dismissal", async () => {
  let resolve!: (value: { ok: true; value: object }) => void;
  bridge.write.mockReturnValueOnce(new Promise((r) => { resolve = r; }));
  await mount(); await click("Use without an account on this computer"); await click("×");
  await act(async () => { resolve({ ok: true, value: {} }); await Promise.resolve(); });
  expect(container.querySelector('[data-onboarding-step="j0"]')).toBeNull();
  expect(home).not.toHaveBeenCalled(); expect(close).toHaveBeenCalledOnce();
});

it("resumes at machines when onboardingStartedAt is persisted and identity is already confirmed", async () => {
  const { readWelcomeOpen } = await import("./identityEditorStore.ts");
  bridge.read.mockResolvedValue({ ok: true, value: { onboardingStartedAt: "2026-12-09T00:00:00Z" } });
  container = document.createElement("div"); document.body.appendChild(container); root = createRoot(container);
  await act(async () => {
    root.render(
      <WelcomePopup
        client={{} as HostClient}
        identity={{ ...identity, needsConfirmation: false }}
        save={save}
        replay={false}
        onClose={close}
        onHome={home}
      />,
    );
    await Promise.resolve();
  });
  expect(readWelcomeOpen()).toBe(true);
  expect([...container.querySelectorAll("button")].some((b) => b.textContent === "Machines next")).toBe(true);
});

it("shows signed-in greeting instead of 'Sign-in comes later' when identity is account-bound", async () => {
  container = document.createElement("div"); document.body.appendChild(container); root = createRoot(container);
  await act(async () => {
    root.render(
      <WelcomePopup
        client={{} as HostClient}
        identity={{ ...identity, account: "account" }}
        save={save}
        replay={false}
        onClose={close}
        onHome={home}
      />,
    );
    await Promise.resolve();
  });
  expect(container.textContent).toContain("Your account is signed in");
  expect(container.textContent).not.toContain("Sign-in comes later");
  expect(container.textContent).not.toContain("Use without an account");
  expect([...container.querySelectorAll("button")].some((b) => b.textContent === "Continue")).toBe(true);
});

it("names a full disk when the welcome progress cannot be saved, and the same button retries (#5619)", async () => {
  bridge.write
    .mockResolvedValueOnce({ ok: false, error: "appearance settings not saved: No space left on device (os error 28)", unsupported: false })
    .mockResolvedValueOnce({ ok: true, value: {} });
  await mount();
  await click("Use without an account on this computer");
  const alert = container.querySelector('[data-onboarding-diagnostics-banner="disk_full"]');
  expect(alert?.textContent).toContain("Not enough free storage");
  expect(alert?.textContent).toContain("Free up disk space on this device");
  expect(container.textContent).not.toContain("Could not save your welcome progress");
  await click("Use without an account on this computer");
  expect(container.querySelector("[data-onboarding-diagnostics-banner]")).toBeNull();
  expect(container.querySelector('[data-welcome-step="greeting"]')).toBeNull();
  expect(bridge.write).toHaveBeenCalledTimes(2);
});
it("keeps the generic copy for a save failure it cannot name", async () => {
  bridge.write.mockResolvedValueOnce({ ok: false, error: "The host did not persist the requested settings.", unsupported: false });
  await mount();
  await click("Use without an account on this computer");
  expect(container.querySelector('[role="alert"]')?.textContent).toBe("Could not save your welcome progress. Please try again.");
});

it("says it is loading, not saving, while the setup state is read", async () => {
  bridge.read.mockReturnValue(new Promise(() => {}));
  await mount();
  expect(container.querySelector('[role="status"]')?.textContent).toBe("Loading setup…");
  expect(container.textContent).not.toContain("Saving");
});
it("explains a failed load with its real reason, and recovers with Try again", async () => {
  bridge.read
    .mockResolvedValueOnce({ ok: false, error: "The host returned invalid client settings.", unsupported: false })
    .mockResolvedValueOnce({ ok: true, value: {} });
  await mount();
  expect(container.textContent).toContain("Could not load setup state.");
  expect(container.textContent).not.toContain("Could not save your welcome progress");
  expect(container.querySelector("[data-onboarding-diagnostics-banner]")?.textContent).toContain("The host returned invalid client settings.");
  await click("Try again");
  expect(container.querySelector("[data-onboarding-diagnostics-banner]")).toBeNull();
  expect(container.querySelector('[data-welcome-step="greeting"]')).not.toBeNull();
});
it("shows the reason of a read that threw", async () => {
  bridge.read.mockRejectedValue(new Error("Settings reader stopped."));
  await mount();
  expect(container.querySelector("[data-onboarding-diagnostics-banner]")?.textContent).toContain("Settings reader stopped.");
});
it("keeps exactly one retry for a load failure the diagnostics call not retryable", async () => {
  bridge.read
    .mockResolvedValueOnce({ ok: false, error: "client settings: Permission denied (os error 13)", unsupported: false })
    .mockResolvedValueOnce({ ok: true, value: {} });
  await mount();
  expect(container.querySelector('[data-onboarding-diagnostics-banner="os_permission_denied"]')).not.toBeNull();
  expect([...container.querySelectorAll("button")].filter((b) => b.textContent === "Try again")).toHaveLength(1);
  await click("Try again");
  expect(container.querySelector('[data-welcome-step="greeting"]')).not.toBeNull();
});
it("lets a person skip a failed load, and remembers it", async () => {
  bridge.read.mockResolvedValue({ ok: false, error: "offline", unsupported: false });
  await mount();
  expect(readWelcomeDismissed()).toBe(false);
  await click("Skip for now");
  expect(close).toHaveBeenCalledOnce();
  expect(bridge.write).not.toHaveBeenCalled();
  expect(readWelcomeDismissed()).toBe(true);
});
it.each(["×", "Escape"])("remembers a dismissal with %s", async (how) => {
  await mount();
  if (how === "×") await click("×");
  else act(() => { container.querySelector('[role="dialog"]')!.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })); });
  expect(close).toHaveBeenCalledOnce();
  expect(readWelcomeDismissed()).toBe(true);
});
it("forgets the dismissal when the welcome is replayed", async () => {
  localStorage.setItem(WELCOME_DISMISSED_KEY, "1");
  await mount(true);
  expect(readWelcomeDismissed()).toBe(false);
  expect([...container.querySelectorAll("button")].some((b) => b.textContent === "Providers next")).toBe(true);
});
it("keeps the first run closed after a finished replay", async () => {
  localStorage.setItem(WELCOME_DISMISSED_KEY, "1");
  await mount(true); await click("Providers next"); await click("Preferences next");
  expect(close).toHaveBeenCalledOnce();
  expect(readWelcomeDismissed()).toBe(true);
});
it("still closes when the browser refuses storage", async () => {
  const refuse = vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => { throw new Error("storage refused"); });
  await mount(); await click("×");
  refuse.mockRestore();
  expect(close).toHaveBeenCalledOnce();
});
