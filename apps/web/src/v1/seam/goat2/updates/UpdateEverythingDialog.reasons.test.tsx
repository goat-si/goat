// @vitest-environment jsdom
// #4264: the Update dialog says why a machine could not be checked or updated from here (an older GOAT 2, a slow
// Pen relay, still checking, update it on that machine) in the person's language, instead of a bare
// "did not answer in 30 s".
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CommandValue } from "@goat2/contracts-rs";
import { HostClient } from "../../../../host/client.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import type { OutboxEntry } from "../../../../host/outbox.ts";
import type { ConnectionState, Transport } from "../../../../host/transport.ts";
import type { ClientFrame, HostFrame } from "../../../../host/wire.ts";
import { setWebLocaleForTest, type WebLocale } from "../../../../i18n/index.ts";
import { V1I18n } from "../i18n.tsx";
import { UpdateEverythingDialog } from "./UpdateEverythingDialog.tsx";
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

class ScriptedTransport implements Transport {
  state: ConnectionState = "connecting";
  sent: Array<Readonly<Record<string, unknown>>> = [];
  private frames = new Set<(f: HostFrame) => void>();
  private states = new Set<(s: ConnectionState) => void>();
  send(f: ClientFrame) { this.sent.push(f as unknown as Readonly<Record<string, unknown>>); }
  onFrame(cb: (f: HostFrame) => void) { this.frames.add(cb); return () => this.frames.delete(cb); }
  onState(cb: (s: ConnectionState) => void) { this.states.add(cb); return () => this.states.delete(cb); }
  close() { this.setState("closed"); }
  setState(next: ConnectionState) { this.state = next; for (const cb of this.states) cb(next); }
  checks() { return this.sent.filter((f) => f["type"] === "fleet_update_check"); }
  replyToLastCheck(value: unknown) {
    const reqId = this.checks().at(-1)?.["reqId"];
    if (typeof reqId !== "string") throw new Error("expected a fleet_update_check frame");
    for (const cb of this.frames) cb({ type: "command_result", reqId, ok: true, value: value as CommandValue });
  }
}

const WIN = "goat2-pen-desktop-7ita50e";
const OLD = "goat2-pen-old-mac";
const SLOW = "goat2-pen-slow-box";
// As goat2-host answers when the Windows machine reported itself over Pen (fleet_member, #4264).
const blocked = { updateAvailable: true, selectable: false, reason: "update_on_machine" };
const check = {
  checkedAt: "2026-12-07T12:00:00.000Z",
  checkingMore: false,
  appAndServers: [
    { id: "dev-win:server", host: WIN, machineLabel: "desktop-7ita50e", platform: "windows-x64", isLocal: false,
      kind: "host_server", currentVersion: "0.1.0-nightly.20261207.3", availableVersion: "0.1.0-nightly.20261207.4", ...blocked },
  ],
  runtimes: [
    { id: "dev-win:codex", host: WIN, machineLabel: "desktop-7ita50e", runtime: "codex", kind: "provider_cli",
      openCodexRole: null, currentVersion: "0.172.0", availableVersion: "0.174.0", ...blocked },
  ],
  timedOutHosts: [SLOW],
  errors: [
    { host: OLD, reason: "host_too_old",
      error: "old-mac runs an older GOAT 2 that cannot report its updates over Pen. Update GOAT 2 on old-mac itself (open GOAT 2 there and choose Update, or run `goat2 update` there), then check again." },
    { host: SLOW, reason: "relay_slow",
      error: "slow-box is linked through the Pen relay and did not answer the update check in 20 s; the relay may be slow. Check again." },
    { host: WIN, reason: "update_on_machine",
      error: "desktop-7ita50e runs Windows, so GOAT updates it on that machine: open GOAT 2 on desktop-7ita50e and choose Update there, or keep automatic updates on." },
  ],
};

const cleanups: Array<() => void> = [];
beforeEach(() => {
  const origRO = globalThis.ResizeObserver;
  const origMM = window.matchMedia;
  const origGA = Element.prototype.getAnimations;
  Object.defineProperty(globalThis, "ResizeObserver", {
    configurable: true,
    value: class { observe() {} unobserve() {} disconnect() {} },
  });
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    value: vi.fn().mockReturnValue({ matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn() }),
  });
  Object.defineProperty(Element.prototype, "getAnimations", { configurable: true, value: () => [] });
  cleanups.push(() => {
    Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: origRO });
    Object.defineProperty(window, "matchMedia", { configurable: true, value: origMM });
    Object.defineProperty(Element.prototype, "getAnimations", { configurable: true, value: origGA });
  });
});
afterEach(() => {
  while (cleanups.length > 0) cleanups.pop()?.();
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

async function openWith(tab: "app_and_servers" | "runtimes", locale: WebLocale = "en") {
  setWebLocaleForTest(locale);
  const transport = new ScriptedTransport();
  let entries: OutboxEntry[] = [];
  const outbox = { load: () => entries, save: (next: OutboxEntry[]) => { entries = next; } };
  const client = new HostClient(transport, { outbox, cache: null, demo: null });
  transport.setState("open");
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  cleanups.push(() => { act(() => root.unmount()); container.remove(); client.close(); });
  act(() => {
    root.render(
      <V1I18n>
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <UpdateEverythingDialog open={true} onOpenChange={() => {}} initialTab={tab} />
        </HostProvider>
      </V1I18n>,
    );
  });
  act(() => { transport.replyToLastCheck(check); });
  await act(async () => { await Promise.resolve(); await Promise.resolve(); });
  return transport;
}

const el = (selector: string) => {
  const found = document.querySelector<HTMLElement>(selector);
  if (!found) throw new Error("expected " + selector);
  return found;
};

describe("UpdateEverythingDialog machine reasons (#4264)", () => {
  it("says why each machine could not be checked or updated here, and what to do", async () => {
    const transport = await openWith("app_and_servers");
    const slow = el('[data-fleet-timeout="' + SLOW + '"]');
    expect(slow.textContent).toContain(
      "slow-box is linked through the Pen relay and did not answer the update check in time. The relay may be slow; check again.",
    );
    expect(slow.textContent).not.toContain("did not answer in 30 s");
    const old = el('[data-fleet-host-notice="' + OLD + '"]');
    expect(old.textContent).toContain(
      "old-mac runs an older GOAT 2 that cannot report its updates here. Update GOAT 2 on old-mac itself, then check again.",
    );
    const windows = el('[data-fleet-host-notice="' + WIN + '"]');
    expect(windows.textContent).toContain(
      "Update desktop-7ita50e on that machine: open GOAT 2 there and choose Update, or keep its automatic updates on.",
    );
    // Updating there is the only way: the row says so and offers no Retry.
    expect(windows.querySelector("button")).toBeNull();
    expect(el('[data-fleet-row="dev-win:server"]').textContent).toContain("Apply this update on that machine.");

    // An older machine can be checked again once it is updated there.
    act(() => { old.querySelector<HTMLButtonElement>("button")?.click(); });
    expect(transport.checks().at(-1)).toMatchObject({ force: true, hosts: [OLD] });
  });

  it("lists the Windows machine's runtime update as one to apply there, never as a failed check", async () => {
    await openWith("runtimes");
    const section = el('[data-fleet-machine="' + WIN + '"]');
    const header = section.querySelector<HTMLElement>("[data-fleet-machine-header]");
    expect(header?.textContent).toContain("Update desktop-7ita50e on that machine");
    expect(header?.textContent).not.toContain("Could not check for updates.");
    expect(section.textContent).toContain("Apply this update on that machine.");
  });

  it("words the reasons in the person's language", async () => {
    await openWith("app_and_servers", "ko");
    expect(el('[data-fleet-host-notice="' + OLD + '"]').textContent).toContain(
      "old-mac의 GOAT 2가 오래된 버전이라 업데이트 정보를 여기로 알려 줄 수 없어요.",
    );
    expect(el('[data-fleet-timeout="' + SLOW + '"]').textContent).toContain("릴레이가 느릴 수 있으니 다시 확인하세요.");
  });
});
