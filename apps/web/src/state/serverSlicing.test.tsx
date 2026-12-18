// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { RegistryContext } from "@effect/atom-react";
import { AtomRegistry } from "effect/reactivity";
import { DEFAULT_SERVER_SETTINGS, EnvironmentId, type ServerProvider } from "@goat2/contracts";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { installForgePort, type ForgePort } from "../forge/forgePort";
import { goat2ProvidersAtom, goat2SettingsAtom, installProviderPort, type Goat2ProviderEntry } from "../providerPort";
import { resetDesktopEditorsCacheForTest } from "./shell";
import { primaryServerProvidersAtom, serverEnvironment } from "./server";
import { useEnvironment, useEnvironmentProviders } from "./environments";
import { useServerConfig, useServerConfigs } from "./entities";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function makeEntry(instanceId: string, checkedAt: string, models: ReadonlyArray<string>): Goat2ProviderEntry {
  return {
    instanceId,
    driver: instanceId === "claudeAgent" ? "claudeAgent" : "codex",
    enabled: true,
    probe: {
      installed: true,
      version: "1.0.0",
      status: "ready",
      auth: { status: "authenticated" },
      models: models.map((slug) => ({ slug, name: slug, isCustom: false, capabilities: null })),
      checkedAt,
    },
  };
}

let cleanup: (() => void) | null = null;

afterEach(() => {
  cleanup?.();
  cleanup = null;
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  resetDesktopEditorsCacheForTest();
  installProviderPort(null);
  installForgePort(null);
  vi.restoreAllMocks();
});

describe("web server/environments config & provider slicing", () => {
  it("keeps providersIgnoringCheckedAtAtom, configValueAtom, and primaryServerProvidersAtom stable on checkedAt-only ticks", () => {
    const portState: { push: ((entries: ReadonlyArray<Goat2ProviderEntry>) => void) | null } = { push: null };
    installProviderPort({
      subscribe: (listener) => {
        portState.push = listener;
        listener([
          makeEntry("codex", "2026-12-18T00:00:00.000Z", ["gpt-6"]),
          makeEntry("claudeAgent", "2026-12-18T00:00:00.000Z", ["opus"]),
        ]);
        return () => {
          portState.push = null;
        };
      },
      watch: () => () => {},
      call: async () => ({}),
    });

    const registry = AtomRegistry.make();
    const seenProviders: Array<ReadonlyArray<ServerProvider> | null> = [];
    const seenPrimary: Array<ReadonlyArray<ServerProvider>> = [];
    const seenConfigs: Array<unknown> = [];

    const unsub1 = registry.subscribe(
      serverEnvironment.providersIgnoringCheckedAtAtom(GOAT2_ENVIRONMENT_ID),
      (v) => void seenProviders.push(v),
      { immediate: true },
    );
    const unsub2 = registry.subscribe(
      primaryServerProvidersAtom,
      (v) => void seenPrimary.push(v),
      { immediate: true },
    );
    const unsub3 = registry.subscribe(
      serverEnvironment.configValueAtom(GOAT2_ENVIRONMENT_ID),
      (v) => void seenConfigs.push(v),
      { immediate: true },
    );

    try {
      expect(seenProviders).toHaveLength(1);
      expect(seenPrimary).toHaveLength(1);
      expect(seenConfigs).toHaveLength(1);
      const initialProviders = seenProviders[0]!;
      const initialConfig = seenConfigs[0]!;

      // Tick only checkedAt five times: zero emissions across all three atoms.
      for (let i = 1; i <= 5; i += 1) {
        const at = `2026-12-18T00:0${i}:00.000Z`;
        portState.push?.([
          makeEntry("codex", at, ["gpt-6"]),
          makeEntry("claudeAgent", at, ["opus"]),
        ]);
      }
      expect(seenProviders).toHaveLength(1);
      expect(seenPrimary).toHaveLength(1);
      expect(seenConfigs).toHaveLength(1);
      expect(registry.get(serverEnvironment.configValueAtom(GOAT2_ENVIRONMENT_ID))).toBe(initialConfig);

      // Semantic model change on codex + checkedAt tick on claudeAgent: emits once, claudeAgent keeps its object reference.
      portState.push?.([
        makeEntry("codex", "2026-12-18T00:10:00.000Z", ["gpt-6", "gpt-6-mini"]),
        makeEntry("claudeAgent", "2026-12-18T00:10:00.000Z", ["opus"]),
      ]);
      expect(seenProviders).toHaveLength(2);
      expect(seenPrimary).toHaveLength(2);
      expect(seenConfigs).toHaveLength(2);
      const nextCodex = seenProviders[1]!.find((p) => p.instanceId === "codex");
      const prevClaude = initialProviders.find((p) => p.instanceId === "claudeAgent");
      const nextClaude = seenProviders[1]!.find((p) => p.instanceId === "claudeAgent");
      expect(nextCodex?.models).toHaveLength(2);
      expect(nextClaude).toBe(prevClaude);
    } finally {
      unsub1();
      unsub2();
      unsub3();
    }
  });

  it("isolates availableEditorsAtom, keybindingsAtom, and shellRevealInFileManagerAtom from provider and settings updates", () => {
    const portState: { push: ((entries: ReadonlyArray<Goat2ProviderEntry>) => void) | null } = { push: null };
    installProviderPort({
      subscribe: (listener) => {
        portState.push = listener;
        listener([makeEntry("codex", "2026-12-18T00:00:00.000Z", ["gpt-6"])]);
        return () => {
          portState.push = null;
        };
      },
      watch: () => () => {},
      call: async () => ({}),
    });

    const registry = AtomRegistry.make();
    const unmountProviders = registry.mount(goat2ProvidersAtom);
    const editorsSeen: Array<unknown> = [];
    const keybindingsSeen: Array<unknown> = [];
    const revealSeen: Array<unknown> = [];

    const unsub1 = registry.subscribe(
      serverEnvironment.availableEditorsAtom(GOAT2_ENVIRONMENT_ID),
      (v) => void editorsSeen.push(v),
      { immediate: true },
    );
    const unsub2 = registry.subscribe(
      serverEnvironment.keybindingsAtom(GOAT2_ENVIRONMENT_ID),
      (v) => void keybindingsSeen.push(v),
      { immediate: true },
    );
    const unsub3 = registry.subscribe(
      serverEnvironment.shellRevealInFileManagerAtom(GOAT2_ENVIRONMENT_ID),
      (v) => void revealSeen.push(v),
      { immediate: true },
    );

    try {
      expect(portState.push).not.toBeNull();
      expect(editorsSeen).toHaveLength(1);
      expect(keybindingsSeen).toHaveLength(1);
      expect(revealSeen).toHaveLength(1);

      // Semantic provider update + settings update must actually land in goat2ProvidersAtom
      // while not notifying editors/keybindings/reveal atoms.
      portState.push!([makeEntry("codex", "2026-12-18T00:12:00.000Z", ["gpt-6", "gpt-6-pro"])]);
      registry.set(goat2SettingsAtom, {
        ...DEFAULT_SERVER_SETTINGS,
        enableAssistantStreaming: false,
      });

      expect(
        registry.get(goat2ProvidersAtom)?.find((p) => p.instanceId === "codex")?.models,
      ).toHaveLength(2);
      expect(editorsSeen).toHaveLength(1);
      expect(keybindingsSeen).toHaveLength(1);
      expect(revealSeen).toHaveLength(1);
    } finally {
      unsub1();
      unsub2();
      unsub3();
      unmountProviders();
    }
  });

  it("keeps useEnvironmentProviders stable on checkedAt ticks and skips config subscription for useEnvironment(null)", () => {
    let push: ((entries: ReadonlyArray<Goat2ProviderEntry>) => void) | null = null;
    installProviderPort({
      subscribe: (listener) => {
        push = listener;
        listener([makeEntry("codex", "2026-12-18T00:00:00.000Z", ["gpt-6"])]);
        return () => {
          push = null;
        };
      },
      watch: () => () => {},
      call: async () => ({}),
    });

    const registry = AtomRegistry.make();
    let providersRenders = 0;
    const seenMaps: Array<ReadonlyMap<EnvironmentId, ReadonlyArray<ServerProvider>>> = [];
    let nullEnvRenders = 0;

    function ProvidersProbe() {
      providersRenders += 1;
      const map = useEnvironmentProviders();
      seenMaps.push(map);
      return createElement("div", null, map.size);
    }

    function NullEnvProbe() {
      nullEnvRenders += 1;
      const env = useEnvironment(null);
      return createElement("div", null, env ? env.label : "none");
    }

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    act(() => {
      root.render(
        createElement(
          RegistryContext.Provider,
          { value: registry },
          createElement(ProvidersProbe),
          createElement(NullEnvProbe),
        ),
      );
    });

    expect(providersRenders).toBe(1);
    expect(nullEnvRenders).toBe(1);
    const firstMap = seenMaps[0]!;

    // checkedAt-only tick: neither ProvidersProbe nor NullEnvProbe re-renders.
    act(() => {
      push?.([makeEntry("codex", "2026-12-18T00:05:00.000Z", ["gpt-6"])]);
    });
    expect(providersRenders).toBe(1);
    expect(nullEnvRenders).toBe(1);

    // Semantic provider change: ProvidersProbe re-renders once with a new map; NullEnvProbe still stays at 1 render.
    act(() => {
      push?.([makeEntry("codex", "2026-12-18T00:10:00.000Z", ["gpt-6", "gpt-6-mini"])]);
    });
    expect(providersRenders).toBe(2);
    expect(seenMaps[1]).not.toBe(firstMap);
    expect(nullEnvRenders).toBe(1);
  });

  it("does not re-render useServerConfigs or useServerConfig on forge version bumps when enabled is unchanged", () => {
    let enabled = true;
    let version = 1;
    const listeners = new Set<() => void>();
    const emitForge = () => {
      for (const listener of listeners) listener();
    };
    installForgePort({
      isEnabled: () => enabled,
      getVersion: () => version,
      getListVersion: () => version,
      subscribe: (listener: () => void) => {
        listeners.add(listener);
        return () => listeners.delete(listener);
      },
    } as unknown as ForgePort);

    let configsRenders = 0;
    let singleConfigRenders = 0;
    let remoteConfigRenders = 0;

    function Probe() {
      configsRenders += 1;
      const configs = useServerConfigs();
      return createElement("div", null, String(configs.get(GOAT2_ENVIRONMENT_ID)?.environment.capabilities.threadPullRequestLinking));
    }

    function SingleProbe() {
      singleConfigRenders += 1;
      const config = useServerConfig(GOAT2_ENVIRONMENT_ID);
      return createElement("div", null, String(config?.environment.capabilities.threadPullRequestLinking));
    }

    function RemoteProbe() {
      remoteConfigRenders += 1;
      const config = useServerConfig(EnvironmentId.make("remote-node"));
      return createElement("div", null, String(config !== undefined));
    }

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    act(() => {
      root.render(createElement("div", null, createElement(Probe), createElement(SingleProbe), createElement(RemoteProbe)));
    });
    expect(configsRenders).toBe(1);
    expect(singleConfigRenders).toBe(1);
    expect(remoteConfigRenders).toBe(1);

    // Bump forge version (e.g. git status / pull_request_changed): zero re-renders.
    act(() => {
      version = 2;
      emitForge();
      version = 3;
      emitForge();
    });
    expect(configsRenders).toBe(1);
    expect(singleConfigRenders).toBe(1);
    expect(remoteConfigRenders).toBe(1);

    // Flip forge enabled: local probes re-render once; remote probe stays at 1 render.
    act(() => {
      enabled = false;
      version = 4;
      emitForge();
    });
    expect(configsRenders).toBe(2);
    expect(singleConfigRenders).toBe(2);
    expect(remoteConfigRenders).toBe(1);
  });
});
