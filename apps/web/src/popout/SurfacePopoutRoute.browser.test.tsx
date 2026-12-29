import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import "../changes/V1ChangesSurface.tsx";
import "../components/files/FilePreviewPanel.tsx";
import "../components/ThreadTerminalDrawer.tsx";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { OfflineTransport, type ConnectionState, type Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame } from "../host/wire.ts";
import { ThreadPopoutRoute } from "./ThreadPopoutRoute.tsx";

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.documentElement.classList.remove("wco", "dark");
  document.documentElement.style.removeProperty("--workspace-native-controls-inset");
  localStorage.clear();
});

function mountPopout(
  locationOverride: { readonly pathname: string; readonly search: string },
  client: HostClient,
  width = 920,
  height = 640,
) {
  const box = document.createElement("div");
  box.style.cssText = `width:${width}px;height:${height}px;display:flex;flex-direction:column`;
  document.body.append(box);
  const root = createRoot(box);
  root.render(
    <HostProvider value={{ client, now: () => new Date(2026, 11, 14, 1, 0, 0), desktop: false, build: null }}>
      <ThreadPopoutRoute locationOverride={locationOverride} />
    </HostProvider>,
  );
  cleanups.push(() => {
    root.unmount();
    box.remove();
    client.close();
  });
  return box;
}

describe("Standalone File, Diff & Terminal Popout Windows (Chromium)", () => {
  it.each(["file", "diff", "terminal"])("loads an off-page %s target by machine and retries a failed lookup", async (surface) => {
    const world = demoWorld();
    const machine = { nodeId: "peer", name: "Peer" };
    const card = { ...world.threads["t-billing"]!.card, machine };
    class PagedHost extends FakeHost {
      readonly reads: Extract<ClientFrame, { type: "subscribe_cards" }>[] = [];
      override send(frame: ClientFrame) {
        if (frame.type === "subscribe_cards" && frame.projectPage?.kind === "lookup") {
          this.reads.push(frame);
          return;
        }
        super.send(frame);
      }
      protected override emit(frame: HostFrame) {
        if (frame.type === "cards_caught_up") {
          super.emit({ type: "card_page", subId: frame.subId, pages: [
            { nodeId: machine.nodeId, projectId: card.projectId, before: "10", totalCount: 11, remaining: 1 },
          ] });
        }
        super.emit(frame);
      }
      answer(subId: string, ok: boolean) {
        if (!ok) return this.emit({ type: "error", subId, code: "busy", message: "Try again" });
        this.emit({ type: "card_changed", subId, card });
        this.emit({ type: "card_page", subId, pages: [] });
      }
    }
    const host = new PagedHost(world, {});
    const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: "test" });
    const box = mountPopout({
      pathname: "/popout/thread/t-billing",
      search: `?machine=peer&surface=${surface}&env=local&path=README.md&terminalId=term_one`,
    }, client);
    const state = () => box.querySelector("[data-surface-popout-state]")?.getAttribute("data-surface-popout-state");
    await expect.poll(() => host.reads.length > 0 || state() === "not-found").toBe(true);
    expect(state()).toBe("loading");
    expect(host.reads[0]?.projectPage).toEqual({ kind: "lookup", nodeId: "peer", threadIds: ["t-billing"] });
    host.answer(host.reads[0]!.subId, false);
    await expect.poll(state).toBe("error");
    box.querySelector<HTMLButtonElement>("[data-surface-popout-retry]")!.click();
    await expect.poll(() => host.reads.length).toBe(2);
    expect(state()).toBe("loading");
    expect(host.reads[1]?.projectPage).toEqual(host.reads[0]?.projectPage);
    host.answer(host.reads[1]!.subId, true);
    await expect.poll(() => box.querySelector(`[data-surface-popout-body="${surface}"]`)).not.toBeNull();
    expect(client.projectPages.getSnapshot()[0]?.before).toBe("10");
  });

  it("installs timelineHostAtom so binary/image previews resolve workspace_asset_url in standalone File popouts", async () => {
    const world = demoWorld();
    const inner = new FakeHost(world, {});
    const listeners = new Set<(frame: HostFrame) => void>();
    inner.onFrame((frame) => {
      for (const listener of listeners) listener(frame);
    });
    const assetRequests: string[] = [];
    const tinyPngDataUrl =
      "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2dIAAAAASUVORK5CYII=";
    const transport: Transport = {
      get state(): ConnectionState {
        return inner.state;
      },
      close: () => inner.close(),
      onState: (listener) => inner.onState(listener),
      onFrame: (listener) => {
        listeners.add(listener);
        return () => listeners.delete(listener);
      },
      send(frame: ClientFrame) {
        if (frame.type === "workspace_asset_url") {
          assetRequests.push(frame.relativePath);
          queueMicrotask(() => {
            const reply = {
              type: "command_result",
              reqId: frame.reqId,
              ok: true,
              value: { assetUrl: { relativeUrl: tinyPngDataUrl, expiresAt: 4_000_000_000_000 } },
            } as unknown as HostFrame;
            for (const listener of listeners) listener(reply);
          });
          return;
        }
        inner.send(frame);
      },
    };
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });

    const box = mountPopout(
      { pathname: "/popout/thread/t-billing", search: "?surface=file&env=goat2-local&path=assets%2Flogo.png" },
      client,
    );

    await expect.poll(() => assetRequests.length).toBeGreaterThan(0);
    await expect.poll(() => box.querySelector<HTMLImageElement>("img")?.src).toContain("data:image/png");
    expect(box.textContent).not.toContain("Not connected to the host");
  });

  it("recovers from a failed initial terminal_list when clicking Retry in a standalone Terminal popout", async () => {
    const world = demoWorld();
    const inner = new FakeHost(world, {});
    const listeners = new Set<(frame: HostFrame) => void>();
    inner.onFrame((frame) => {
      for (const listener of listeners) listener(frame);
    });
    let listAttempts = 0;
    const transport: Transport = {
      get state(): ConnectionState {
        return inner.state;
      },
      close: () => inner.close(),
      onState: (listener) => inner.onState(listener),
      onFrame: (listener) => {
        listeners.add(listener);
        return () => listeners.delete(listener);
      },
      send(frame: ClientFrame) {
        if (frame.type === "terminal_list") {
          listAttempts += 1;
          if (listAttempts === 1) {
            queueMicrotask(() => {
              const reply = {
                type: "command_result",
                reqId: frame.reqId,
                ok: false,
                error: { code: "internal", reason: "temporary", message: "Transient list error" },
              } as unknown as HostFrame;
              for (const listener of listeners) listener(reply);
            });
            return;
          }
        }
        inner.send(frame);
      },
    };
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
    await expect.poll(() => client.getSnapshot().connection).toBe("open");
    const opened = await client.terminalOpen({
      threadId: "t-billing",
      cwd: "/demo/web-dashboard",
      cols: 80,
      rows: 24,
    });
    const terminalId = (opened.value as { terminal: { terminalId: string } }).terminal.terminalId;

    const box = mountPopout(
      {
        pathname: "/popout/thread/t-billing",
        search: `?surface=terminal&env=goat2-local&terminalId=${encodeURIComponent(terminalId)}`,
      },
      client,
    );

    await expect.poll(() => box.querySelector("[data-surface-popout-state='error']")).not.toBeNull();
    const retryBtn = box.querySelector<HTMLButtonElement>("[data-surface-popout-retry]")!;
    expect(retryBtn).not.toBeNull();
    retryBtn.click();

    await expect.poll(() => box.querySelector("[data-terminal-owner='popout']")).not.toBeNull();
    expect(listAttempts).toBeGreaterThanOrEqual(2);
  });

  it("renders a live standalone Terminal popout bound to an active PTY session", async () => {
    const liveWorld = demoWorld();
    const liveClient = new HostClient(new FakeHost(liveWorld, {}), { outbox: memoryStorage(), cache: null, demo: "test" });
    await expect.poll(() => liveClient.getSnapshot().connection).toBe("open");
    const opened = await liveClient.terminalOpen({
      threadId: "t-billing",
      cwd: "/demo/web-dashboard",
      cols: 80,
      rows: 24,
    });
    expect(opened.ok).toBe(true);
    const terminalId = (opened.value as { terminal: { terminalId: string } }).terminal.terminalId;

    const liveBox = mountPopout(
      {
        pathname: "/popout/thread/t-billing",
        search: `?surface=terminal&env=goat2-local&terminalId=${encodeURIComponent(terminalId)}`,
      },
      liveClient,
    );

    await expect.poll(() => liveBox.querySelector("[data-surface-popout='terminal']")).not.toBeNull();
    await expect.poll(() => liveBox.querySelector("[data-terminal-owner='popout']")).not.toBeNull();
    expect(liveBox.querySelector("[data-popout-return-main]")).not.toBeNull();
  });

  it("renders remote machine breadcrumb and UX-STATE-01 disconnected state with Retry recovery", async () => {
    const offlineClient = new HostClient(new OfflineTransport(), {
      outbox: memoryStorage(),
      cache: null,
      demo: null,
    });

    const box = mountPopout(
      {
        pathname: "/popout/thread/t-remote-1",
        search: "?machine=mac-studio&surface=file&env=local&path=README.md",
      },
      offlineClient,
      400,
      480,
    );

    await expect.poll(() => box.querySelector("[data-surface-popout-state='disconnected']")).not.toBeNull();
    expect(box.querySelector("[data-surface-popout-machine]")?.textContent).toBe("mac-studio");
    expect(box.querySelector("[data-surface-popout-target]")?.textContent).toBe("README.md");
    expect(box.querySelector("[data-surface-popout-retry]")).not.toBeNull();
    expect(box.querySelector("[data-surface-popout-return]")).not.toBeNull();
    expect(box.querySelector("[data-surface-popout-close]")).not.toBeNull();
  });
});
