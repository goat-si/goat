// @vitest-environment jsdom
// The model picker's provider rail follows the person's provider order (host setting providerOrder, goat-si/goat#4257).
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { HostSettings } from "@goat2/contracts-rs";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { HostProvider, type HostContextValue } from "../host/HostProvider.tsx";
import { DEFAULT_HOST_SETTINGS } from "../settings/scopedHostSettings.ts";
import { ProvidersProvider } from "./context.tsx";
import type { HostProviderPort } from "./hostProviderPort.ts";
import { ModelPicker } from "./ModelPickerPanel.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
});

describe("model picker provider rail order", () => {
  it("lists the rail's providers in the person's order, new ones after", () => {
    const entries = demoProviderEntries("2026-11-29T00:00:00.000Z");
    const port = {
      subscribe: (listener: (list: typeof entries) => void) => {
        listener(entries);
        return () => {};
      },
      onRefused: () => () => {},
      watchState: () => () => {},
      call: vi.fn(),
    } as unknown as HostProviderPort;
    const settings: HostSettings = { ...DEFAULT_HOST_SETTINGS, providerOrder: ["omo", "pi", "codex-2"] };
    const client = {
      setDocumentHidden: () => {},
      watchSettings: (cb: (s: HostSettings | null) => void) => {
        cb(settings);
        return () => {};
      },
    };
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    act(() =>
      root.render(
        <HostProvider value={{ client, now: () => new Date() } as unknown as HostContextValue}>
          <ProvidersProvider port={port}>
            <ModelPicker entries={entries} selection={{ instanceId: "codex", model: "gpt-6.1-sol" }} width={406} onPick={vi.fn()} onClose={vi.fn()} />
          </ProvidersProvider>
        </HostProvider>,
      ),
    );
    cleanup = () => {
      act(() => root.unmount());
      host.remove();
    };
    const rail = [...document.querySelectorAll<HTMLElement>('[role="group"][aria-label="Providers"] [data-rail-provider]')].map(
      (button) => button.dataset.railProvider,
    );
    expect(rail).toEqual(["omo", "pi", "codex-2", "codex", "claudeAgent", "cursor", "opencode", "antigravity", "acp-kimi-code", "acp-kilo"]);
  });
});
