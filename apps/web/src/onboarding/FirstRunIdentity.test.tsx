// @vitest-environment jsdom
// Part 10 first run (PRD part10 identity.md "첫 실행"): what a person sees on a fresh machine. The host answers
// identity_read / identity_set through a real HostClient over a scripted transport.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, beforeAll } from "vitest";
import type { MachineIdentity } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame } from "../host/wire.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { closeReplay, openWelcomeReplay } from "./identityEditorStore.ts";
import { FirstRunIdentityGate, prefetchFirstRunIdentityViews } from "./FirstRunIdentityGate.tsx";
import { readWelcomeDismissed, WELCOME_DISMISSED_KEY, WELCOME_IN_PROGRESS_KEY } from "./welcomeProgress.ts";
// The surface is a deferred chunk (Perf-R6): load it once so the test renders it synchronously.
beforeAll(() => prefetchFirstRunIdentityViews(), 30_000);

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

class ScriptedTransport implements Transport {
  state: ConnectionState = "open";
  readonly sent: ClientFrame[] = [];
  private readonly frameCbs = new Set<(frame: HostFrame) => void>();
  private readonly stateCbs = new Set<(state: ConnectionState) => void>();
  send(frame: ClientFrame): void { this.sent.push(frame); }
  onFrame(cb: (frame: HostFrame) => void): () => void { this.frameCbs.add(cb); return () => { this.frameCbs.delete(cb); }; }
  onState(cb: (state: ConnectionState) => void): () => void { this.stateCbs.add(cb); return () => { this.stateCbs.delete(cb); }; }
  emit(frame: unknown): void { for (const cb of [...this.frameCbs]) cb(frame as HostFrame); }
  close(): void { this.state = "closed"; }
  last<T extends ClientFrame["type"]>(type: T): Extract<ClientFrame, { type: T }> | undefined {
    return this.sent.filter((f): f is Extract<ClientFrame, { type: T }> => f.type === type).at(-1);
  }
}

const since = "2026-12-05T00:00:00.000Z";
function hostStatus(t: ScriptedTransport, machineIdentity: boolean) {
  const sub = t.last("subscribe_host_status");
  expect(sub).toBeDefined();
  t.emit({
    type: "host_status",
    subId: sub!.subId,
    pressure: { level: "ok", since, reasons: [], loadPerCore: 0.2, eventLoopDelayMs: null },
    disk: { level: "ok", since, availableBytes: 80 * 2 ** 30, totalBytes: 256 * 2 ** 30 },
    admission: { running: 0, waiting: 0, waitingThreadIds: [], maxRuns: null },
    ...(machineIdentity ? { machineIdentity: true } : {}),
  });
}

const fresh: MachineIdentity = {
  machineName: "juns-macbook-pro",
  suggestedOwnerName: "Jun Kim",
  account: "anonymous",
  tailscale: "running",
  machines: 2,
  needsConfirmation: true,
};

let cleanup: (() => void) | null = null;

async function flush() {
  await act(async () => { await Promise.resolve(); await Promise.resolve(); });
}

async function mountFirstRun(identity: MachineIdentity | null, machineIdentity = true, greeting = false, unsupported = false, dismissedBefore = false) {
  const transport = new ScriptedTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(createElement(HostProvider, {
      value: { client, now: () => new Date(since), desktop: true, build: null },
      children: createElement(FirstRunIdentityGate),
    }));
  });
  cleanup = () => { act(() => root.unmount()); container.remove(); };
  act(() => hostStatus(transport, machineIdentity));
  await flush();
  if (identity !== null) {
    const read = transport.last("identity_read");
    expect(read, "the host is asked once it advertises machineIdentity").toBeDefined();
    act(() => transport.emit({ type: "command_result", reqId: read!.reqId, ok: true, value: { identity } }));
    await flush();
  }
  if (identity?.needsConfirmation && !dismissedBefore) {
    const readSettings = transport.sent.find((f) => (f as { type: string }).type === "client_settings_get") as unknown as { reqId: string } | undefined;
    expect(readSettings).toBeDefined();
    act(() => transport.emit(unsupported
      ? { type: "command_result", reqId: readSettings!.reqId, ok: false, error: { code: "unavailable", reason: "unsupported", message: "Unsupported", retryable: false } }
      : { type: "command_result", reqId: readSettings!.reqId, ok: true, value: {} }));
    await flush();
    if (!greeting && !unsupported) await startWelcome(transport);
  }
  return { transport, container };
}

// O1 writes onboardingStartedAt and moves on only after the host acknowledges that exact value.
async function startWelcome(transport: ScriptedTransport) {
  act(() => button("Use without an account on this computer")!.click());
  const update = transport.sent.find((f) => (f as { type: string }).type === "client_settings_update") as unknown as { reqId: string; patch: { onboardingStartedAt?: unknown } } | undefined;
  expect(update?.patch.onboardingStartedAt, "O1 records when onboarding started").toEqual(expect.any(String));
  act(() => transport.emit({ type: "command_result", reqId: update!.reqId, ok: true, value: { onboardingStartedAt: update!.patch.onboardingStartedAt } }));
  await flush();
}

function screen(): HTMLElement | null {
  return document.body.querySelector<HTMLElement>('[data-onboarding-step="j0"]');
}

function field(label: string): HTMLInputElement {
  const labelled = [...document.body.querySelectorAll<HTMLLabelElement>("label")].find((l) => l.textContent?.trim().startsWith(label));
  expect(labelled, "field " + label).toBeDefined();
  const input = document.getElementById(labelled!.htmlFor) as HTMLInputElement | null;
  expect(input).not.toBeNull();
  return input!;
}

function button(text: string): HTMLButtonElement | undefined {
  return [...document.body.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.trim() === text);
}

function type(input: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
  act(() => {
    setter.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

beforeEach(() => {
  window.matchMedia = () => ({ matches: true, media: "", onchange: null, addListener() {}, removeListener() {}, addEventListener() {}, removeEventListener() {}, dispatchEvent() { return true; } });
  setWebLocaleForTest(null);
  localStorage.clear();
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
});

describe("first run: owner name and this machine's name", () => {
  it("never appears on a host that cannot keep the names", async () => {
    const { transport } = await mountFirstRun(null, false);
    expect(transport.last("identity_read")).toBeUndefined();
    expect(screen()).toBeNull();
  });

  it("shows the owner name from Tailscale, this machine's name, and the honest no-account state", async () => {
    await mountFirstRun(fresh, true, false, true);
    const s = screen();
    expect(s, "first run is on screen").not.toBeNull();
    expect(s!.closest('[role="dialog"]')).not.toBeNull();
    expect(s!.textContent).toContain("Name your machines");
    expect(field("Your name").value).toBe("Jun Kim");
    expect(field("This machine").value).toBe("juns-macbook-pro");
    expect(s!.textContent).toContain("Using this computer without an account");
    expect(s!.textContent).toContain("You can sign in later. Nothing is lost.");
    // No pretend login: nothing says signed in, and there is no sign-in button that cannot work.
    expect(s!.textContent).not.toMatch(/signed in/i);
    expect(button("Sign in")).toBeUndefined();
    expect(button("Continue")).toBeDefined();
    expect(s!.textContent).toContain("Other machines see this computer as juns-macbook-pro.");
  });

  it("saves both names through the host and goes away", async () => {
    const { transport } = await mountFirstRun(fresh);
    type(field("Your name"), "병준");
    await act(async () => { button("Continue")!.click(); });
    const set = transport.last("identity_set");
    expect(set).toMatchObject({ type: "identity_set", ownerName: "병준", machineName: "juns-macbook-pro" });
    act(() => transport.emit({
      type: "command_result", reqId: set!.reqId, ok: true,
      value: { identity: { ...fresh, ownerName: "병준", needsConfirmation: false } },
    }));
    await flush();
    expect(screen()).toBeNull();
  });

  // Issue 5660: typing "안녕" with macOS Korean 2-Set and pressing Return while the last syllable composes must not submit the
  // form; the next Return saves the whole name once. jsdom has no implicit submission: an Enter keydown nobody prevented
  // submits the field's form, as a browser does.
  it("never saves on the Return that ends a Korean composition; the next Return saves the whole name once", async () => {
    const { transport } = await mountFirstRun(fresh);
    const owner = field("Your name");
    type(owner, "안녕");
    const stamp = <E extends Event>(event: E, timeStamp: number): E => (Object.defineProperty(event, "timeStamp", { value: timeStamp }), event);
    const enter = (keyCode: number, isComposing: boolean, timeStamp: number) => {
      const down = stamp(new KeyboardEvent("keydown", { key: "Enter", isComposing, bubbles: true, cancelable: true }), timeStamp);
      Object.defineProperty(down, "keyCode", { value: keyCode });
      act(() => { owner.dispatchEvent(down); });
      if (!down.defaultPrevented) act(() => owner.form!.requestSubmit());
    };
    // Chrome: the composing keydown, compositionend, then the same press again as a plain Enter.
    enter(229, true, 1_000);
    act(() => { owner.dispatchEvent(stamp(new CompositionEvent("compositionend", { bubbles: true, data: "녕" }), 1_002)); });
    enter(13, false, 1_000);
    act(() => { owner.dispatchEvent(new KeyboardEvent("keyup", { key: "Enter", bubbles: true })); });
    await flush();
    expect(transport.last("identity_set")).toBeUndefined();
    expect(screen()).not.toBeNull();
    enter(13, false, 1_500);
    await flush();
    expect(transport.sent.filter((f) => f.type === "identity_set")).toHaveLength(1);
    expect(transport.last("identity_set")).toMatchObject({ ownerName: "안녕", machineName: "juns-macbook-pro" });
  });

  it("asks before keeping an image hostname that many machines share (the cursor case)", async () => {
    const { transport } = await mountFirstRun({ ...fresh, machineName: "cursor", sharedName: "image_hostname" });
    const s = screen()!;
    expect(s.textContent).toContain("Many machines are called “cursor”");
    expect(button("Continue"), "the shared name is never confirmed by a plain Continue").toBeUndefined();
    expect(button("Use “cursor” anyway")).toBeDefined();

    type(field("This machine"), "cc-11");
    expect(screen()!.textContent).not.toContain("Many machines are called");
    await act(async () => { button("Continue")!.click(); });
    expect(transport.last("identity_set")).toMatchObject({ machineName: "cc-11" });
  });

  it("offers the computer's own name when the hostname is shared", async () => {
    await mountFirstRun({ ...fresh, machineName: "localhost", sharedName: "image_hostname", suggestedMachineName: "studio-mac" });
    expect(field("This machine").value).toBe("studio-mac");
    expect(button("Continue")).toBeDefined();
  });

  it("names another tailnet device with the same name", async () => {
    await mountFirstRun({ ...fresh, machineName: "mac-studio", sharedName: "tailnet_duplicate" });
    expect(screen()!.textContent).toContain("Another device on your tailnet is also called “mac-studio”");
  });

  it("refuses a machine name Pen cannot take before asking the host", async () => {
    const { transport } = await mountFirstRun(fresh);
    type(field("This machine"), "Home Mac");
    expect(screen()!.textContent).toContain("Use lowercase letters, digits, dots, dashes or underscores");
    expect(button("Continue")!.disabled).toBe(true);
    type(field("This machine"), "home-mac");
    type(field("Your name"), "   ");
    expect(button("Continue")!.disabled).toBe(true);
    expect(transport.last("identity_set")).toBeUndefined();
  });

  it("says when Tailscale is off, and keeps the screen with the host's reason when a save fails", async () => {
    const { transport } = await mountFirstRun({ ...fresh, tailscale: "stopped", suggestedOwnerName: null }, true, false, true);
    expect(screen()!.textContent).toContain("Turn on Tailscale to reach your other machines");
    expect(field("Your name").value).toBe("");
    type(field("Your name"), "Jun");
    await act(async () => { button("Continue")!.click(); });
    const set = transport.last("identity_set")!;
    act(() => transport.emit({
      type: "command_result", reqId: set.reqId, ok: false,
      error: { code: 400, reason: "invalid_request", message: "Another machine in your fleet is already called \"juns-macbook-pro\". Pick a different name.", retryable: false },
    }));
    await flush();
    expect(screen()).not.toBeNull();
    expect(screen()!.querySelector('[role="alert"]')?.textContent).toContain("already called");
  });
});

describe("welcome popup", () => {
  it("greets a fresh user before asking for identity", async () => {
    const { transport } = await mountFirstRun(fresh, true, true);
    expect(document.body.textContent).toContain("Use without an account");
    expect(document.body.querySelector('[data-welcome-step="greeting"]')).not.toBeNull();
    expect(screen()).toBeNull();
    await startWelcome(transport);
    expect(screen()!.textContent).toContain("What should I call you and this computer?");
    expect(screen()!.querySelector("[data-identity-account]")).toBeNull();
  });
});

it("does not reopen welcome for an existing confirmed identity", async () => {
  const { transport } = await mountFirstRun({ ...fresh, needsConfirmation: false });
  expect(document.body.querySelector('[data-welcome-step]')).toBeNull();
  expect(transport.sent.some((frame) => (frame as { type: string }).type === "client_settings_get")).toBe(false);
});

describe("a dismissed welcome", () => {
  const dialog = () => document.body.querySelector('[role="dialog"][aria-label="Welcome to GOAT"]');
  afterEach(() => { act(() => closeReplay()); });

  it("stays closed after a reload although the names are still unconfirmed", async () => {
    await mountFirstRun(fresh, true, true);
    expect(dialog()).not.toBeNull();
    act(() => { dialog()!.querySelector<HTMLButtonElement>(".welcome-close")!.click(); });
    expect(dialog()).toBeNull();
    cleanup!();
    const { transport } = await mountFirstRun(fresh, true, true, false, true);
    expect(dialog()).toBeNull();
    expect(screen()).toBeNull();
    expect(transport.sent.some((frame) => (frame as { type: string }).type === "client_settings_get")).toBe(false);
  });

  it("wins over a progress marker an earlier run left behind", async () => {
    localStorage.setItem(WELCOME_DISMISSED_KEY, "1");
    localStorage.setItem(WELCOME_IN_PROGRESS_KEY, "1");
    await mountFirstRun({ ...fresh, needsConfirmation: false });
    expect(dialog()).toBeNull();
  });

  it("never blocks an explicit replay, which forgets it", async () => {
    localStorage.setItem(WELCOME_DISMISSED_KEY, "1");
    await mountFirstRun(fresh, true, true, false, true);
    expect(dialog()).toBeNull();
    act(() => openWelcomeReplay());
    await flush();
    expect(dialog()).not.toBeNull();
    expect(readWelcomeDismissed()).toBe(false);
  });
});
