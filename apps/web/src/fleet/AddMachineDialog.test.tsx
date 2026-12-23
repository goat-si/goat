// @vitest-environment jsdom
// What a person sees adding a machine over SSH (GOAT 1 parity: ConnectionEnvironmentsSection.tsx Add device,
// HandoffReview.tsx "Trust this SSH host?", SshPreflightChecklist copy @ 916b5ccc1b2).
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { readLatestFleetFeed } from "./fleetFeedStore.ts";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { AddMachineDialog, LAN_LEASE_RENEW_MS, type AddMachinePort } from "./AddMachineDialog.tsx";
import { IME_ESCAPE_SHAPES, imeEscape, plainEscape } from "../test/imeKeyEvents.ts";

const FP = "SHA256:+DiY3wvvV6TuJJhbpZisF/zLDA0zPMSvHdkr4UvCOqU";
const TOKEN = "0123456789abcdef0123456789abcdef";
/** Pen node ids (26 lowercase base32) as code_join_start and fleet rows carry them. */
const OFFICE_PEN = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
const OTHER_PEN = "bbbbbbbbbbbbbbbbbbbbbbbbbb";

const roots = new Set<Root>();
afterEach(() => {
  act(() => roots.forEach((root) => root.unmount()));
  roots.clear();
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

async function flush() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

function setValue(input: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  act(() => {
    setter?.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

function button(container: HTMLElement, label: string): HTMLButtonElement {
  const b = [...container.querySelectorAll("button")].find((x) => x.textContent?.trim() === label);
  if (!b) throw new Error(`no button ${label}: ${container.textContent}`);
  return b as HTMLButtonElement;
}

function emptyRoot() {
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  roots.add(root);
  return { container, root };
}

function mount(port: AddMachinePort) {
  const { container, root } = emptyRoot();
  const onClose = vi.fn();
  act(() => root.render(<AddMachineDialog port={port} onClose={onClose} />));
  return { container, onClose, unmount: () => act(() => root.unmount()) };
}

describe("Add a machine", () => {
  it("lists ssh hosts, reviews the host key, then shows the machine that joined", async () => {
    const connect = vi
      .fn<AddMachinePort["connect"]>()
      .mockResolvedValueOnce({ ok: true, value: { target: "jun@devbox:2222", alias: "goat2-devbox-1a2b3c4d", outcome: "needs_trust", step: "host_key", hostKey: { fingerprint: FP, algorithm: "ssh-ed25519" }, trustToken: TOKEN, message: "Check that this is the key of the machine you meant." } })
      .mockResolvedValueOnce({ ok: true, value: { target: "jun@devbox:2222", alias: "goat2-devbox-1a2b3c4d", outcome: "connected", step: "done", machine: { nodeId: "dev-9", name: "devbox" }, prepare: { host: "goat2-devbox-1a2b3c4d", status: "ready", stage: "complete", version: "0.1.20", os: "linux", arch: "x64", serverHealthy: true, providersDiagnosed: [{ provider: "codex", installed: true, version: "0.175.0", healthy: true }] } } });
    const port: AddMachinePort = {
      listHosts: vi.fn().mockResolvedValue({ ok: true, value: { hosts: [{ target: "build", source: "ssh_config" }, { target: "goat2-pen-mini", source: "pen" }] } }),
      connect,
    };
    const { container } = mount(port);
    await flush();
    expect(container.textContent).toContain("Add a machine");
    expect(container.textContent).toContain("Connect another machine over SSH.");
    const options = [...container.querySelectorAll("datalist option")].map((o) => o.getAttribute("value"));
    expect(options).toEqual(["build", "goat2-pen-mini"]);

    const host = container.querySelector<HTMLInputElement>('input[name="ssh-host"]')!;
    setValue(host, "jun@devbox:2222");
    await act(async () => button(container, "Connect").click());
    await flush();
    expect(connect).toHaveBeenNthCalledWith(1, { target: "jun@devbox:2222" });

    expect(container.textContent).toContain("Trust this SSH host?");
    expect(container.textContent).toContain(`${FP} (ssh-ed25519)`);
    expect(container.textContent).toContain("If your server provider shows a host key, check that it matches.");
    expect(container.textContent).toContain("Only you see these details. Agents never do.");

    await act(async () => button(container, "Approve").click());
    await flush();
    expect(connect).toHaveBeenNthCalledWith(2, { target: "jun@devbox:2222", trustToken: TOKEN });
    expect(container.textContent).toContain("devbox joined your fleet.");
    expect(container.textContent).toContain("GOAT 0.1.20 · Linux x64");
    expect(container.textContent).toContain("Codex 0.175.0");
    expect(container.querySelector("[data-add-machine-keepalive]")).toBeNull();
  });

  // #5900: a Linux machine without a systemd user manager joined through the installer's keepalive; Add a machine says
  // it joined and how it is kept running, never "Couldn't add".
  it("shows a joined machine kept running by the keepalive with a non-fatal notice", async () => {
    const port: AddMachinePort = {
      listHosts: vi.fn().mockResolvedValue({ ok: true, value: { hosts: [] } }),
      connect: vi.fn<AddMachinePort["connect"]>().mockResolvedValue({ ok: true, value: { target: "100.78.33.125", alias: "goat2-tsrepro2", outcome: "connected", step: "done", machine: { nodeId: "ts-2", name: "tsrepro2" }, prepare: { host: "goat2-tsrepro2", status: "ready", stage: "complete", version: "0.1.20", os: "linux", arch: "x64", serverHealthy: true, providersDiagnosed: [], serviceMode: "keepalive" } } }),
    };
    const { container } = mount(port);
    await flush();
    setValue(container.querySelector<HTMLInputElement>('input[name="ssh-host"]')!, "100.78.33.125");
    await act(async () => button(container, "Connect").click());
    await flush();
    expect(container.textContent).toContain("tsrepro2 joined your fleet.");
    expect(container.textContent).not.toContain("Couldn't add");
    expect(container.querySelector("[data-add-machine-keepalive]")?.textContent).toContain("keepalive keeps its host running");
  });

  it("says why it failed and offers the fix command", async () => {
    const port: AddMachinePort = {
      listHosts: vi.fn().mockResolvedValue({ ok: true, value: { hosts: [] } }),
      connect: vi.fn().mockResolvedValue({ ok: true, value: { target: "build", alias: "build", outcome: "failed", step: "sign_in", failure: "auth_failed", message: "build refused this computer's SSH key.", fix: "ssh-copy-id build" } }),
    };
    const { container } = mount(port);
    await flush();
    setValue(container.querySelector<HTMLInputElement>('input[name="ssh-host"]')!, "build");
    await act(async () => button(container, "Connect").click());
    await flush();
    expect(container.textContent).toContain("Couldn't add build");
    expect(container.textContent).toContain("build refused this computer's SSH key.");
    expect(container.querySelector("code")?.textContent).toBe("ssh-copy-id build");
    expect(container.textContent).toContain("Try again");
  });

  it("refuses a changed host key and never offers to trust it", async () => {
    const port: AddMachinePort = {
      listHosts: vi.fn().mockResolvedValue({ ok: true, value: { hosts: [] } }),
      connect: vi.fn().mockResolvedValue({ ok: true, value: { target: "build", outcome: "failed", step: "host_key", failure: "host_key_changed", message: "The SSH host key changed.", fix: "Verify the new fingerprint with the host's owner." } }),
    };
    const { container } = mount(port);
    await flush();
    setValue(container.querySelector<HTMLInputElement>('input[name="ssh-host"]')!, "build");
    await act(async () => button(container, "Connect").click());
    await flush();
    expect(container.textContent).toContain("The SSH host key changed.");
    expect([...container.querySelectorAll("button")].some((b) => b.textContent === "Approve")).toBe(false);
  });

  it("Decline goes back without trusting the key", async () => {
    const connect = vi.fn<AddMachinePort["connect"]>().mockResolvedValue({ ok: true, value: { target: "devbox", alias: "goat2-devbox-1a2b3c4d", outcome: "needs_trust", step: "host_key", hostKey: { fingerprint: FP, algorithm: "ssh-ed25519" }, trustToken: TOKEN } });
    const port: AddMachinePort = { listHosts: vi.fn().mockResolvedValue({ ok: true, value: { hosts: [] } }), connect };
    const { container } = mount(port);
    await flush();
    setValue(container.querySelector<HTMLInputElement>('input[name="ssh-host"]')!, "devbox");
    await act(async () => button(container, "Connect").click());
    await flush();
    await act(async () => button(container, "Decline").click());
    await flush();
    expect(connect).toHaveBeenCalledTimes(1);
    expect(container.textContent).not.toContain(FP);
    expect(container.querySelector<HTMLInputElement>('input[name="ssh-host"]')?.value).toBe("devbox");
  });
});

describe("Add a machine › hosts saved in GOAT", () => {
  it("lists hosts GOAT saved and forgets one after confirming", async () => {
    const forget = vi.fn<NonNullable<AddMachinePort["forget"]>>().mockResolvedValue({ ok: true, value: { alias: "goat2-devbox-1a2b3c4d", removed: true } });
    const listHosts = vi
      .fn<AddMachinePort["listHosts"]>()
      .mockResolvedValueOnce({ ok: true, value: { hosts: [{ target: "build", source: "ssh_config" }, { target: "goat2-devbox-1a2b3c4d", source: "goat" }] } })
      .mockResolvedValueOnce({ ok: true, value: { hosts: [{ target: "build", source: "ssh_config" }] } });
    const { container } = mount({ listHosts, connect: vi.fn(), forget });
    await flush();
    const saved = container.querySelector("[data-add-machine-saved]");
    expect(saved?.textContent).toContain("Saved in GOAT");
    expect(saved?.textContent).toContain("goat2-devbox-1a2b3c4d");
    await act(async () => button(container, "Forget").click());
    expect(container.textContent).toContain("Forget goat2-devbox-1a2b3c4d? GOAT removes its saved key and settings. The machine stays in your fleet until you forget it there.");
    await act(async () => button(container, "Forget host").click());
    await flush();
    expect(forget).toHaveBeenCalledWith("goat2-devbox-1a2b3c4d");
    expect(container.querySelector("[data-add-machine-saved]")).toBeNull();
  });
});
describe("Add a machine › connections on this network (pen-lan-off rule 4 B)", () => {
  it("takes a lease when it opens, renews it every minute and ends it when it closes", async () => {
    vi.useFakeTimers();
    try {
      const lease = vi.fn(async (_id: string, release: boolean) => ({ ok: true as const, value: { enabled: !release, leased: !release } }));
      const { container, unmount } = mount({
        listHosts: async () => ({ ok: true, value: { hosts: [] } }),
        connect: async () => ({ ok: false, message: "unused" }),
        lease,
      });
      await flush();
      expect(lease).toHaveBeenCalledTimes(1);
      const [id, release] = lease.mock.calls[0]!;
      expect(id).toMatch(/^[A-Za-z0-9_-]{1,64}$/);
      expect(release).toBe(false);
      expect(container.querySelector("[data-add-machine-lan-lease]")?.textContent).toContain("join this one with a code");
      await act(async () => {
        vi.advanceTimersByTime(LAN_LEASE_RENEW_MS);
      });
      expect(lease).toHaveBeenCalledTimes(2);
      expect(lease.mock.calls[1]).toEqual([id, false]);
      unmount();
      await flush();
      expect(lease.mock.calls.at(-1)).toEqual([id, true]);
      await act(async () => {
        vi.advanceTimersByTime(3 * LAN_LEASE_RENEW_MS);
      });
      expect(lease).toHaveBeenCalledTimes(3);
    } finally {
      vi.useRealTimers();
    }
  });

  it("ends the lease only after a take still in flight when the dialog closes (slice 2b review r1)", async () => {
    let answerTake: (() => void) | null = null;
    const order: string[] = [];
    const lease = vi.fn((_id: string, release: boolean) => {
      order.push(release ? "release sent" : "take sent");
      if (release) return Promise.resolve({ ok: true as const, value: { enabled: false } });
      return new Promise<{ ok: true; value: { enabled: boolean; leased: boolean } }>((resolve) => {
        answerTake = () => {
          order.push("take answered");
          resolve({ ok: true, value: { enabled: true, leased: true } });
        };
      });
    });
    const { unmount } = mount({
      listHosts: async () => ({ ok: true, value: { hosts: [] } }),
      connect: async () => ({ ok: false, message: "unused" }),
      lease,
    });
    await flush();
    unmount();
    await flush();
    expect(order).toEqual(["take sent"]);
    answerTake!();
    await flush();
    await flush();
    expect(order).toEqual(["take sent", "take answered", "release sent"]);
  });

  it("says nothing about it where the host takes no lease (Windows, an older host)", async () => {
    const { container } = mount({
      listHosts: async () => ({ ok: true, value: { hosts: [] } }),
      connect: async () => ({ ok: false, message: "unused" }),
      lease: async () => ({ ok: false, message: "relay only" }),
    });
    await flush();
    expect(container.querySelector("[data-add-machine-lan-lease]")).toBeNull();
  });
});

// P0 20261209.1: the dialog lists the computers Tailscale found so a person never copies a 100.x address by hand.
describe("Add a machine › computers on your tailnet", () => {
  it("lists tailnet computers (no phones) and connects to one in one click", async () => {
    const connect = vi.fn<AddMachinePort["connect"]>().mockResolvedValue({ ok: true, value: { target: "100.64.0.21", alias: "goat2-mini-1a2b3c4d", outcome: "needs_trust", step: "host_key", hostKey: { fingerprint: FP, algorithm: "ssh-ed25519" }, trustToken: TOKEN } });
    const { container } = mount({
      listHosts: async () => ({ ok: true, value: { hosts: [] } }),
      listTailnetPeers: async () => ({
        ok: true,
        value: {
          tailscale: "running",
          peers: [
            { name: "studio", address: "100.64.0.20", goat: true, os: "macos" },
            { name: "mini", address: "100.64.0.21", goat: false, os: "linux" },
            { name: "phone", address: "100.64.0.23", goat: false, os: "other" },
          ],
        },
      }),
      connect,
    });
    await flush();
    const rows = [...container.querySelectorAll<HTMLButtonElement>("[data-add-machine-tailnet-peer]")];
    expect(rows.map((r) => r.getAttribute("data-add-machine-tailnet-peer"))).toEqual(["100.64.0.20", "100.64.0.21"]);
    expect(container.querySelector("[data-add-machine-tailnet]")?.textContent).toContain("On your tailnet");
    expect(rows[0]?.textContent).toContain("GOAT is running");
    await act(async () => rows[1]!.click());
    await flush();
    expect(connect).toHaveBeenCalledWith({ target: "100.64.0.21" });
    expect(container.textContent).toContain("Trust this SSH host?");
    await act(async () => button(container, "Decline").click());
    expect(container.querySelector<HTMLInputElement>('input[name="ssh-host"]')?.value).toBe("100.64.0.21");
  });

  it("a double click starts one connect", async () => {
    let answer: ((value: { ok: false; message: string }) => void) | null = null;
    const connect = vi.fn<AddMachinePort["connect"]>(() => new Promise((resolve) => { answer = resolve; }));
    const { container } = mount({
      listHosts: async () => ({ ok: true, value: { hosts: [] } }),
      listTailnetPeers: async () => ({ ok: true, value: { tailscale: "running", peers: [{ name: "mini", address: "100.64.0.21", goat: false, os: "linux" }] } }),
      connect,
    });
    await flush();
    const row = container.querySelector<HTMLButtonElement>('[data-add-machine-tailnet-peer="100.64.0.21"]')!;
    await act(async () => {
      row.click();
      row.click();
    });
    expect(connect).toHaveBeenCalledTimes(1);
    await act(async () => answer!({ ok: false, message: "unused" }));
  });

  it("keeps the user and port typed before the click across tab switches", async () => {
    const connect = vi.fn<AddMachinePort["connect"]>().mockResolvedValue({ ok: false, message: "unused" });
    const { container } = mount({
      listHosts: async () => ({ ok: true, value: { hosts: [] } }),
      listTailnetPeers: async () => ({ ok: true, value: { tailscale: "running", peers: [{ name: "mini", address: "100.64.0.21", goat: false, os: "linux" }] } }),
      connect,
    });
    await flush();
    await act(async () => container.querySelector<HTMLButtonElement>('[data-add-machine-tab="ssh"]')!.click());
    setValue(container.querySelector<HTMLInputElement>('input[name="ssh-user"]')!, "jun");
    setValue(container.querySelector<HTMLInputElement>('input[name="ssh-port"]')!, "2222");
    await act(async () => container.querySelector<HTMLButtonElement>('[data-add-machine-tab="tailscale"]')!.click());
    await act(async () => container.querySelector<HTMLButtonElement>('[data-add-machine-tailnet-peer="100.64.0.21"]')!.click());
    await flush();
    expect(connect).toHaveBeenCalledWith({ target: "100.64.0.21", user: "jun", port: 2222 });
  });

  it("shows unavailable state when the host cannot read tailnet peers", async () => {
    const { container } = mount({
      listHosts: async () => ({ ok: true, value: { hosts: [] } }),
      listTailnetPeers: async () => ({ ok: false, message: "Tailscale is not running." }),
      connect: async () => ({ ok: false, message: "unused" }),
    });
    await flush();
    expect(container.querySelector("[data-add-machine-tailnet]")).toBeNull();
    expect(container.querySelector("[data-add-machine-tailnet-unavailable]")?.textContent).toContain("Tailscale is not running.");
  });

  it("distinguishes a logged-out Tailscale daemon from a missing installation", async () => {
    const listTailnetPeers = vi.fn<NonNullable<AddMachinePort["listTailnetPeers"]>>()
      .mockResolvedValueOnce({ ok: true, value: { tailscale: "stopped", needsLogin: true, peers: [] } })
      .mockResolvedValueOnce({ ok: true, value: { tailscale: "missing", peers: [] } });
    const { container, unmount } = mount({
      listHosts: async () => ({ ok: true, value: { hosts: [] } }),
      listTailnetPeers,
      connect: async () => ({ ok: false, message: "unused" }),
    });
    await flush();
    expect(container.textContent).toContain("Sign in to Tailscale to connect your machines.");
    expect(container.textContent).not.toContain("Turn it on");
    await act(async () => button(container, "Rescan").click());
    await flush();
    expect(container.querySelector('a[href="https://tailscale.com/download"]')?.textContent).toBe("Download Tailscale");
    expect(container.textContent).not.toContain("Sign in to Tailscale");
    unmount();
  });

  // TS-2: in direct mode off a fleet member publishes no tailnet address, so the host's member filter lets it through
  // and it would read as a computer to add over SSH again. Already-linked machines move into the collapsible
  // "Already in your fleet" section and open that machine instead of connecting over SSH again.
  it("an already-linked machine separates into Already in your fleet and opens it instead of connecting over SSH", async () => {
    const connect = vi.fn<AddMachinePort["connect"]>();
    const open = vi.fn();
    const onClose = vi.fn();
    const { container, root } = emptyRoot();
    const port: AddMachinePort = {
      listHosts: async () => ({ ok: true, value: { hosts: [] } }),
      listTailnetPeers: async () => ({
        ok: true,
        value: {
          tailscale: "running",
          peers: [
            { name: "jun's Mac Studio", dnsName: "studio.tail1234.ts.net", fleetNodeId: "node-studio", address: "100.64.0.20", goat: false, os: "macos" },
            { name: "mini", address: "100.64.0.21", goat: false, os: "linux" },
          ],
        },
      }),
      connect,
    };
    const fleet = {
      machines: [
        { nodeId: "local-0", name: "Laptop", online: true },
        { nodeId: "node-studio", name: "Studio", online: true },
      ],
      open,
    };
    act(() => root.render(<AddMachineDialog port={port} onClose={onClose} fleet={fleet} />));
    await flush();
    // Ready to connect lists only the unlinked peer; linked peers start collapsed.
    expect(container.querySelector('[data-add-machine-tailnet-ready]')?.querySelectorAll('[data-add-machine-tailnet-peer]').length).toBe(1);
    expect(container.querySelector('[data-add-machine-tailnet-peer="100.64.0.21"]')?.textContent).toContain("Connect");
    expect(container.querySelector('[data-add-machine-tailnet-linked-toggle]')?.textContent).toContain("Already in your fleet (1)");
    await act(async () => container.querySelector<HTMLButtonElement>('[data-add-machine-tailnet-linked-toggle]')!.click());
    const linked = container.querySelector<HTMLButtonElement>('[data-add-machine-tailnet-linked="node-studio"]')!;
    expect(linked.textContent).toContain("Studio");
    expect(linked.textContent).toContain("In your fleet");
    expect(linked.textContent).toContain("Online");
    expect(linked.textContent).toContain("Open");
    await act(async () => linked.click());
    expect(open).toHaveBeenCalledWith("node-studio");
    expect(onClose).toHaveBeenCalled();
    expect(connect).not.toHaveBeenCalled();
  });

  it("links no row when two fleet machines share the name, and reads only the first MagicDNS label", async () => {
    const { container, root } = emptyRoot();
    const port: AddMachinePort = {
      listHosts: async () => ({ ok: true, value: { hosts: [] } }),
      listTailnetPeers: async () => ({
        ok: true,
        value: {
          tailscale: "running",
          peers: [
            { name: "mini", address: "100.64.0.21", goat: false, os: "linux" },
            { name: "studio.tail1234.ts.net", address: "100.64.0.20", goat: false, os: "macos" },
          ],
        },
      }),
      connect: async () => ({ ok: false, message: "unused" }),
    };
    const fleet = {
      machines: [
        { nodeId: "mini-a", name: "Mini", online: true },
        { nodeId: "mini-b", name: "mini", online: false },
        { nodeId: "studio-node", name: "Studio", online: false },
      ],
      open: vi.fn(),
    };
    act(() => root.render(<AddMachineDialog port={port} onClose={() => {}} fleet={fleet} />));
    await flush();
    expect(container.querySelector('[data-add-machine-tailnet-peer="100.64.0.21"]')?.hasAttribute("data-add-machine-tailnet-linked")).toBe(false);
    await act(async () => container.querySelector<HTMLButtonElement>('[data-add-machine-tailnet-linked-toggle]')!.click());
    expect(container.querySelector('[data-add-machine-tailnet-peer="100.64.0.20"]')?.getAttribute("data-add-machine-tailnet-linked")).toBe("studio-node");
    expect(container.querySelector('[data-add-machine-tailnet-peer="100.64.0.20"]')?.textContent).toContain("Offline");
  });
});

describe("Add a machine › Pen 2 desktop-to-desktop & Windows flows", () => {
  it("generates a Pen 2 invite token + OS commands and joins with an invite token", async () => {
    const createInvite = vi.fn().mockResolvedValue({
      ok: true,
      value: {
        token: "goat2pen1_testToken12345",
        relay: "https://relay.example",
        expiresAt: "2030-01-01T00:00:00Z",
        command: "curl -fsSL https://dl.example/i.sh | sh",
        windowsCommand: "irm https://dl.example/i.ps1 | iex",
      },
    });
    const joinInvite = vi.fn().mockResolvedValue({ ok: true, value: { machines: 2 } });
    const onJoined = vi.fn();
    const { container, root } = emptyRoot();
    act(() =>
      root.render(
        <AddMachineDialog
          port={{
            listHosts: async () => ({ ok: true, value: { hosts: [] } }),
            connect: async () => ({ ok: false, message: "unused" }),
            createInvite,
            joinInvite,
          }}
          identity={{ machines: 1, account: "anonymous" }}
          onJoined={onJoined}
          onClose={() => {}}
        />,
      ),
    );
    await flush();
    expect(container.querySelector('[data-add-machine-tab="pen"]')?.getAttribute("aria-selected")).toBe("true");
    await act(async () => button(container, "Generate invite code").click());
    await flush();
    expect(createInvite).toHaveBeenCalledTimes(1);
    expect(container.querySelector("[data-add-machine-invite-token]")?.textContent).toBe("goat2pen1_testToken12345");
    expect(container.querySelector("[data-add-machine-invite-command]")?.textContent).toContain("curl -fsSL");
    await act(async () => button(container, "Windows (PowerShell)").click());
    expect(container.querySelector("[data-add-machine-invite-command]")?.textContent).toContain("irm https://dl.example/i.ps1");

    // Paste invite token to join another computer.
    const input = container.querySelector<HTMLInputElement>("[data-add-machine-join-input]")!;
    setValue(input, "goat2pen1_remoteToken999");
    await act(async () => button(container, "Join").click());
    await flush();
    expect(joinInvite).toHaveBeenCalledWith({ token: "goat2pen1_remoteToken999" });
    expect(onJoined).toHaveBeenCalledTimes(1);
    expect(container.querySelector("[data-add-machine-pen-joined]")?.textContent).toContain("2 machines");
  });

  it("refuses 6-digit SAS code join on account-bound machines (A-Gate P1-1)", async () => {
    const codeJoinStart = vi.fn();
    const { container, root } = emptyRoot();
    act(() =>
      root.render(
        <AddMachineDialog
          port={{
            listHosts: async () => ({ ok: true, value: { hosts: [] } }),
            connect: async () => ({ ok: false, message: "unused" }),
            createInvite: async () => ({ ok: false, message: "unused" }),
            joinInvite: async () => ({ ok: false, message: "unused" }),
            codeJoinStart,
            codeJoinFinish: async () => ({ ok: false, message: "unused" }),
          }}
          identity={{ machines: 1, account: "account" }}
          onClose={() => {}}
        />,
      ),
    );
    await flush();
    const input = container.querySelector<HTMLInputElement>("[data-add-machine-join-input]")!;
    setValue(input, "100.64.0.20");
    await act(async () => button(container, "Join").click());
    await flush();
    expect(codeJoinStart).not.toHaveBeenCalled();
    expect(container.querySelector("[data-add-machine-join-error]")?.textContent).toContain("signed in to an account");
  });

  it("guides Windows Tailscale peers to Pen 2 invite + PowerShell with SSH fallback", async () => {
    const createInvite = vi.fn().mockResolvedValue({
      ok: true,
      value: {
        token: "goat2pen1_winToken777",
        relay: "https://relay.example",
        expiresAt: "2030-01-01T00:00:00Z",
        windowsCommand: "irm https://dl.example/i.ps1 | iex",
      },
    });
    const connect = vi.fn<AddMachinePort["connect"]>().mockResolvedValue({ ok: false, message: "unused" });
    const { container, root } = emptyRoot();
    act(() =>
      root.render(
        <AddMachineDialog
          port={{
            listHosts: async () => ({ ok: true, value: { hosts: [] } }),
            listTailnetPeers: async () => ({
              ok: true,
              value: {
                tailscale: "running",
                peers: [{ name: "DESKTOP-WIN", address: "100.88.192.37", goat: false, os: "windows" }],
              },
            }),
            createInvite,
            connect,
          }}
          identity={{ machines: 3, account: "account" }}
          onClose={() => {}}
        />,
      ),
    );
    await flush();
    await act(async () => container.querySelector<HTMLButtonElement>('[data-add-machine-tab="tailscale"]')!.click());
    await act(async () => container.querySelector<HTMLButtonElement>('[data-add-machine-tailnet-peer="100.88.192.37"]')!.click());
    await flush();
    expect(connect).not.toHaveBeenCalled();
    expect(createInvite).toHaveBeenCalledTimes(1);
    expect(container.querySelector('[data-add-machine-tailnet-guided="100.88.192.37"]')?.textContent).toContain("PowerShell");
    expect(container.textContent).toContain("goat2pen1_winToken777");
    await act(async () => button(container, "Connect over SSH").click());
    await flush();
    expect(connect).toHaveBeenCalledWith({ target: "100.88.192.37" });
  });

  it("validates non-ASCII machine names before join and offers a 1-click ASCII slug suggestion", async () => {
    const joinInvite = vi.fn().mockResolvedValue({ ok: true, value: { machines: 2 } });
    const { container, root } = emptyRoot();
    act(() =>
      root.render(
        <AddMachineDialog
          port={{
            listHosts: async () => ({ ok: true, value: { hosts: [] } }),
            connect: async () => ({ ok: false, message: "unused" }),
            joinInvite,
          }}
          identity={{ machines: 1, account: "anonymous" }}
          onClose={() => {}}
        />,
      ),
    );
    await flush();
    setValue(container.querySelector<HTMLInputElement>("[data-add-machine-join-input]")!, "goat2pen1_validToken123");
    setValue(container.querySelector<HTMLInputElement>("[data-add-machine-join-name]")!, "운동박스");
    expect(button(container, "Join").disabled).toBe(true);
    expect(container.querySelector("[data-add-machine-join-name-invalid]")?.textContent).toContain("undongbakseu");
    await act(async () => button(container, 'Use "undongbakseu"').click());
    expect(button(container, "Join").disabled).toBe(false);
    await act(async () => button(container, "Join").click());
    await flush();
    expect(joinInvite).toHaveBeenCalledWith({ token: "goat2pen1_validToken123", name: "undongbakseu" });
  });

  it("fails closed on code-join and join form while identity is still loading", async () => {
    const codeJoinStart = vi.fn();
    const joinInvite = vi.fn();
    const { container, root } = emptyRoot();
    act(() =>
      root.render(
        <AddMachineDialog
          port={{
            listHosts: async () => ({ ok: true, value: { hosts: [] } }),
            listTailnetPeers: async () => ({
              ok: true,
              value: {
                tailscale: "running",
                peers: [{ name: "studio", address: "100.64.0.20", goat: true, os: "macos" }],
              },
            }),
            connect: async () => ({ ok: false, message: "unused" }),
            createInvite: async () => ({
              ok: true,
              value: { token: "goat2pen1_invite", relay: "https://relay.example", expiresAt: "2030-01-01T00:00:00Z" },
            }),
            joinInvite,
            codeJoinStart,
            codeJoinFinish: async () => ({ ok: false, message: "unused" }),
          }}
          onClose={() => {}}
        />,
      ),
    );
    await flush();
    expect(container.querySelector("[data-add-machine-join-section]")).toBeNull();
    await act(async () => container.querySelector<HTMLButtonElement>('[data-add-machine-tab="tailscale"]')!.click());
    await act(async () => container.querySelector<HTMLButtonElement>('[data-add-machine-tailnet-peer="100.64.0.20"]')!.click());
    await flush();
    expect(codeJoinStart).not.toHaveBeenCalled();
    expect(joinInvite).not.toHaveBeenCalled();
  });

  it("never suppresses Connect when two tailnet peers collide on a fleet name or when host cleared fleetNodeId", async () => {
    const { container, root } = emptyRoot();
    // Case A: legacy port (no createInvite) with 2-to-1 peer collision -> neither peer is linked.
    act(() =>
      root.render(
        <AddMachineDialog
          port={{
            listHosts: async () => ({ ok: true, value: { hosts: [] } }),
            listTailnetPeers: async () => ({
              ok: true,
              value: {
                tailscale: "running",
                peers: [
                  { name: "dup-node", address: "100.64.0.16", goat: false, os: "linux" },
                  { name: "dup-node", address: "100.64.0.17", goat: false, os: "linux" },
                ],
              },
            }),
            connect: async () => ({ ok: false, message: "unused" }),
          }}
          fleet={{ machines: [{ nodeId: "dev-dup", name: "dup-node", online: true }], open: vi.fn() }}
          onClose={() => {}}
        />,
      ),
    );
    await flush();
    expect(container.querySelectorAll('[data-add-machine-tailnet-ready] [data-add-machine-tailnet-peer]').length).toBe(2);
    expect(container.querySelector("[data-add-machine-tailnet-linked-toggle]")).toBeNull();

    // Case B: modern host (createInvite present) intentionally cleared fleetNodeId -> client does not guess by name.
    act(() =>
      root.render(
        <AddMachineDialog
          port={{
            listHosts: async () => ({ ok: true, value: { hosts: [] } }),
            listTailnetPeers: async () => ({
              ok: true,
              value: {
                tailscale: "running",
                peers: [{ name: "lab", dnsName: "lab.tail1.ts.net", address: "100.64.0.18", goat: false, os: "linux" }],
              },
            }),
            createInvite: async () => ({ ok: false, message: "unused" }),
            connect: async () => ({ ok: false, message: "unused" }),
          }}
          fleet={{ machines: [{ nodeId: "dev-lab", name: "lab", online: true }], open: vi.fn() }}
          onClose={() => {}}
        />,
      ),
    );
    await flush();
    await act(async () => container.querySelector<HTMLButtonElement>('[data-add-machine-tab="tailscale"]')!.click());
    expect(container.querySelector('[data-add-machine-tailnet-ready] [data-add-machine-tailnet-peer="100.64.0.18"]')).not.toBeNull();
    expect(container.querySelector("[data-add-machine-tailnet-linked-toggle]")).toBeNull();
  });

  it("P0-1: completes 6-digit code join from start -> verify -> confirm -> joined without self-cancelling on busy flip, and offers 1-click dispatch", async () => {
    const codeJoinStart = vi.fn().mockResolvedValue({ ok: true, value: { joinId: "join-42", code: "482913", nodeId: OFFICE_PEN } });
    const codeJoinFinish = vi.fn().mockResolvedValue({ ok: true, value: { outcome: "joined", machines: 2 } });
    const onJoined = vi.fn();
    const onDispatchMachine = vi.fn();
    const { container, root } = emptyRoot();
    const port = {
      listHosts: async () => ({ ok: true as const, value: { hosts: [] } }),
      listTailnetPeers: async () => ({
        ok: true as const,
        value: {
          tailscale: "running" as const,
          peers: [{ name: "office-mac", address: "100.64.0.21", goat: true, os: "macos" as const }],
        },
      }),
      connect: async () => ({ ok: false as const, message: "unused" }),
      codeJoinStart,
      codeJoinFinish,
    };
    const renderWithFleet = (machines: Array<{ readonly nodeId: string; readonly name: string; readonly online: boolean; readonly penNodeId?: string }>) =>
      act(() =>
        root.render(
          <AddMachineDialog
            port={port}
            fleet={{ machines, open: vi.fn() }}
            identity={{ machines: Math.max(1, machines.length + 1), account: "anonymous" }}
            onJoined={onJoined}
            onDispatchMachine={onDispatchMachine}
            onClose={() => {}}
          />,
        ),
      );
    renderWithFleet([]);
    await flush();
    await act(async () => container.querySelector<HTMLButtonElement>('[data-add-machine-tab="tailscale"]')!.click());
    await act(async () => container.querySelector<HTMLButtonElement>('[data-add-machine-tailnet-peer="100.64.0.21"]')!.click());
    await flush();

    // P0-1 regression check: transitioning starting (busy=true) -> verify (busy=false) must NOT cancel the join.
    expect(container.querySelector("[data-add-machine-sas-code]")?.textContent).toBe("482 913");
    expect(codeJoinFinish).not.toHaveBeenCalled();

    // Confirming calls codeJoinFinish(joinId, true) once and shows the joined confirmation with 1-click dispatch.
    await act(async () => button(container, "Codes match").click());
    await flush();
    expect(codeJoinFinish).toHaveBeenCalledTimes(1);
    expect(codeJoinFinish).toHaveBeenCalledWith("join-42", true);
    expect(onJoined).toHaveBeenCalledTimes(1);
    // Once the fleet feed includes the newly joined peer, the 1-click dispatch CTA targets it directly.
    renderWithFleet([{ nodeId: "office-node", name: "office-mac", online: true, penNodeId: OFFICE_PEN }]);
    expect(container.querySelector("[data-add-machine-pen-joined]")).not.toBeNull();
    const dispatchBtn = button(container, "Start a thread on office-mac");
    await act(async () => dispatchBtn.click());
    expect(onDispatchMachine).toHaveBeenCalledWith({ nodeId: "office-node", name: "office-mac" });
  });

  // #5550 (E2E-macOS): Tailscale found the machine as "studio"; its GOAT name is "creative-mac" and another member is
  // named "studio". The first-thread action follows the Pen node code_join_start named, never the discovered name.
  it("after a code join, offers the first thread only on the machine the join named", async () => {
    const codeJoinStart = vi.fn().mockResolvedValue({ ok: true, value: { joinId: "join-43", code: "482913", nodeId: OFFICE_PEN } });
    const codeJoinFinish = vi.fn().mockResolvedValue({ ok: true, value: { outcome: "joined", machines: 3 } });
    const onDispatchMachine = vi.fn();
    const { container, root } = emptyRoot();
    const port = {
      listHosts: async () => ({ ok: true as const, value: { hosts: [] } }),
      listTailnetPeers: async () => ({
        ok: true as const,
        value: { tailscale: "running" as const, peers: [{ name: "studio", address: "100.64.0.21", goat: true, os: "macos" as const }] },
      }),
      connect: async () => ({ ok: false as const, message: "unused" }),
      codeJoinStart,
      codeJoinFinish,
    };
    type Member = { readonly nodeId: string; readonly name: string; readonly online: boolean; readonly penNodeId: string };
    const renderWithFleet = (machines: Member[]) =>
      act(() =>
        root.render(
          <AddMachineDialog
            port={port}
            fleet={{ machines, open: vi.fn() }}
            identity={{ machines: 1, account: "anonymous" }}
            onDispatchMachine={onDispatchMachine}
            onClose={() => {}}
          />,
        ),
      );
    const lookalike: Member = { nodeId: "test-other-peer", name: "studio", online: true, penNodeId: OTHER_PEN };
    renderWithFleet([]);
    await flush();
    await act(async () => container.querySelector<HTMLButtonElement>('[data-add-machine-tab="tailscale"]')!.click());
    await act(async () => container.querySelector<HTMLButtonElement>('[data-add-machine-tailnet-peer="100.64.0.21"]')!.click());
    await flush();
    await act(async () => button(container, "Codes match").click());
    await flush();
    renderWithFleet([lookalike]);
    expect(container.querySelector("[data-add-machine-pen-joined]")).not.toBeNull();
    expect(container.textContent).not.toContain("Start a thread on studio");
    renderWithFleet([lookalike, { nodeId: "test-joined-peer", name: "creative-mac", online: true, penNodeId: OFFICE_PEN }]);
    await act(async () => button(container, "Start a thread on creative-mac").click());
    expect(onDispatchMachine).toHaveBeenCalledTimes(1);
    expect(onDispatchMachine).toHaveBeenCalledWith({ nodeId: "test-joined-peer", name: "creative-mac" });
  });

  // With a live fleet feed its answer stands: a row the feed hides is no target, even when the fleet prop lists it online.
  it("after a code join, never offers a row the live fleet hides", async () => {
    const NOW = "2026-12-13T10:00:00.000Z";
    const fake = new FakeHost(demoWorld(), { now: () => NOW });
    fake.showFleetSnapshot({
      machines: [
        { status: { machine: { nodeId: "this-device", name: "this-mac" }, state: "online" } },
        {
          status: { machine: { nodeId: "test-joined-peer", name: "creative-mac" }, state: "online", path: "relay", lastSeenAt: NOW, hidden: true },
          penNodeId: OFFICE_PEN,
        },
      ],
    });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    const onDispatchMachine = vi.fn();
    const { container, root } = emptyRoot();
    const port = {
      listHosts: async () => ({ ok: true as const, value: { hosts: [] } }),
      connect: async () => ({ ok: false as const, message: "unused" }),
      codeJoinStart: vi.fn().mockResolvedValue({ ok: true, value: { joinId: "join-44", code: "482913", nodeId: OFFICE_PEN } }),
      codeJoinFinish: vi.fn().mockResolvedValue({ ok: true, value: { outcome: "joined", machines: 2 } }),
    };
    act(() =>
      root.render(
        <HostProvider value={{ client, now: () => new Date(NOW), desktop: true, build: null }}>
          <AddMachineDialog
            port={port}
            fleet={{ machines: [{ nodeId: "test-joined-peer", name: "creative-mac", online: true, penNodeId: OFFICE_PEN }], open: vi.fn() }}
            identity={{ machines: 1, account: "anonymous" }}
            onDispatchMachine={onDispatchMachine}
            onClose={() => {}}
          />
        </HostProvider>,
      ),
    );
    await act(async () => {
      await vi.waitFor(() => expect(readLatestFleetFeed().snapshot).not.toBeNull());
    });
    setValue(container.querySelector<HTMLInputElement>("[data-add-machine-join-input]")!, "100.64.0.21");
    await act(async () => button(container, "Join").click());
    await flush();
    await act(async () => button(container, "Codes match").click());
    await flush();
    expect(container.querySelector("[data-add-machine-pen-joined]")).not.toBeNull();
    expect(container.textContent).not.toContain("Start a thread on");
    act(() => root.unmount());
    client.close();
  });

  it("cancels an unconfirmed code join exactly once when AddMachineDialog unmounts", async () => {
    const codeJoinStart = vi.fn().mockResolvedValue({ ok: true, value: { joinId: "join-unmount", code: "112233" } });
    const codeJoinFinish = vi.fn().mockResolvedValue({ ok: true, value: { outcome: "cancelled" } });
    const { container, root } = emptyRoot();
    act(() =>
      root.render(
        <AddMachineDialog
          port={{
            listHosts: async () => ({ ok: true, value: { hosts: [] } }),
            connect: async () => ({ ok: false, message: "unused" }),
            codeJoinStart,
            codeJoinFinish,
          }}
          identity={{ machines: 1, account: "anonymous" }}
          onClose={() => {}}
        />,
      ),
    );
    await flush();
    setValue(container.querySelector<HTMLInputElement>("[data-add-machine-join-input]")!, "100.64.0.99");
    await act(async () => button(container, "Join").click());
    await flush();
    expect(container.querySelector("[data-add-machine-sas-code]")?.textContent).toBe("112 233");
    expect(codeJoinFinish).not.toHaveBeenCalled();
    act(() => root.unmount());
    expect(codeJoinFinish).toHaveBeenCalledTimes(1);
    expect(codeJoinFinish).toHaveBeenCalledWith("join-unmount", false);
  });

  it("offers 1-click Start a thread CTA in the SSH connected footer", async () => {
    const onDispatchMachine = vi.fn();
    const { container, root } = emptyRoot();
    act(() =>
      root.render(
        <AddMachineDialog
          initialTarget="devbox"
          port={{
            listHosts: async () => ({ ok: true, value: { hosts: [] } }),
            connect: async () => ({
              ok: true,
              value: {
                target: "devbox",
                outcome: "connected",
                step: "done",
                machine: { nodeId: "devbox-node", name: "devbox" },
              },
            }),
          }}
          onDispatchMachine={onDispatchMachine}
          onClose={() => {}}
        />,
      ),
    );
    await flush();
    await act(async () => button(container, "Connect").click());
    await flush();
    const dispatchBtn = button(container, "Start a thread on devbox");
    await act(async () => dispatchBtn.click());
    expect(onDispatchMachine).toHaveBeenCalledWith({ nodeId: "devbox-node", name: "devbox" });
  });
});

describe("Add a machine and IME composition (issue 5566)", () => {
  it("stays open for an IME composition's Escape and closes on a plain Escape", () => {
    const port: AddMachinePort = { listHosts: vi.fn().mockResolvedValue({ ok: true, value: { hosts: [] } }), connect: vi.fn() };
    const { onClose, unmount } = mount(port);
    for (const shape of IME_ESCAPE_SHAPES) {
      const event = imeEscape(shape);
      act(() => window.dispatchEvent(event));
      expect(event.defaultPrevented, shape).toBe(false);
    }
    expect(onClose).not.toHaveBeenCalled();
    act(() => window.dispatchEvent(plainEscape()));
    expect(onClose).toHaveBeenCalledOnce();
    unmount();
  });
});

describe("Add a machine › copying the invite", () => {
  const INVITE = { token: "goat2pen1_copyToken", relay: "https://relay.example", expiresAt: "2030-01-01T00:00:00Z", command: "curl -fsSL https://dl.example/i.sh | sh", windowsCommand: "irm https://dl.example/i.ps1 | iex" };
  const [ONE, TWO] = ["100.88.0.1", "100.88.0.2"] as const;
  const clipboardBefore = Object.getOwnPropertyDescriptor(navigator, "clipboard");
  afterEach(() => {
    vi.useRealTimers();
    if (clipboardBefore) Object.defineProperty(navigator, "clipboard", clipboardBefore);
    else delete (navigator as { clipboard?: unknown }).clipboard;
  });

  const useClipboard = (writeText: ((text: string) => Promise<void>) | null) =>
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: writeText ? { writeText } : undefined });
  const failed = (c: HTMLElement) => [...c.querySelectorAll('[role="alert"][data-add-machine-copy-failed]')].map((el) => el.getAttribute("data-add-machine-copy-failed") + ": " + el.textContent);
  const copied = (c: HTMLElement) => [...c.querySelectorAll("button")].filter((b) => b.textContent?.trim() === "Copied").length;
  const press = async (target: HTMLElement) => {
    await act(async () => target.click());
    await flush();
  };
  const at = (c: HTMLElement, attribute: string, value: string) => c.querySelector<HTMLElement>("[" + attribute + '="' + value + '"]')!;

  /** The invite as each tab shows it: the Pen tab's own, or the panel of a computer picked in the Tailscale tab. */
  async function openInvite(tab: "pen" | "tailscale") {
    const mounted = mount({
      listHosts: async () => ({ ok: true, value: { hosts: [] } }),
      listTailnetPeers: async () => ({ ok: true, value: { tailscale: "running", peers: [ONE, TWO].map((address) => ({ name: "PC-" + address, address, goat: false, os: "windows" })) } }),
      connect: async () => ({ ok: false, message: "unused" }),
      createInvite: async () => ({ ok: true, value: INVITE }),
    });
    await flush();
    await press(at(mounted.container, "data-add-machine-tab", tab));
    await press(tab === "pen" ? button(mounted.container, "Generate invite code") : at(mounted.container, "data-add-machine-tailnet-peer", ONE));
    expect(mounted.container.textContent).toContain(INVITE.token);
    return mounted;
  }

  it.each(["pen", "tailscale"] as const)("%s: a page without a clipboard says the copy failed, never Copied", async (tab) => {
    useClipboard(null);
    const { container } = await openInvite(tab);
    await press(button(container, "Copy"));
    expect(failed(container)).toEqual(["token: Could not copy"]);
    await press(button(container, "Copy command"));
    expect(failed(container)).toEqual(["command: Could not copy"]);
    expect(copied(container)).toBe(0);
  });

  it.each(["pen", "tailscale"] as const)("%s: a refused copy says so, a retry shows Copied for two seconds, and closing leaves no timer", async (tab) => {
    vi.useFakeTimers();
    useClipboard(vi.fn<(text: string) => Promise<void>>().mockRejectedValueOnce(new Error("denied")).mockResolvedValue(undefined));
    const { container, unmount } = await openInvite(tab);
    await press(button(container, "Copy"));
    expect(failed(container)).toEqual(["token: Could not copy"]);
    await press(button(container, "Copy"));
    expect(navigator.clipboard.writeText).toHaveBeenLastCalledWith(INVITE.token);
    expect([failed(container), copied(container)]).toEqual([[], 1]);
    act(() => void vi.advanceTimersByTime(1_900));
    expect(copied(container)).toBe(1);
    act(() => void vi.advanceTimersByTime(200));
    expect(copied(container)).toBe(0);
    const timers = vi.getTimerCount();
    await press(button(container, "Copy"));
    expect([copied(container), vi.getTimerCount()]).toEqual([1, timers + 1]);
    unmount();
    expect(vi.getTimerCount()).toBeLessThanOrEqual(timers);
  });

  it("drops a refusal that arrives after a newer copy worked", async () => {
    let refuse!: () => void;
    const held = new Promise<void>((_resolve, reject) => { refuse = () => reject(new Error("denied")); });
    useClipboard(vi.fn<(text: string) => Promise<void>>().mockReturnValueOnce(held).mockResolvedValue(undefined));
    const { container } = await openInvite("pen");
    await press(button(container, "Copy"));
    await press(button(container, "Copy command"));
    await act(async () => refuse());
    expect([failed(container), copied(container)]).toEqual([[], 1]);
  });

  it.each(["Back", "the Tailscale tab"])("does not show one computer's failed copy on the next one, reached through %s", async (route) => {
    useClipboard(null);
    const { container } = await openInvite("tailscale");
    await press(button(container, "Copy"));
    expect(failed(container)).toHaveLength(1);
    await press(route === "Back" ? button(container, "Back") : at(container, "data-add-machine-tab", "tailscale"));
    await press(at(container, "data-add-machine-tailnet-peer", TWO));
    expect(at(container, "data-add-machine-tailnet-guided", TWO).textContent).toContain(INVITE.token);
    expect(failed(container)).toEqual([]);
  });
});
