// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ForgeGithubAppStatus } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import type { OutboxEntry } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame } from "../host/wire.ts";
import { GITHUB_APP_PENDING_POLL_MS, GithubAppSignInCard } from "./GithubAppSignInCard.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

class ScriptedTransport implements Transport {
  state: ConnectionState = "connecting";
  sent: ClientFrame[] = [];
  private frames = new Set<(f: HostFrame) => void>();
  private states = new Set<(s: ConnectionState) => void>();
  send(f: ClientFrame) {
    this.sent.push(f);
  }
  onFrame(cb: (f: HostFrame) => void) {
    this.frames.add(cb);
    return () => this.frames.delete(cb);
  }
  onState(cb: (s: ConnectionState) => void) {
    this.states.add(cb);
    return () => this.states.delete(cb);
  }
  close() {
    this.setState("closed");
  }
  open() {
    this.setState("open");
  }
  setState(next: ConnectionState) {
    this.state = next;
    for (const cb of this.states) cb(next);
  }
  emit(f: HostFrame) {
    for (const cb of this.frames) cb(f);
  }
}

const memoryOutbox = () => {
  let entries: OutboxEntry[] = [];
  return {
    load: () => entries,
    save: (next: OutboxEntry[]) => {
      entries = next;
    },
  };
};

type GithubAppFrame = Extract<ClientFrame, { type: "forge_github_app" }>;

const cleanups: Array<() => void> = [];
afterEach(() => {
  while (cleanups.length > 0) cleanups.pop()?.();
  vi.useRealTimers();
});

function mount(isRemoteScope = false) {
  const transport = new ScriptedTransport();
  const client = new HostClient(transport, { outbox: memoryOutbox(), cache: null, demo: null });
  cleanups.push(() => client.close());
  transport.open();
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  const opened: string[] = [];
  act(() => {
    root.render(
      <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
        <GithubAppSignInCard isRemoteScope={isRemoteScope} targetLabel="Studio" onOpenExternalUrl={(url) => opened.push(url)} />
      </HostProvider>,
    );
  });
  const frames = () => transport.sent.filter((f): f is GithubAppFrame => f.type === "forge_github_app");
  const answer = async (frame: GithubAppFrame, status: ForgeGithubAppStatus) => {
    await act(async () => {
      transport.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { forgeGithubApp: status } });
      await Promise.resolve();
    });
  };
  const button = (label: string) =>
    Array.from(container.querySelectorAll("button")).find((b) => b.textContent?.trim() === label) ?? null;
  return { transport, container, frames, answer, button, opened };
}

const signedOut: ForgeGithubAppStatus = {
  configured: true,
  appName: "GOAT for GitHub",
  hosts: [{ host: "github.com", state: "signedOut" }],
};

describe("GithubAppSignInCard", () => {
  it("hides sign-in with the host's reason when no GitHub App is configured", async () => {
    const view = mount();
    const [status] = view.frames();
    expect(status).toMatchObject({ action: "status" });
    expect(status?.host).toBeUndefined();
    await view.answer(status!, {
      configured: false,
      unavailableReason: "To turn it on, add the clientId to github-app.json.",
      hosts: [],
    });
    const unavailable = view.container.querySelector("[data-github-app-unavailable]");
    expect(unavailable?.textContent).toContain("GitHub App sign-in is not set up on this machine.");
    expect(unavailable?.textContent).toContain("To turn it on, add the clientId to github-app.json.");
    expect(view.button("Sign in")).toBeNull();
  });

  it("signs in with a device code, polls while pending, then signs out", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const view = mount();
    await view.answer(view.frames()[0]!, signedOut);
    expect(view.container.querySelector("[data-github-app-card]")?.getAttribute("aria-label")).toBe(
      "Sign in with GOAT for GitHub",
    );

    act(() => view.button("Sign in")!.click());
    const start = view.frames().at(-1)!;
    expect(start).toMatchObject({ action: "start", host: "github.com" });
    await view.answer(start, {
      ...signedOut,
      hosts: [
        {
          host: "github.com",
          state: "pending",
          prompt: { userCode: "ABCD-1234", verificationUri: "https://github.com/login/device", expiresAt: Date.now() + 900_000 },
        },
      ],
    });
    expect(view.container.querySelector("[data-github-app-code]")?.textContent).toBe("ABCD-1234");
    act(() => view.button("Open GitHub")!.click());
    expect(view.opened).toEqual(["https://github.com/login/device"]);

    // While pending the card asks the host again.
    const before = view.frames().length;
    await act(async () => {
      vi.advanceTimersByTime(GITHUB_APP_PENDING_POLL_MS);
      await Promise.resolve();
    });
    const poll = view.frames().at(-1)!;
    expect(view.frames().length).toBe(before + 1);
    expect(poll).toMatchObject({ action: "status" });
    await view.answer(poll, {
      ...signedOut,
      hosts: [
        {
          host: "github.com",
          state: "signedIn",
          account: "octocat",
          accessExpiresAt: Date.now() + 28_800_000,
          lastResult: { outcome: "signedIn", message: "Signed in to github.com as octocat." },
        },
      ],
    });
    expect(view.container.querySelector("[data-github-app-account]")?.textContent).toBe("as octocat");
    expect(view.container.querySelector("[data-github-app-prompt]")).toBeNull();
    // No more polling once the sign-in ended.
    const settled = view.frames().length;
    await act(async () => {
      vi.advanceTimersByTime(GITHUB_APP_PENDING_POLL_MS * 3);
      await Promise.resolve();
    });
    expect(view.frames().length).toBe(settled);

    act(() => view.button("Review access on GitHub")!.click());
    expect(view.opened.at(-1)).toBe("https://github.com/settings/apps/authorizations");
    act(() => view.button("Sign out")!.click());
    expect(view.frames().at(-1)).toMatchObject({ action: "signOut", host: "github.com" });
  });

  it("keeps polling a pending sign-in after the host fails to answer", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const view = mount();
    await view.answer(view.frames()[0]!, signedOut);
    act(() => view.button("Sign in")!.click());
    await view.answer(view.frames().at(-1)!, {
      ...signedOut,
      hosts: [
        {
          host: "github.com",
          state: "pending",
          prompt: { userCode: "ABCD-1234", verificationUri: "https://github.com/login/device", expiresAt: Date.now() + 900_000 },
        },
      ],
    });
    const fail = async () => {
      const before = view.frames().length;
      await act(async () => {
        vi.advanceTimersByTime(GITHUB_APP_PENDING_POLL_MS);
        await Promise.resolve();
      });
      expect(view.frames().length).toBe(before + 1);
      const poll = view.frames().at(-1)!;
      expect(poll).toMatchObject({ action: "status" });
      await act(async () => {
        view.transport.emit({ type: "command_result", reqId: poll.reqId, ok: false, error: { code: "unavailable", reason: "host_busy", message: "Host is busy.", retryable: true } });
        await Promise.resolve();
      });
    };
    // Two failures in a row with the same message: the card still asks again.
    await fail();
    await fail();
    await fail();
    expect(view.container.querySelector("[role=alert]")?.textContent).toBe("Host is busy.");
  });

  it("shows a failed sign-in as an alert and lets the user cancel a pending one", async () => {
    const view = mount();
    await view.answer(view.frames()[0]!, {
      ...signedOut,
      hosts: [
        {
          host: "github.com",
          state: "signedOut",
          lastResult: { outcome: "denied", message: "The sign-in was cancelled on GitHub." },
        },
      ],
    });
    expect(view.container.querySelector('[data-github-app-result="denied"]')?.getAttribute("role")).toBe("alert");

    act(() => view.button("Sign in")!.click());
    await view.answer(view.frames().at(-1)!, {
      ...signedOut,
      hosts: [
        {
          host: "github.com",
          state: "pending",
          prompt: { userCode: "WXYZ-9876", verificationUri: "https://github.com/login/device", expiresAt: Date.now() + 900_000 },
        },
      ],
    });
    act(() => view.button("Cancel")!.click());
    expect(view.frames().at(-1)).toMatchObject({ action: "cancel", host: "github.com" });
  });

  it("refuses an unsafe verification link and sends nothing for another machine", async () => {
    const view = mount();
    await view.answer(view.frames()[0]!, {
      ...signedOut,
      hosts: [
        {
          host: "github.com",
          state: "pending",
          prompt: { userCode: "ABCD-1234", verificationUri: "javascript:alert(1)", expiresAt: Date.now() + 900_000 },
        },
      ],
    });
    expect(view.button("Open GitHub")).toBeNull();

    const remote = mount(true);
    expect(remote.frames()).toEqual([]);
    expect(remote.container.querySelector("[data-github-app-remote-only]")?.textContent).toContain("Studio");
  });

  it("offers Retry on status failure and reloads automatically when the host reconnects", async () => {
    const view = mount();
    const first = view.frames()[0]!;
    await act(async () => {
      view.transport.emit({
        type: "command_result",
        reqId: first.reqId,
        ok: false,
        error: { code: "unavailable", reason: "disconnected", message: "Host disconnected", retryable: true },
      });
      await Promise.resolve();
    });
    expect(view.container.querySelector('[role="alert"]')?.textContent).toContain("Host disconnected");
    const retry = view.container.querySelector<HTMLButtonElement>("[data-github-app-retry]");
    expect(retry).not.toBeNull();

    // Clicking Retry re-requests status and clears the error once it succeeds.
    await act(async () => {
      retry!.click();
      await Promise.resolve();
    });
    expect(view.frames().length).toBe(2);
    const second = view.frames()[1]!;
    await act(async () => {
      view.transport.emit({
        type: "command_result",
        reqId: second.reqId,
        ok: false,
        error: { code: "unavailable", reason: "disconnected", message: "Still offline", retryable: true },
      });
      await Promise.resolve();
    });

    // Transport reconnects -> card automatically re-requests status without requiring a manual click.
    await act(async () => {
      view.transport.setState("closed");
      await Promise.resolve();
    });
    await act(async () => {
      view.transport.open();
      await Promise.resolve();
    });
    expect(view.frames().length).toBe(3);
    await view.answer(view.frames()[2]!, signedOut);
    expect(view.container.querySelector('[role="alert"]')).toBeNull();
    expect(view.button("Sign in")).not.toBeNull();
  });

  it("clears previous host status and error immediately when HostProvider swaps clients", async () => {
    const transportA = new ScriptedTransport();
    const clientA = new HostClient(transportA, { outbox: memoryOutbox(), cache: null, demo: null });
    const transportB = new ScriptedTransport();
    const clientB = new HostClient(transportB, { outbox: memoryOutbox(), cache: null, demo: null });
    cleanups.push(() => clientA.close(), () => clientB.close());
    transportA.open();
    transportB.open();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanups.push(() => {
      act(() => root.unmount());
      container.remove();
    });
    const renderWith = (client: HostClient) =>
      act(() => {
        root.render(
          <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
            <GithubAppSignInCard isRemoteScope={false} targetLabel="Host" />
          </HostProvider>,
        );
      });

    renderWith(clientA);
    const frameA = transportA.sent.find((f): f is GithubAppFrame => f.type === "forge_github_app")!;
    await act(async () => {
      transportA.emit({
        type: "command_result",
        reqId: frameA.reqId,
        ok: true,
        value: { forgeGithubApp: { ...signedOut, appName: "Host A App" } },
      });
      await Promise.resolve();
    });
    expect(container.textContent).toContain("Host A App");

    // Switch primary host to clientB (still pending): Host A's app name must clear immediately.
    renderWith(clientB);
    expect(container.textContent).not.toContain("Host A App");
    expect(container.querySelector('[role="status"]')).not.toBeNull();
  });
});

describe("GithubAppSignInCard copy failures", () => {
  it.each([
    ["refused", { writeText: () => Promise.reject(new Error("denied")) }],
    ["missing", undefined],
  ])("says so beside the code when the clipboard is %s, until a copy works", async (_case, clipboard) => {
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: clipboard });
    cleanups.push(() => Reflect.deleteProperty(navigator, "clipboard"));
    const view = mount();
    await view.answer(view.frames()[0]!, {
      ...signedOut,
      hosts: [
        {
          host: "github.com",
          state: "pending",
          prompt: { userCode: "WDJB-MJHT", verificationUri: "https://github.com/login/device", expiresAt: Date.now() + 900_000 },
        },
      ],
    });
    await act(async () => view.button("Copy code")?.click());
    const alert = view.container.querySelector('[data-github-app-prompt] [role="alert"]');
    expect(alert?.textContent).toBe("Could not copy. Select the code and copy it yourself.");

    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: () => Promise.resolve() } });
    await act(async () => view.button("Copy code")?.click());
    expect(view.container.querySelector('[role="alert"]')).toBeNull();
    expect(view.button("Copied")).not.toBeNull();
  });
});
