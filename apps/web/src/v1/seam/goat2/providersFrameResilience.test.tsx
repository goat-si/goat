// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AtomRegistry } from "effect/reactivity";
import { ProviderGlyph } from "@goat2/provider-icons";
import { HostClient } from "../../../host/client.ts";
import { demoProviderEntries } from "../../../host/fakeProviders.ts";
import { HostProvider } from "../../../host/HostProvider.tsx";
import { memoryStorage } from "../../../host/outbox.ts";
import type { ConnectionState, Transport } from "../../../host/transport.ts";
import type { ClientFrame, HostFrame } from "../../../host/wire.ts";
import { setWebLocaleForTest } from "../../../i18n/index.ts";
import { DEFAULT_UI } from "../../../ui-state/uiState.ts";
import { goat2ProvidersAtom, installProviderPort, type ProviderPort } from "./providerPort.ts";
import { ProvidersProvider, useProviderEntries } from "../../../providers/context.tsx";
import { hostProviderPort } from "../../../providers/hostProviderPort.ts";
import { ModelChip } from "../../../providers/ModelChip.tsx";
import { ProvidersContent } from "../../../providers/ProvidersMode.tsx";
import type { ServerProviderEntry } from "../../../providers/wire.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

class ScriptedTransport implements Transport {
  state: ConnectionState = "connecting";
  sent: ClientFrame[] = [];
  private frameCbs = new Set<(frame: HostFrame) => void>();
  private stateCbs = new Set<(state: ConnectionState) => void>();

  send(frame: ClientFrame) {
    this.sent.push(frame);
  }
  onFrame(cb: (frame: HostFrame) => void) {
    this.frameCbs.add(cb);
    return () => {
      this.frameCbs.delete(cb);
    };
  }
  onState(cb: (state: ConnectionState) => void) {
    this.stateCbs.add(cb);
    return () => {
      this.stateCbs.delete(cb);
    };
  }
  open() {
    this.state = "open";
    for (const cb of this.stateCbs) cb("open");
  }
  close() {
    this.state = "closed";
    for (const cb of this.stateCbs) cb("closed");
  }
  emit(frame: HostFrame) {
    for (const cb of this.frameCbs) cb(frame);
  }
}

/** Mirrors ThreadMode.tsx ThreadProviderIcon: resolves non-default instanceId -> driver from providers feed. */
function SidebarThreadRowIcon({ instanceId }: { readonly instanceId: string }) {
  const entries = useProviderEntries();
  const driver = entries?.find((entry) => entry.instanceId === instanceId)?.driver ?? instanceId;
  return (
    <span data-testid="sidebar-provider-icon" data-provider-icon={driver}>
      <ProviderGlyph driver={driver} size={14} />
    </span>
  );
}

const AT = "2026-12-04T11:46:00.000Z";
const origScrollIntoView = HTMLElement.prototype.scrollIntoView;
let activeRoot: Root | null = null;
let activeHost: HTMLDivElement | null = null;
let activeDispose: (() => void) | null = null;

beforeEach(() => {
  document.body.innerHTML = "";
  HTMLElement.prototype.scrollIntoView = vi.fn();
  setWebLocaleForTest("en");
});

afterEach(() => {
  if (activeRoot) {
    const root = activeRoot;
    act(() => root.unmount());
    activeRoot = null;
  }
  activeDispose?.();
  activeDispose = null;
  if (activeHost) {
    activeHost.remove();
    activeHost = null;
  }
  installProviderPort(null);
  setWebLocaleForTest(null);
  HTMLElement.prototype.scrollIntoView = origScrollIntoView;
  vi.restoreAllMocks();
});

describe("providers frame resilience (blank version & malformed entry)", () => {
  it("keeps sidebar row icon, model picker, and Settings > Providers working when one provider sends version ''", () => {
    const warnSpy = vi.spyOn(console, "warn").mockImplementation(() => {});
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    transport.open();

    // Wire the exact App.tsx order: hostProviderPort -> installProviderPort (mounts goat2ProvidersAtom first) -> ProvidersProvider.
    const port = hostProviderPort(client);
    const registry = AtomRegistry.make();
    installProviderPort(port as unknown as ProviderPort);
    const unmountAtom = registry.mount(goat2ProvidersAtom);

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    activeHost = container;
    activeRoot = root;
    activeDispose = () => {
      unmountAtom();
      port.dispose();
      client.close();
    };

    const setUi = vi.fn();
    act(() => {
      root.render(
        <HostProvider value={{ client, desktop: false, build: null, now: () => new Date(AT) }}>
          <ProvidersProvider port={port}>
            <SidebarThreadRowIcon instanceId="codex-2" />
            <ModelChip
              selection={{ instanceId: "codex", model: "gpt-6.1-sol" }}
              onChange={vi.fn()}
              label="Thread"
              scopeKey="thread-blank-version"
            />
            <ProvidersContent ui={DEFAULT_UI} setUi={setUi} />
          </ProvidersProvider>
        </HostProvider>,
      );
    });

    const sub = transport.sent.find(
      (frame): frame is Extract<ClientFrame, { type: "subscribe_providers" }> =>
        frame.type === "subscribe_providers",
    );
    expect(sub).toBeDefined();

    const demo = demoProviderEntries(AT);
    const codex = demo.find((entry) => entry.instanceId === "codex")!;
    const codex2 = demo.find((entry) => entry.instanceId === "codex-2")!;
    const claude = {
      ...demo.find((entry) => entry.instanceId === "claudeAgent")!,
      probe: {
        ...demo.find((entry) => entry.instanceId === "claudeAgent")!.probe,
        status: "ready" as const,
        auth: { status: "authenticated" as const },
      },
    };
    const piBlankVersion: ServerProviderEntry = {
      ...codex,
      instanceId: "pi",
      driver: "pi",
      displayName: "Pi",
      probe: {
        ...codex.probe,
        version: "",
        models: [
          {
            slug: "default",
            name: "Pi default",
            isCustom: false,
            capabilities: { optionDescriptors: [] },
          },
        ],
      },
    };

    // Emit the providers frame carrying the blank-version pi entry alongside healthy providers.
    act(() => {
      transport.emit({
        type: "providers",
        subId: sub!.subId,
        providers: [piBlankVersion, codex, codex2, claude],
      });
    });

    // 1. Sidebar row icon resolves codex-2 -> codex (not broken fallback "codex-2").
    const sidebarIcon = container.querySelector('[data-testid="sidebar-provider-icon"]');
    expect(sidebarIcon?.getAttribute("data-provider-icon")).toBe("codex");

    // 2. Settings > Providers leaves "Loading providers…" and renders healthy providers.
    expect(container.textContent).not.toContain("Loading providers");
    expect(container.textContent).toContain("Codex");

    // 3. Model picker renders and lists the healthy providers' models.
    const trigger = container.querySelector<HTMLButtonElement>('button[aria-haspopup="dialog"]');
    expect(trigger).not.toBeNull();
    act(() => {
      trigger!.click();
    });
    expect(document.body.textContent).toContain("Claude");
    expect(document.body.textContent).toContain("GPT-6.1 Sol");

    // 4. v1 seam atom decoded the provider list without dropping it (pi's blank version became null).
    const v1Providers = registry.get(goat2ProvidersAtom);
    expect(v1Providers).not.toBeNull();
    expect(v1Providers?.some((provider) => provider.instanceId === "codex")).toBe(true);
    expect(v1Providers?.some((provider) => provider.instanceId === "claudeAgent")).toBe(true);
    const piV1 = v1Providers?.find((provider) => provider.instanceId === "pi");
    expect(piV1?.version).toBeNull();

    // 5. Exactly one console.warn naming instanceId ("pi") and field ("version").
    const matchingWarnings = warnSpy.mock.calls.filter((args) => {
      const text = args.map(String).join(" ");
      return text.includes("pi") && text.includes("version");
    });
    expect(matchingWarnings).toHaveLength(1);
  });

  it("skips an unrecoverably malformed provider entry with one console.warn and renders healthy siblings", () => {
    const warnSpy = vi.spyOn(console, "warn").mockImplementation(() => {});
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    transport.open();

    const port = hostProviderPort(client);
    const registry = AtomRegistry.make();
    installProviderPort(port as unknown as ProviderPort);
    const unmountAtom = registry.mount(goat2ProvidersAtom);

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    activeHost = container;
    activeRoot = root;
    activeDispose = () => {
      unmountAtom();
      port.dispose();
      client.close();
    };

    act(() => {
      root.render(
        <HostProvider value={{ client, desktop: false, build: null, now: () => new Date(AT) }}>
          <ProvidersProvider port={port}>
            <SidebarThreadRowIcon instanceId="codex-2" />
            <ProvidersContent ui={DEFAULT_UI} setUi={vi.fn()} />
          </ProvidersProvider>
        </HostProvider>,
      );
    });

    const sub = transport.sent.find(
      (frame): frame is Extract<ClientFrame, { type: "subscribe_providers" }> =>
        frame.type === "subscribe_providers",
    );
    expect(sub).toBeDefined();

    const demo = demoProviderEntries(AT);
    const codex = demo.find((entry) => entry.instanceId === "codex")!;
    const codex2 = demo.find((entry) => entry.instanceId === "codex-2")!;
    const badEntry = {
      instanceId: "broken-pi",
      driver: "pi",
      enabled: true,
      probe: null,
    } as unknown as ServerProviderEntry;

    act(() => {
      transport.emit({
        type: "providers",
        subId: sub!.subId,
        providers: [badEntry, codex, codex2],
      });
    });

    const sidebarIcon = container.querySelector('[data-testid="sidebar-provider-icon"]');
    expect(sidebarIcon?.getAttribute("data-provider-icon")).toBe("codex");
    expect(container.textContent).not.toContain("Loading providers");
    const v1Providers = registry.get(goat2ProvidersAtom);
    expect(v1Providers?.some((provider) => provider.instanceId === "codex")).toBe(true);
    expect(v1Providers?.some((provider) => provider.instanceId === "broken-pi")).toBe(false);

    const matchingWarnings = warnSpy.mock.calls.filter((args) => {
      const text = args.map(String).join(" ");
      return text.includes("broken-pi") && text.includes("probe");
    });
    expect(matchingWarnings).toHaveLength(1);
  });

  it("skips entries with malformed required enabled or probe.installed booleans instead of coercing to false", () => {
    const warnSpy = vi.spyOn(console, "warn").mockImplementation(() => {});
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    transport.open();
    const seen: ServerProviderEntry[][] = [];
    const stop = client.watchProviders((list) => {
      seen.push(list);
    });
    const sub = transport.sent.find(
      (frame): frame is Extract<ClientFrame, { type: "subscribe_providers" }> =>
        frame.type === "subscribe_providers",
    );
    expect(sub).toBeDefined();

    const codex = demoProviderEntries(AT).find((entry) => entry.instanceId === "codex")!;
    const badEnabled = {
      ...codex,
      instanceId: "bad-enabled",
      enabled: "true",
    } as unknown as ServerProviderEntry;
    const badInstalled = {
      ...codex,
      instanceId: "bad-installed",
      probe: {
        ...codex.probe,
        installed: "yes",
      },
    } as unknown as ServerProviderEntry;

    transport.emit({
      type: "providers",
      subId: sub!.subId,
      providers: [badEnabled, badInstalled, codex],
    });

    expect(seen).toHaveLength(1);
    expect(seen[0]!.map((entry) => entry.instanceId)).toEqual(["codex"]);
    expect(
      warnSpy.mock.calls.filter((args) => {
        const text = args.map(String).join(" ");
        return text.includes("bad-enabled") && text.includes("enabled");
      }),
    ).toHaveLength(1);
    expect(
      warnSpy.mock.calls.filter((args) => {
        const text = args.map(String).join(" ");
        return text.includes("bad-installed") && text.includes("probe.installed");
      }),
    ).toHaveLength(1);
    stop();
    client.close();
  });

  it("isolates throwing HostClient provider and feed watchers so remaining watchers still receive frames", () => {
    const warnSpy = vi.spyOn(console, "warn").mockImplementation(() => {});
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    transport.open();
    const seenProviders: string[][] = [];
    const seenStates: string[] = [];
    const stopBadProvider = client.watchProviders(() => {
      throw new Error("boom in providers watcher");
    });
    const stopGoodProvider = client.watchProviders((list) => {
      seenProviders.push(list.map((entry) => entry.instanceId));
    });
    const stopBadState = client.watchProviderState((state) => {
      if (state.status === "live") throw new Error("boom in feed watcher");
    });
    const stopGoodState = client.watchProviderState((state) => {
      seenStates.push(state.status);
    });
    const sub = transport.sent.find(
      (frame): frame is Extract<ClientFrame, { type: "subscribe_providers" }> =>
        frame.type === "subscribe_providers",
    );
    expect(sub).toBeDefined();
    const codex = demoProviderEntries(AT).find((entry) => entry.instanceId === "codex")!;
    expect(() =>
      transport.emit({ type: "providers", subId: sub!.subId, providers: [codex] }),
    ).not.toThrow();
    expect(seenProviders).toEqual([["codex"]]);
    expect(seenStates.at(-1)).toBe("live");
    expect(warnSpy).toHaveBeenCalled();
    stopBadProvider();
    stopGoodProvider();
    stopBadState();
    stopGoodState();
    client.close();
  });
});
