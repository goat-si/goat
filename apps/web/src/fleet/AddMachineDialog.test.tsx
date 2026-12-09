// @vitest-environment jsdom
// What a person sees adding a machine over SSH (GOAT 1 parity: ConnectionEnvironmentsSection.tsx Add device,
// HandoffReview.tsx "Trust this SSH host?", SshPreflightChecklist copy @ 916b5ccc1b2).
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { AddMachineDialog, LAN_LEASE_RENEW_MS, type AddMachinePort } from "./AddMachineDialog.tsx";

const FP = "SHA256:+DiY3wvvV6TuJJhbpZisF/zLDA0zPMSvHdkr4UvCOqU";
const TOKEN = "0123456789abcdef0123456789abcdef";

afterEach(() => {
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

function mount(port: AddMachinePort) {
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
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

  it("keeps the user and port typed before the click", async () => {
    const connect = vi.fn<AddMachinePort["connect"]>().mockResolvedValue({ ok: false, message: "unused" });
    const { container } = mount({
      listHosts: async () => ({ ok: true, value: { hosts: [] } }),
      listTailnetPeers: async () => ({ ok: true, value: { tailscale: "running", peers: [{ name: "mini", address: "100.64.0.21", goat: false, os: "linux" }] } }),
      connect,
    });
    await flush();
    setValue(container.querySelector<HTMLInputElement>('input[name="ssh-user"]')!, "jun");
    setValue(container.querySelector<HTMLInputElement>('input[name="ssh-port"]')!, "2222");
    await act(async () => container.querySelector<HTMLButtonElement>('[data-add-machine-tailnet-peer="100.64.0.21"]')!.click());
    await flush();
    expect(connect).toHaveBeenCalledWith({ target: "100.64.0.21", user: "jun", port: 2222 });
  });

  it("shows no tailnet list when the host has none or cannot read it", async () => {
    const { container } = mount({
      listHosts: async () => ({ ok: true, value: { hosts: [] } }),
      listTailnetPeers: async () => ({ ok: false, message: "Tailscale is not running." }),
      connect: async () => ({ ok: false, message: "unused" }),
    });
    await flush();
    expect(container.querySelector("[data-add-machine-tailnet]")).toBeNull();
  });

  // TS-2: in direct mode off a fleet member publishes no tailnet address, so the host's member filter lets it through
  // and it would read as a computer to add over SSH again. A row that names a machine already in this fleet says so and
  // opens that machine instead.
  it("an already-linked machine says so and opens it instead of connecting over SSH", async () => {
    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
    const connect = vi.fn<AddMachinePort["connect"]>();
    const open = vi.fn();
    const onClose = vi.fn();
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    const port: AddMachinePort = {
      listHosts: async () => ({ ok: true, value: { hosts: [] } }),
      listTailnetPeers: async () => ({
        ok: true,
        value: {
          tailscale: "running",
          peers: [
            { name: "studio", address: "100.64.0.20", goat: false, os: "macos" },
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
    const rows = [...container.querySelectorAll<HTMLButtonElement>("[data-add-machine-tailnet-peer]")];
    expect(rows.every((r) => r.tagName === "BUTTON")).toBe(true);
    const linked = container.querySelector<HTMLButtonElement>('[data-add-machine-tailnet-linked="node-studio"]')!;
    expect(linked.textContent).toContain("In your fleet");
    expect(linked.textContent).toContain("Online");
    expect(linked.textContent).toContain("Open");
    await act(async () => linked.click());
    expect(open).toHaveBeenCalledWith("node-studio");
    expect(onClose).toHaveBeenCalled();
    expect(connect).not.toHaveBeenCalled();
    // The other computer still connects over SSH.
    expect(container.querySelector('[data-add-machine-tailnet-linked]')?.getAttribute("data-add-machine-tailnet-peer")).toBe("100.64.0.20");
    expect(container.querySelector('[data-add-machine-tailnet-peer="100.64.0.21"]')?.textContent).toContain("Connect");
    act(() => root.unmount());
  });

  it("links no row when two fleet machines share the name, and reads only the first MagicDNS label", async () => {
    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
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
    expect(container.querySelector('[data-add-machine-tailnet-peer="100.64.0.20"]')?.getAttribute("data-add-machine-tailnet-linked")).toBe("studio-node");
    expect(container.querySelector('[data-add-machine-tailnet-peer="100.64.0.20"]')?.textContent).toContain("Offline");
    act(() => root.unmount());
  });
});
