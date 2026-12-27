// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HostClient } from "../host/client.ts";
import type { HostSnapshot } from "@goat2/client";
import type { ServerProviderEntry, ThreadCard } from "@goat2/contracts-rs";
import { HostProvider } from "../host/HostProvider.tsx";
import type { HostProviderPort } from "../providers/hostProviderPort.ts";
import { ProvidersProvider } from "../providers/context.tsx";
import { V1ThreadComposer } from "./V1ThreadComposer.tsx";

describe("V1ThreadComposer multi-account usage isolation", () => {
  let host: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    Object.defineProperty(window, "matchMedia", {
      writable: true,
      configurable: true,
      value: vi.fn().mockImplementation((query: string) => ({
        matches: false,
        media: query,
        onchange: null,
        addListener: vi.fn(),
        removeListener: vi.fn(),
        addEventListener: vi.fn(),
        removeEventListener: vi.fn(),
        dispatchEvent: vi.fn(),
      })),
    });
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
  });

  afterEach(() => {
    act(() => root.unmount());
    host.remove();
  });

  it("never falls back to the primary account's usage by bare providerDriver when a secondary providerInstanceId is absent", () => {
    const primaryAntigravity = {
      instanceId: "antigravity",
      driver: "antigravity",
      displayName: "Primary",
      enabled: true,
      capabilities: {},
      probe: {
        installed: true,
        version: "1.5.29",
        status: "ready",
        auth: { status: "authenticated" },
        models: [],
        checkedAt: "2026-12-13T00:00:00Z",
      },
      usage: {
        providerInstanceId: "antigravity",
        checkedAt: "2026-12-13T00:00:00Z",
        windows: [
          {
            id: "gemini-weekly",
            kind: "weekly",
            label: "Gemini Models · Weekly",
            usedPercent: 100,
            exhausted: true,
          },
        ],
      },
    } as unknown as ServerProviderEntry;
    const port = {
      subscribe: (listener: (list: ReadonlyArray<ServerProviderEntry>) => void) => {
        listener([primaryAntigravity]);
        return () => {};
      },
      onRefused: () => () => {},
      watchState: (listener: (state: { status: "live" }) => void) => {
        listener({ status: "live" });
        return () => {};
      },
      call: vi.fn(),
      dispose: vi.fn(),
    } as unknown as HostProviderPort;
    const secondaryCard = {
      id: "t-secondary",
      engine: {
        providerInstanceId: "antigravity-2",
        modelSelection: { instanceId: "antigravity-2", model: "gemini-4-neon" },
        runtimeMode: "full-access",
        cwd: "/repo",
      },
    } as unknown as ThreadCard;
    const client = {
      subscribe: () => () => {},
      getSnapshot: () => ({ state: { cards: { "t-secondary": secondaryCard } } }) as unknown as HostSnapshot,
      setDocumentHidden: () => {},
    } as unknown as HostClient;

    act(() => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <ProvidersProvider port={port}>
            <V1ThreadComposer
              variant="thread"
              dropTargetKey="thread:t-secondary"
              providerInstanceId="antigravity-2"
              providerDriver="antigravity"
              runtimeMode="full-access"
              onRuntimeModeChange={() => {}}
              picker={<span />}
              send={<button type="button">Send</button>}
              input={<div />}
            />
          </ProvidersProvider>
        </HostProvider>,
      );
    });

    expect(host.querySelector("[data-composer-usage-chip]")).toBeNull();
  });
});
