// @vitest-environment jsdom
// What a person sees on the Runtimes tab: one section per machine, each listing its runtimes.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CommandValue } from "@goat2/contracts-rs";
import { HostClient } from "../../../../host/client.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import type { OutboxEntry } from "../../../../host/outbox.ts";
import type { ConnectionState, Transport } from "../../../../host/transport.ts";
import type { ClientFrame, HostFrame } from "../../../../host/wire.ts";
import { setWebLocaleForTest } from "../../../../i18n/index.ts";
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
  replyToLastCheck(value: unknown) {
    const reqId = this.sent.filter((f) => f["type"] === "fleet_update_check").at(-1)?.["reqId"];
    if (typeof reqId !== "string") throw new Error("expected a fleet_update_check frame");
    for (const cb of this.frames) cb({ type: "command_result", reqId, ok: true, value: value as CommandValue });
  }
}

// Rows exactly as goat2-host serializes FleetRuntimeUpdateEntry / FleetServerUpdateEntry.
const runtime = (target: string, host: string, label: string, name: string, over: Record<string, unknown> = {}) => ({
  id: target + ":" + name, host, machineLabel: label, runtime: name,
  kind: name === "opencodex" ? "opencodex" : "provider_cli", openCodexRole: null,
  currentVersion: "1.0.0", availableVersion: "1.1.0", updateAvailable: true, selectable: true, ...over,
});
const upToDate = { availableVersion: "1.0.0", updateAvailable: false, selectable: false, reason: "up_to_date" };
const hostCheck = {
  checkedAt: "2026-12-04T12:00:00.000Z",
  checkingMore: false,
  appAndServers: [
    { id: "dev-cc02:server", host: "goat2-cc-02", machineLabel: "cc-02", platform: "linux", isLocal: false,
      kind: "host_server", currentVersion: "0.3.0", availableVersion: "0.4.0", updateAvailable: true, selectable: true },
  ],
  runtimes: [
    runtime("dev-cc01", "goat2-cc-01", "cc-01", "agy", { currentVersion: "1.5.22", availableVersion: "1.5.24" }),
    runtime("dev-cc01", "goat2-cc-01", "cc-01", "codex", { currentVersion: "0.172.0", availableVersion: "0.174.0" }),
    runtime("dev-cc01", "goat2-cc-01", "cc-01", "opencodex", { openCodexRole: "child", ...upToDate }),
    runtime("local", "local", "This Mac", "claude"),
    runtime("local", "local", "This Mac", "opencodex", { openCodexRole: "home" }),
    runtime("dev-cc02", "goat2-cc-02", "cc-02", "codex"),
    runtime("dev-cc02", "goat2-cc-02", "cc-02", "pi"),
  ],
  timedOutHosts: ["goat2-cc-03"],
  errors: [{ host: "goat2-cc-03", error: "cc-03 did not answer in 30 s" }],
};

const cleanups: Array<() => void> = [];
beforeEach(() => {
  setWebLocaleForTest("en");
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

async function openRuntimesWith(check: unknown) {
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
          <UpdateEverythingDialog open={true} onOpenChange={() => {}} initialTab="runtimes" />
        </HostProvider>
      </V1I18n>,
    );
  });
  act(() => { transport.replyToLastCheck(check); });
  await act(async () => { await Promise.resolve(); await Promise.resolve(); });
  return transport;
}

const machine = (host: string) => {
  const el = document.querySelector<HTMLElement>('[data-fleet-machine="' + host + '"]');
  if (!el) throw new Error("expected a section for machine " + host);
  return el;
};
const header = (host: string) => machine(host).querySelector<HTMLElement>("[data-fleet-machine-header]");
const checkbox = (el: Element | null | undefined) => {
  const box = el?.querySelector<HTMLElement>('[data-slot="checkbox"]');
  if (!box) throw new Error("expected a checkbox");
  return box;
};
const applyLabel = () => document.querySelector("[data-fleet-update-apply]")?.textContent;

describe("Runtimes tab grouped by machine", () => {
  it("lists two runtimes of one machine under one machine header, this machine first", async () => {
    await openRuntimesWith(hostCheck);

    const order = Array.from(document.querySelectorAll("[data-fleet-machine]")).map((el) =>
      el.getAttribute("data-fleet-machine"));
    expect(order).toEqual(["local", "goat2-cc-01", "goat2-cc-02", "goat2-cc-03"]);

    const cc01 = machine("goat2-cc-01");
    expect(header("goat2-cc-01")?.textContent).toContain("cc-01");
    const rows = Array.from(cc01.querySelectorAll<HTMLElement>("[data-fleet-row]")).map((row) =>
      row.getAttribute("data-fleet-row"));
    // Its OpenCodex is already on the latest version, so it gets no row.
    expect(rows).toEqual(["dev-cc01:agy", "dev-cc01:codex"]);
    // The machine name is said once, in the header, never again on each runtime row.
    for (const row of cc01.querySelectorAll("[data-fleet-row]")) expect(row.textContent).not.toContain("cc-01");
    expect(cc01.querySelector('[data-fleet-row="dev-cc01:codex"]')?.textContent).toContain("Codex");
    expect(cc01.querySelector('[data-fleet-row="dev-cc01:codex"]')?.textContent).toContain("0.172.0 \u2192 0.174.0");
    expect(cc01.querySelector('[data-fleet-row="dev-cc01:agy"]')?.textContent).toContain("1.5.22 \u2192 1.5.24");

    expect(header("local")?.textContent).toContain("This machine");
  });

  it("shows the OpenCodex role and machine status once per machine", async () => {
    await openRuntimesWith(hostCheck);

    expect(header("local")?.textContent).toContain("Home");
    expect(header("goat2-cc-01")?.textContent).toContain("Child");
    expect(header("goat2-cc-02")?.textContent).not.toMatch(/Home|Child/u);
    for (const row of document.querySelectorAll("[data-fleet-row]")) expect(row.textContent).not.toMatch(/Home|Child/u);

    // The server line is inside the machine, shown when it is opened.
    expect(machine("goat2-cc-02").querySelector("[data-fleet-machine-body]")?.textContent).toContain("GOAT server 0.3.0 \u2192 0.4.0");
    const offline = machine("goat2-cc-03");
    expect(offline.textContent).toContain("cc-03 did not answer in 30 s");
    expect(offline.querySelectorAll("[data-fleet-row]").length).toBe(0);
    expect(document.body.textContent?.match(/cc-03 did not answer/gu)?.length).toBe(1);
  });

  it("selects or clears one machine's runtimes, or every runtime at once", async () => {
    await openRuntimesWith(hostCheck);
    // Scoped to the active Runtimes tab: counts only the 6 runtime updates (not the cc-02 server on the Apps tab).
    expect(applyLabel()).toBe("Update 6");

    act(() => { checkbox(header("goat2-cc-01")).click(); });
    expect(applyLabel()).toBe("Update 4");
    expect(checkbox(machine("goat2-cc-01").querySelector('[data-fleet-row="dev-cc01:agy"]')).getAttribute("aria-checked")).toBe("false");
    expect(checkbox(machine("goat2-cc-02").querySelector('[data-fleet-row="dev-cc02:pi"]')).getAttribute("aria-checked")).toBe("true");

    act(() => { checkbox(machine("goat2-cc-01").querySelector('[data-fleet-row="dev-cc01:agy"]')).click(); });
    expect(checkbox(header("goat2-cc-01")).getAttribute("aria-checked")).toBe("mixed");

    const all = document.querySelector("[data-fleet-select-all]");
    act(() => { checkbox(all).click(); });
    expect(applyLabel()).toBe("Update 6");
    act(() => { checkbox(all).click(); });
    expect(document.querySelector("[data-fleet-update-apply]")).toBeNull();
  });

  // Owner report 2026-12-05: two machines that were off on Pen showed as "goat2-pen-desktop-win"
  // with ssh's "Connection closed by UNKNOWN port 65535". The host now sends a sentence; the
  // machine is named as Pen names it, never by the ssh alias GOAT dialed.
  it("names a machine that could not be checked by its Pen name, with the host's reason", async () => {
    const offline = "desktop-win is offline on Pen, so GOAT cannot check it now; it is checked again once Pen sees it (turn it on, or run `goat2-pen up` there).";
    await openRuntimesWith({
      ...hostCheck,
      timedOutHosts: [],
      errors: [
        { host: "goat2-pen-desktop-win", error: offline },
        { host: "goat2-dev-pen-travel-mbp", error: "Pen could not reach travel-mbp." },
        { host: "pen-production", error: "pen-production did not answer on SSH." },
      ],
    });
    const win = header("goat2-pen-desktop-win");
    expect(win?.textContent).toContain("desktop-win");
    expect(win?.textContent).not.toContain("goat2-pen-");
    expect(machine("goat2-pen-desktop-win").textContent).toContain(offline);
    expect(header("goat2-dev-pen-travel-mbp")?.textContent).not.toContain("goat2-dev-pen-");
    expect(header("goat2-dev-pen-travel-mbp")?.textContent).toContain("travel-mbp");
    // An ssh host whose own name starts with pen- keeps its name.
    expect(header("pen-production")?.textContent).toContain("pen-production");
  });

  it("says in plain words why a runtime's latest version cannot be checked", async () => {
    await openRuntimesWith({
      ...hostCheck,
      timedOutHosts: [], errors: [], appAndServers: [],
      runtimes: [
        runtime("local", "local", "This Mac", "cursor", { availableVersion: undefined, updateAvailable: false, selectable: false, reason: "latest_version_no_feed" }),
        runtime("local", "local", "This Mac", "agy", { availableVersion: undefined, updateAvailable: false, selectable: false, reason: "latest_version_feed_unreachable" }),
      ],
    });
    expect(document.querySelector('[data-fleet-row="local:cursor"]')?.textContent).toContain(
      "Cursor publishes no version feed, so its latest version cannot be checked here.");
    expect(document.querySelector('[data-fleet-row="local:agy"]')?.textContent).toContain(
      "Could not reach the release feed. Check again later.");
    expect(document.body.textContent).not.toContain("latest_version_");
  });
});
