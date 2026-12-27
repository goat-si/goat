// @vitest-environment jsdom
// Part 10 done condition 2 (PRD part10 index.md, identity.md J2-J4): a second Mac with no account finds the first on the
// tailnet and joins with the six-digit code both screens show. On the new Mac (alone in its fleet) the J2 card lists the
// GOAT machines tailnet_peers_list found; Connect shows the code (J3); "Codes match" waits for the other machine and
// closes once joined; a decline brings J2 back with why. On the Home the waiting machine shows in the dock (J4) with the
// same code; Allow answers it. The host is the FakeHost scene behind a real HostClient.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, beforeAll } from "vitest";
import type { CodeJoinOutcome, FleetSnapshot, MachineIdentity } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { CodeJoinGate } from "./CodeJoinGate.tsx";
import { CODE_JOIN_DISMISSED_KEY } from "./codeJoinEligibility.ts";
import { CodeJoinDock } from "./CodeJoinDock.tsx";
import { IME_ESCAPE_SHAPES, imeEscape, plainEscape } from "../test/imeKeyEvents.ts";
import { prefetchAddMachineDialog } from "../fleet/useAddMachine";
// The surfaces are deferred chunks: load them once so the test renders them synchronously.
beforeAll(() => Promise.all([prefetchAddMachineDialog(), CodeJoinGate.preload()]), 30_000);

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = "2026-12-05T10:00:00.000Z";
const officeMac: MachineIdentity = {
  ownerName: "Jun Kim",
  machineName: "office-mac",
  account: "anonymous",
  tailscale: "running",
  machines: 1,
  needsConfirmation: false,
};

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
  localStorage.clear();
  document.body.innerHTML = "";
});

async function settle() {
  for (let i = 0; i < 10; i += 1) {
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
  }
}

async function mount(fake: FakeHost) {
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  act(() => {
    root.render(
      <HostProvider value={{ client, now: () => new Date(NOW), desktop: true, build: null }}>
        <CodeJoinGate />
        <CodeJoinDock />
      </HostProvider>,
    );
  });
  cleanup = () => {
    act(() => root.unmount());
    client.close();
    container.remove();
  };
  await settle();
  return container;
}

function newMac(outcome: CodeJoinOutcome, identity: MachineIdentity = officeMac) {
  const fake = new FakeHost(demoWorld(), { now: () => NOW });
  fake.serveMachineIdentity(identity);
  fake.serveTailnetPeers({
    tailscale: "running",
    peers: [
      { name: "studio", address: "100.64.0.20", goat: true },
      { name: "nas", address: "100.64.0.30", goat: false },
    ],
  });
  fake.serveCodeJoin({ code: "042917", nodeId: "aaaaaaaaaaaaaaaaaaaaaaaaaa", outcome });
  return fake;
}

function click(container: HTMLElement, selector: string) {
  const el = container.querySelector<HTMLButtonElement>(selector);
  expect(el, selector).not.toBeNull();
  act(() => el?.click());
}

/** The Pen node the scene's code_join_start names (newMac), and another member's. */
const JOINED_PEN = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
const OTHER_PEN = "bbbbbbbbbbbbbbbbbbbbbbbbbb";

/** This Mac first (no path), then remote machines as goat2-host lists them: by device id, with the Pen node each one is
 * bound to. */
function fleetWith(remotes: ReadonlyArray<{ nodeId: string; name: string; penNodeId: string; online: boolean }>): FleetSnapshot {
  return {
    machines: [
      { status: { machine: { nodeId: "office-device", name: "office-mac" }, state: "online" } },
      ...remotes.map((r) => ({
        status: {
          machine: { nodeId: r.nodeId, name: r.name },
          state: r.online ? ("online" as const) : ("offline" as const),
          path: "relay",
          lastSeenAt: NOW,
        },
        penNodeId: r.penNodeId,
      })),
    ],
  };
}

async function joinStudio(fake: FakeHost): Promise<HTMLElement> {
  const container = await mount(fake);
  click(container, '[data-peer-connect="100.64.0.20"]');
  await settle();
  click(container, '[data-onboarding-action="sas-confirm"]');
  await settle();
  return container;
}

describe("code join without an account (Part 10 #2b)", () => {
  it("the new Mac finds the Home on the tailnet, shows the code and closes once joined", async () => {
    const fake = newMac("joined");
    const container = await mount(fake);
    const j2 = container.querySelector('[data-onboarding-step="j2"]');
    expect(j2?.textContent).toContain("studio");
    expect(j2?.textContent).toContain("Tailscale");
    expect(j2?.textContent, "a device without GOAT is not offered").not.toContain("nas");
    click(container, '[data-peer-connect="100.64.0.20"]');
    await settle();
    expect(container.querySelector("[data-onboarding-sas-code]")?.textContent).toBe("042 917");
    click(container, '[data-onboarding-action="sas-confirm"]');
    await settle();
    expect(container.querySelector("[data-code-join-joined]")?.textContent).toContain("studio");
    const doneBtn = [...container.querySelectorAll<HTMLButtonElement>("[data-code-join-joined] button")].find((b) => b.textContent === "Done");
    expect(doneBtn).toBeDefined();
    act(() => doneBtn!.click());
    await settle();
    expect(container.querySelector("[data-code-join-overlay]")).toBeNull();
    expect(fake.codeJoinCalls.map((c) => c.type)).toEqual(["code_join_start", "code_join_finish"]);
    expect(fake.codeJoinCalls[0]).toMatchObject({ address: "100.64.0.20" });
    expect(fake.codeJoinCalls[1]).toMatchObject({ joinId: "JJJJJJJJJJJJJJJJ", confirm: true });
  });

  // #5550 (E2E-macOS): Tailscale found the machine as "studio", but its GOAT name is "creative-mac". The first-thread
  // action follows the Pen node the join handshake named, so it targets that machine under its GOAT name.
  it("offers the first thread on the machine the join named, under its GOAT name", async () => {
    const fake = newMac("joined");
    const container = await joinStudio(fake);
    act(() => fake.showFleetSnapshot(fleetWith([{ nodeId: "test-joined-peer", name: "creative-mac", penNodeId: JOINED_PEN, online: true }])));
    await settle();
    const dispatch = container.querySelector<HTMLButtonElement>("[data-code-join-dispatch]");
    expect(dispatch?.getAttribute("data-code-join-dispatch")).toBe("test-joined-peer");
    expect(dispatch?.textContent).toBe("Start a thread on creative-mac");
  });

  // #5550: another member that happens to be named like the discovered peer is never the target, whether or not the
  // joined machine is online yet.
  it("never targets another machine that shares the discovered name", async () => {
    const fake = newMac("joined");
    const container = await joinStudio(fake);
    act(() => fake.showFleetSnapshot(fleetWith([{ nodeId: "test-other-peer", name: "studio", penNodeId: OTHER_PEN, online: true }])));
    await settle();
    expect(container.querySelector("[data-code-join-joined]")?.textContent).toContain("studio");
    expect(container.querySelector("[data-code-join-dispatch]"), "no action until the joined machine is online").toBeNull();
    act(() =>
      fake.showFleetSnapshot(
        fleetWith([
          { nodeId: "test-other-peer", name: "studio", penNodeId: OTHER_PEN, online: true },
          { nodeId: "test-joined-peer", name: "creative-mac", penNodeId: JOINED_PEN, online: true },
        ]),
      ),
    );
    await settle();
    expect(container.querySelector("[data-code-join-dispatch]")?.getAttribute("data-code-join-dispatch")).toBe("test-joined-peer");
  });

  it("a decline brings the list back with why, and a mismatch cancels", async () => {
    const fake = newMac("declined");
    const container = await mount(fake);
    click(container, '[data-peer-connect="100.64.0.20"]');
    await settle();
    click(container, '[data-onboarding-action="sas-confirm"]');
    await settle();
    expect(container.querySelector('[data-onboarding-step="j2"]')).not.toBeNull();
    expect(container.querySelector("[data-onboarding-notice]")?.textContent).toBe("studio did not allow this Mac. Nothing changed.");
    click(container, '[data-peer-connect="100.64.0.20"]');
    await settle();
    click(container, '[data-onboarding-action="sas-mismatch"]');
    await settle();
    expect(fake.codeJoinCalls.at(-1)).toMatchObject({ type: "code_join_finish", confirm: false });
    expect(container.querySelector('[data-onboarding-step="j2"]')).not.toBeNull();
  });

  it("nothing shows on a Mac already in a fleet with others, or after 'Use this Mac on its own'", async () => {
    const inFleet = await mount(newMac("joined", { ...officeMac, machines: 3 }));
    expect(inFleet.querySelector("[data-code-join-overlay]")).toBeNull();
    cleanup?.();
    cleanup = null;
    const container = await mount(newMac("joined"));
    click(container, '[data-onboarding-action="back"]');
    await settle();
    expect(container.querySelector("[data-code-join-overlay]")).toBeNull();
    expect(localStorage.getItem(CODE_JOIN_DISMISSED_KEY)).toBe("1");
  });

  // docs/design/pen-lan-off.md rule 4: with connections on this network off by default the other computer answers only
  // while its person has Add a machine open, so the gate lists computers that do not answer yet with what to do, says
  // Windows never takes a code join, and never comes up for a phone.
  it("lists computers that do not answer yet with what to do, Windows with why not, and rescans", async () => {
    const fake = newMac("joined");
    fake.serveTailnetPeers({
      tailscale: "running",
      peers: [
        { name: "mini", address: "100.64.0.21", goat: false, os: "macos" },
        { name: "pc1", address: "100.64.0.22", goat: false, os: "windows" },
        { name: "phone", address: "100.64.0.23", goat: false, os: "other" },
      ],
    });
    const container = await mount(fake);
    expect(container.querySelector("[data-code-join-overlay]")).not.toBeNull();
    expect(container.querySelector("[data-peer-connect]")).toBeNull();
    expect(container.querySelector('[data-peer-unreachable="100.64.0.21"]')?.textContent).toContain("Open Add a machine on that computer");
    expect(container.querySelector('[data-peer-unreachable="100.64.0.22"]')?.textContent).toContain("can't be joined with a code");
    expect(container.querySelector('[data-peer-unreachable="100.64.0.23"]')).toBeNull();
    fake.serveTailnetPeers({ tailscale: "running", peers: [{ name: "mini", address: "100.64.0.21", goat: true, os: "macos" }] });
    click(container, '[data-onboarding-action="rescan"]');
    await settle();
    expect(container.querySelector('[data-peer-connect="100.64.0.21"]')).not.toBeNull();
    expect(container.querySelector("[data-peer-unreachable]")).toBeNull();
  });

  it("a tailnet with only phones brings nothing up", async () => {
    const fake = newMac("joined");
    fake.serveTailnetPeers({ tailscale: "running", peers: [{ name: "phone", address: "100.64.0.23", goat: false, os: "other" }] });
    const container = await mount(fake);
    expect(container.querySelector("[data-code-join-overlay]")).toBeNull();
  });

  // P0 20261209.1: a discovered Tailscale machine was listed but clicking it did nothing. The whole row of a GOAT
  // machine starts the join; a computer that does not answer a code join yet offers SSH (prefilled with its tailnet
  // address) where this host can add machines over SSH, and a fresh scan otherwise.
  it("clicking anywhere on a GOAT machine's row starts the join", async () => {
    const fake = newMac("joined");
    const container = await mount(fake);
    const name = [...container.querySelectorAll('[data-peer-id="100.64.0.20"] span')].find((s) => s.textContent === "studio");
    expect(name, "the peer's name").toBeDefined();
    act(() => (name as HTMLElement).click());
    await settle();
    expect(fake.codeJoinCalls[0]).toMatchObject({ type: "code_join_start", address: "100.64.0.20" });
    expect(container.querySelector("[data-onboarding-sas-code]")?.textContent).toBe("042 917");
  });

  it("a computer that does not answer yet hands off to Add a machine over SSH with its tailnet address", async () => {
    const fake = newMac("joined");
    fake.serveTailnetPeers({ tailscale: "running", peers: [{ name: "mini", address: "100.64.0.21", goat: false, os: "macos" }] });
    fake.serveSshConnect([], { "100.64.0.21": { nodeId: "mini-node", name: "mini" } });
    const container = await mount(fake);
    click(container, '[data-peer-ssh="100.64.0.21"]');
    await settle();
    // The overlay under it is a dialog too.
    const addDialog = () => container.querySelector<HTMLElement>('[role="dialog"]:not([data-code-join-overlay])');
    const dialog = addDialog();
    expect(dialog?.textContent).toContain("Add a machine");
    expect(dialog?.querySelector<HTMLInputElement>('input[name="ssh-host"]')?.value).toBe("100.64.0.21");
    const press = (label: string) => {
      const found = [...(addDialog()?.querySelectorAll("button") ?? [])].find((b) => b.textContent?.trim() === label);
      expect(found, label).toBeDefined();
      act(() => found?.click());
    };
    press("Connect");
    await settle();
    expect(addDialog()?.textContent).toContain("Trust this SSH host?");
    press("Approve");
    await settle();
    // The machine joined, so this Mac is no longer alone: the gate goes away but the dialog stays to say so.
    expect(addDialog()?.textContent).toContain("mini joined your fleet.");
    expect(container.querySelector("[data-code-join-overlay]")).toBeNull();
    press("Done");
    await settle();
    expect(addDialog()).toBeNull();
    expect(container.querySelector("[data-code-join-overlay]")).toBeNull();
  });

  it("without SSH on this host, a computer that does not answer yet scans again when clicked", async () => {
    const fake = newMac("joined");
    fake.serveTailnetPeers({ tailscale: "running", peers: [{ name: "mini", address: "100.64.0.21", goat: false, os: "macos" }] });
    const container = await mount(fake);
    expect(container.querySelector("[data-peer-ssh]")).toBeNull();
    fake.serveTailnetPeers({ tailscale: "running", peers: [{ name: "mini", address: "100.64.0.21", goat: true, os: "macos" }] });
    click(container, '[data-peer-recheck="100.64.0.21"]');
    await settle();
    expect(container.querySelector('[data-peer-connect="100.64.0.21"]')).not.toBeNull();
  });

  it("never shows the code-join gate or calls codeJoinStart on an account-bound solo machine", async () => {
    const fake = newMac("joined", { ...officeMac, account: "account" });
    const container = await mount(fake);
    expect(container.querySelector('[data-onboarding-step="j2"]')).toBeNull();
    expect(fake.codeJoinCalls).toEqual([]);
  });

  it("the Home shows the waiting machine with its code and allows it", async () => {
    const fake = new FakeHost(demoWorld(), { now: () => NOW });
    fake.serveMachineIdentity({ ...officeMac, machineName: "studio", machines: 1 });
    fake.serveCodeJoin({ code: "042917", nodeId: "unused", outcome: "joined" });
    const container = await mount(fake);
    expect(container.querySelector("[data-code-join-dock]")).toBeNull();
    act(() => fake.setCodeJoinWaiting([
      { id: "AAAAAAAAAAAAAAAA", name: "office-mac", code: "042917", expiresAt: "2026-12-05T10:10:00Z", confirmed: false },
    ]));
    await settle();
    const card = container.querySelector('[data-admission-request-id="AAAAAAAAAAAAAAAA"]');
    expect(card?.textContent).toContain("office-mac wants to join your Home");
    expect(card?.querySelector("[data-admission-sas-code]")?.textContent).toBe("042 917");
    // #5540 (E2E-Linux): a code join can arrive over a private LAN as well as Tailscale, and the request does not say
    // which, so the card names no transport.
    expect(card?.textContent).not.toContain("Tailscale");
    expect(card?.textContent).not.toContain("Source");
    const allow = [...(card?.querySelectorAll("button") ?? [])].find((b) => b.textContent === "Allow");
    act(() => allow?.click());
    await settle();
    expect(fake.codeJoinCalls).toEqual([expect.objectContaining({ type: "code_join_answer", id: "AAAAAAAAAAAAAAAA", accept: true })]);
    expect(container.querySelector("[data-code-join-dock]")).toBeNull();
  });
});

describe("the code join overlay as a dialog", () => {
  const overlayOf = (container: HTMLElement) => container.querySelector<HTMLElement>("[data-code-join-overlay]")!;
  const tab = (shiftKey = false) => {
    const event = new KeyboardEvent("keydown", { key: "Tab", shiftKey, bubbles: true, cancelable: true });
    act(() => void document.activeElement!.dispatchEvent(event));
    return event.defaultPrevented;
  };
  const controls = (overlay: HTMLElement) => [...overlay.querySelectorAll<HTMLElement>("button:not(:disabled), input:not(:disabled)")];

  it("is a named modal dialog in every step", async () => {
    const container = await mount(newMac("joined"));
    const named = () => {
      const overlay = overlayOf(container);
      expect(overlay.getAttribute("role")).toBe("dialog");
      expect(overlay.getAttribute("aria-modal")).toBe("true");
      return overlay.getAttribute("aria-label");
    };
    expect(named()).toBe(container.querySelector("h1")!.textContent);
    click(container, '[data-peer-connect="100.64.0.20"]');
    await settle();
    expect(container.querySelector('[data-onboarding-step="j3"]')).not.toBeNull();
    expect(named()).toBe(container.querySelector("h1")!.textContent);
    click(container, '[data-onboarding-action="sas-confirm"]');
    await settle();
    expect(container.querySelector("[data-code-join-joined]")).not.toBeNull();
    expect(named()).toBe(container.querySelector("h2")!.textContent);
  });

  it("takes the focus, keeps it through the steps and gives it back", async () => {
    const page = document.createElement("button");
    document.body.append(page);
    page.focus();
    const container = await mount(newMac("declined"));
    // No button of the overlay has it, so a key meant for the page presses nothing.
    expect(document.activeElement).toBe(overlayOf(container));

    expect(tab(true)).toBe(true);
    expect(document.activeElement).toBe(controls(overlayOf(container)).at(-1));
    expect(tab()).toBe(true);
    expect(document.activeElement).toBe(controls(overlayOf(container))[0]);

    const connect = container.querySelector<HTMLElement>('[data-peer-connect="100.64.0.20"]')!;
    connect.focus();
    act(() => connect.click());
    await settle();
    expect(container.querySelector('[data-onboarding-step="j3"]')).not.toBeNull();
    expect(document.activeElement).toBe(overlayOf(container));

    click(container, '[data-onboarding-action="sas-confirm"]');
    await settle();
    expect(document.activeElement).toBe(overlayOf(container));
    act(() => void overlayOf(container).dispatchEvent(plainEscape()));
    await settle();
    expect(overlayOf(container)).toBeNull();
    expect(document.activeElement).toBe(page);
  });

  it("leaves the focus in a dialog that outlives it", async () => {
    const container = await mount(newMac("joined"));
    const other = document.createElement("button");
    document.body.append(other);
    other.focus();
    act(() => void overlayOf(container).dispatchEvent(plainEscape()));
    await settle();
    expect(overlayOf(container)).toBeNull();
    expect(document.activeElement).toBe(other);
  });
});

describe("code join and IME composition (issue 5566)", () => {
  it("an IME composition's Escape leaves the join list open; a plain Escape closes it", async () => {
    const container = await mount(newMac("joined"));
    const overlay = container.querySelector<HTMLElement>("[data-code-join-overlay]");
    expect(overlay).not.toBeNull();
    for (const shape of IME_ESCAPE_SHAPES) act(() => overlay!.dispatchEvent(imeEscape(shape)));
    await settle();
    expect(container.querySelector("[data-code-join-overlay]")).not.toBeNull();
    act(() => overlay!.dispatchEvent(plainEscape()));
    await settle();
    expect(container.querySelector("[data-code-join-overlay]")).toBeNull();
  });
});
