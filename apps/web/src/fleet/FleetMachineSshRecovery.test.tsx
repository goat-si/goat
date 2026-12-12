// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { FleetSnapshot } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { V1I18n } from "../i18n.tsx";
import { createGoat2FleetAdapter } from "./fleetAdapter.ts";
import { FleetMachinesTable } from "./FleetMachinesTable.tsx";
import { IME_ESCAPE_SHAPES, imeEscape, plainEscape } from "../test/imeKeyEvents.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
let root: Root;
let container: HTMLDivElement;
const snapshot = { machines: [
  { status: { machine: { nodeId: "peer-a", name: "Peer A" }, state: "offline", lastSeenAt: "2026-12-01T12:00:00Z" } },
  { status: { machine: { nodeId: "peer-b", name: "Peer B" }, state: "online" } },
] } as unknown as FleetSnapshot;

const client = { getSnapshot: () => ({ connection: "open" }), command: vi.fn(), setDocumentHidden: vi.fn() } as unknown as HostClient;
/** Renders the table from a fresh fleet view, as each fleet update does. */
function renderTable() {
  const view = createGoat2FleetAdapter(() => Date.parse("2026-12-02T00:00:00Z"))(snapshot, true, false);
  act(() => root.render(<V1I18n><HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><FleetMachinesTable view={view} live selected={null} hostControls={{}} statusNotice={null} onSelect={vi.fn()} onOpenSettings={vi.fn()} dotOf={() => "currentColor"} machineLine={() => "Offline"} /></HostProvider></V1I18n>));
}
beforeEach(() => {
  container = document.createElement("div"); document.body.appendChild(container); root = createRoot(container);
  renderTable();
});
afterEach(() => { act(() => root.unmount()); container.remove(); vi.restoreAllMocks(); });
function click(selector: string) {
  const el = document.querySelector<HTMLButtonElement>(selector);
  expect(el, selector).not.toBeNull();
  act(() => el!.click());
}
function openRecovery() {
  click('[data-fleet-host-menu-trigger="peer-a"]');
  click('[data-fleet-action="ssh-recovery"]');
}
it("offers recovery only for the offline row and opens guidance from its menu", () => {
  click('[data-fleet-host-menu-trigger="peer-b"]');
  expect(document.querySelector('[data-fleet-action="ssh-recovery"]')).toBeNull();
  click('[data-fleet-host-menu-trigger="peer-b"]');
  openRecovery();
  const dialog = document.querySelector('[role="dialog"]');
  expect(dialog?.textContent).toContain("Peer A");
  // Last seen in the reader's locale, not the raw timestamp.
  expect(dialog?.textContent).toContain(new Date("2026-12-01T12:00:00Z").toLocaleString("en"));
  expect(dialog?.textContent).not.toContain("2026-12-01T12:00:00Z");
  expect(dialog?.textContent).toContain("goat2-host service status");
  expect(dialog?.textContent).toContain("goat2-host service restart");
  expect(dialog?.textContent).toContain("ssh <user>@<address>");
  expect(dialog?.textContent).toMatch(/app-owned host/i);
  expect(dialog?.textContent).toMatch(/service-installed host/i);
  act(() => document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })));
  expect(document.querySelector('[role="dialog"]')).toBeNull();
});
it("keeps keyboard focus where the reader put it when the fleet updates", () => {
  openRecovery();
  const restart = document.querySelectorAll<HTMLButtonElement>("[data-fleet-copy-recovery]")[2]!;
  act(() => restart.focus());
  expect(document.activeElement).toBe(restart);
  renderTable();
  expect(document.querySelector('[role="dialog"]')).not.toBeNull();
  expect(document.activeElement).toBe(restart);
});
it.each([true, false])("reports clipboard outcome: success=%s", async (success) => {
  const writeText = success ? vi.fn().mockResolvedValue(undefined) : vi.fn().mockRejectedValue(new Error("denied"));
  vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
  openRecovery();
  await act(async () => { document.querySelector<HTMLButtonElement>('[data-fleet-copy-recovery]')!.click(); });
  expect(writeText).toHaveBeenCalledOnce();
  expect(document.querySelector('[role="status"]')?.textContent).toMatch(success ? /copied/i : /could not copy/i);
  vi.unstubAllGlobals();
});

it("keeps the recovery guidance open for an IME composition's Escape and closes it on a plain one (issue 5566)", () => {
  openRecovery();
  for (const shape of IME_ESCAPE_SHAPES) act(() => document.dispatchEvent(imeEscape(shape)));
  expect(document.querySelector('[role="dialog"]')).not.toBeNull();
  act(() => document.dispatchEvent(plainEscape()));
  expect(document.querySelector('[role="dialog"]')).toBeNull();
});
