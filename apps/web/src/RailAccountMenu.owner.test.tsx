// @vitest-environment jsdom
// Part 10 A2 (PRD part10 identity.md "화면: 계정은 왼쪽 아래", Paper A2 · 계정 메뉴 · 계정 없이): the rail avatar shows the
// owner's initial, and its menu the owner name, the honest no-account / Tailscale-only state, the machine count, and
// the way to change the names. Driven by a real HostClient over a scripted transport.
import { act, createElement, Fragment } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi, beforeAll } from "vitest";
import type { MachineIdentity } from "@goat2/contracts-rs";
import { HostClient } from "./host/client.ts";
import { HostProvider } from "./host/HostProvider.tsx";
import { memoryStorage } from "./host/outbox.ts";
import type { ConnectionState, Transport } from "./host/transport.ts";
import type { ClientFrame, HostFrame } from "./host/wire.ts";
import { setWebLocaleForTest } from "./i18n/index.ts";
import { FirstRunIdentityGate, prefetchFirstRunIdentityViews } from "./onboarding/FirstRunIdentityGate.tsx";
import { __resetThemeStoreForTests } from "./hooks/useTheme.ts";
import { RailAccountMenu } from "./RailAccountMenu.tsx";
// The surface is a deferred chunk (Perf-R6): load it once so the test renders it synchronously.
beforeAll(() => prefetchFirstRunIdentityViews(), 30_000);

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

class ScriptedTransport implements Transport {
  state: ConnectionState = "open";
  readonly sent: ClientFrame[] = [];
  private readonly frameCbs = new Set<(frame: HostFrame) => void>();
  send(frame: ClientFrame): void { this.sent.push(frame); }
  onFrame(cb: (frame: HostFrame) => void): () => void { this.frameCbs.add(cb); return () => { this.frameCbs.delete(cb); }; }
  onState(): () => void { return () => {}; }
  emit(frame: unknown): void { for (const cb of [...this.frameCbs]) cb(frame as HostFrame); }
  close(): void { this.state = "closed"; }
  last<T extends ClientFrame["type"]>(type: T): Extract<ClientFrame, { type: T }> | undefined {
    return this.sent.filter((f): f is Extract<ClientFrame, { type: T }> => f.type === type).at(-1);
  }
}

const since = "2026-12-05T00:00:00.000Z";
const confirmed: MachineIdentity = {
  ownerName: "병준",
  machineName: "juns-macbook-pro",
  account: "anonymous",
  tailscale: "running",
  machines: 3,
  needsConfirmation: false,
};

let cleanup: (() => void) | null = null;
async function flush() {
  await act(async () => { await Promise.resolve(); await Promise.resolve(); });
}

async function mountRail(identity: MachineIdentity | null) {
  const transport = new ScriptedTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const onOpen = vi.fn();
  const onOpenMachines = vi.fn();
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(createElement(HostProvider, {
      value: { client, now: () => new Date(since), desktop: true, build: null },
      children: createElement(Fragment, null,
        createElement(RailAccountMenu, { active: false, build: null, platform: "MacIntel", onOpen, onOpenMachines }),
        createElement(FirstRunIdentityGate)),
    }));
  });
  cleanup = () => { act(() => root.unmount()); container.remove(); };
  const sub = transport.last("subscribe_host_status")!;
  act(() => transport.emit({
    type: "host_status", subId: sub.subId,
    pressure: { level: "ok", since, reasons: [], loadPerCore: 0.2, eventLoopDelayMs: null },
    disk: { level: "ok", since, availableBytes: 80 * 2 ** 30, totalBytes: 256 * 2 ** 30 },
    admission: { running: 0, waiting: 0, waitingThreadIds: [], maxRuns: null },
    ...(identity ? { machineIdentity: true } : {}),
  }));
  await flush();
  if (identity) {
    const read = transport.last("identity_read")!;
    act(() => transport.emit({ type: "command_result", reqId: read.reqId, ok: true, value: { identity } }));
    await flush();
  }
  return { container, transport, onOpen, onOpenMachines };
}

function trigger(container: HTMLElement) {
  return container.querySelector<HTMLButtonElement>('button[aria-label="Account and settings"]')!;
}

async function openMenu(container: HTMLElement) {
  await act(async () => { trigger(container).click(); await Promise.resolve(); });
  return document.body.querySelector<HTMLElement>('[data-slot="menu-popup"]')!;
}

function item(popup: HTMLElement, text: string) {
  return [...popup.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((el) => el.textContent?.trim() === text);
}

beforeEach(() => {
  setWebLocaleForTest(null);
  localStorage.clear();
  __resetThemeStoreForTests();
  Object.defineProperty(window, "matchMedia", {
    configurable: true, writable: true,
    value: vi.fn(() => ({ matches: false, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} })),
  });
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class { observe() {} unobserve() {} disconnect() {} };
  }
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
});

describe("rail account menu A2: owner without an account", () => {
  it("shows the owner's initial on the avatar and the owner, no-account and machine count in the menu", async () => {
    const { container, onOpen, onOpenMachines } = await mountRail(confirmed);
    expect(trigger(container).querySelector("[data-rail-account-initial]")?.textContent).toBe("병");

    const popup = await openMenu(container);
    expect(popup.querySelector("[data-rail-account-name]")?.textContent).toBe("병준");
    expect(popup.querySelector("[data-rail-account-subtitle]")?.textContent).toContain("No account · Tailscale only");
    expect(popup.textContent).not.toMatch(/signed in/i);

    const machines = item(popup, "Machines · 3");
    expect(machines, "Machines item with the count").toBeDefined();
    await act(async () => { machines!.click(); });
    expect(onOpenMachines).toHaveBeenCalledTimes(1);

    const reopened = await openMenu(container);
    await act(async () => { item(reopened, "Account")!.click(); });
    expect(onOpen).toHaveBeenCalledWith("/settings/account");
  });

  it("opens the owner and machine name editor from the menu", async () => {
    const { container, transport } = await mountRail(confirmed);
    const popup = await openMenu(container);
    const edit = popup.querySelector<HTMLElement>('[aria-label="Edit owner and machine name"]');
    expect(edit).not.toBeNull();
    await act(async () => { edit!.click(); });
    const editor = document.body.querySelector<HTMLElement>('[data-onboarding-step="j0"][data-onboarding-mode="edit"]');
    expect(editor, "the editor opens").not.toBeNull();
    expect(editor!.textContent).toContain("Owner and machine name");
    const save = [...editor!.querySelectorAll("button")].find((b) => b.textContent === "Save")!;
    await act(async () => { save.click(); });
    expect(transport.last("identity_set")).toMatchObject({ ownerName: "병준", machineName: "juns-macbook-pro" });
  });

  it("keeps the old local header on a host without owner names", async () => {
    const { container, transport } = await mountRail(null);
    expect(transport.last("identity_read")).toBeUndefined();
    expect(trigger(container).querySelector("[data-rail-account-initial]")).toBeNull();
    const popup = await openMenu(container);
    expect(popup.querySelector("[data-rail-account-name]")?.textContent).toBe("Local host");
    expect(popup.textContent).not.toContain("No account");
    expect(popup.querySelector('[aria-label="Edit owner and machine name"]')).toBeNull();
  });
});
