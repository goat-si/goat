import {
  EnvironmentId,
  ProviderDriverKind,
  ProviderInstanceId,
  type ServerConfig,
  type ServerProvider,
} from "@goat2/contracts";
import { describe, expect, it } from "@effect/vitest";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Stream from "effect/Stream";
import { Atom, AtomRegistry } from "effect/reactivity";
import * as EnvironmentRegistry from "../connection/registry.ts";
import * as Persistence from "../platform/persistence.ts";
import { createServerEnvironmentAtoms } from "./server.ts";

const ENV_ID = EnvironmentId.make("env-slicing");

function makeProvider(
  instanceId: string,
  checkedAt: string,
  models: ReadonlyArray<string>,
): ServerProvider {
  return {
    instanceId: ProviderInstanceId.make(instanceId),
    driver: ProviderDriverKind.make("codex"),
    enabled: true,
    installed: true,
    version: "1.0.0",
    status: "ready",
    auth: { status: "authenticated" },
    checkedAt,
    cli: "present",
    cliCheckedAt: checkedAt,
    models: models.map((slug) => ({ slug, name: slug, isCustom: false, capabilities: null })),
    slashCommands: [],
    skills: [],
  } as unknown as ServerProvider;
}

function makeConfig(overrides: Partial<ServerConfig> = {}): ServerConfig {
  return {
    availableEditors: ["cursor"],
    issues: [],
    keybindings: [{ command: "commandPalette.toggle", shortcut: { key: "k", modKey: true, metaKey: false, ctrlKey: false, shiftKey: false, altKey: false } }],
    keybindingsConfigPath: null,
    observability: null,
    providers: [
      makeProvider("codex", "2026-12-18T00:00:00Z", ["gpt-6"]),
      makeProvider("claude", "2026-12-18T00:00:00Z", ["opus"]),
    ],
    settings: { enableAssistantStreaming: true },
    environment: {
      environmentId: ENV_ID,
      serverVersion: "2.0.0",
      capabilities: {
        environmentThemes: true,
        providerWorkspaceSnapshotsOnDemand: true,
      },
    },
    ...overrides,
  } as unknown as ServerConfig;
}

function makeTestRuntime() {
  const registryLayer = Layer.succeed(
    EnvironmentRegistry.EnvironmentRegistry,
    EnvironmentRegistry.EnvironmentRegistry.of({
      entries: Stream.empty,
      stateChanges: () => Stream.empty,
      retryNow: () => Stream.empty as never,
      run: () => Stream.empty as never,
      runStream: () => Stream.empty,
      followStream: () => Stream.empty,
    } as unknown as Parameters<typeof EnvironmentRegistry.EnvironmentRegistry.of>[0]),
  );
  const cacheLayer = Layer.succeed(
    Persistence.EnvironmentCacheStore,
    Persistence.EnvironmentCacheStore.of({
      loadShellMeta: () => Option.none() as never,
      saveShellMeta: () => undefined as never,
      loadShell: () => Option.none() as never,
      saveShell: () => undefined as never,
      loadThread: () => Option.none() as never,
      saveThread: () => undefined as never,
      removeThread: () => undefined as never,
      loadServerConfig: () => Option.none() as never,
      saveServerConfig: () => undefined as never,
      loadVcsRefs: () => Option.none() as never,
      saveVcsRefs: () => undefined as never,
      removeVcsRefs: () => undefined as never,
      clearVcsRefs: () => undefined as never,
      clear: () => undefined as never,
    }),
  );
  return Atom.runtime(Layer.merge(registryLayer, cacheLayer));
}

describe("client-runtime server config & provider slicing", () => {
  it("keeps providersIgnoringCheckedAtAtom stable on checkedAt-only ticks and reuses unchanged providers on partial updates", () => {
    const initialConfig = Atom.make<ServerConfig | null>(makeConfig());
    const server = createServerEnvironmentAtoms(makeTestRuntime(), {
      initialConfigValueAtom: () => initialConfig,
    });
    const registry = AtomRegistry.make();
    const seen: Array<ServerConfig["providers"] | null> = [];
    const unsubscribe = registry.subscribe(
      server.providersIgnoringCheckedAtAtom(ENV_ID),
      (value) => void seen.push(value),
      { immediate: true },
    );
    try {
      expect(seen).toHaveLength(1);
      const first = seen[0]!;

      // Tick only checkedAt / cliCheckedAt on every provider: no emission, exact same references.
      registry.set(
        initialConfig,
        makeConfig({
          providers: [
            makeProvider("codex", "2026-12-18T00:05:00Z", ["gpt-6"]),
            makeProvider("claude", "2026-12-18T00:05:00Z", ["opus"]),
          ],
        }),
      );
      expect(seen).toHaveLength(1);
      expect(registry.get(server.providersIgnoringCheckedAtAtom(ENV_ID))).toBe(first);

      // Semantic change on codex + checkedAt tick on claude: emits once, claude keeps its identity.
      registry.set(
        initialConfig,
        makeConfig({
          providers: [
            makeProvider("codex", "2026-12-18T00:10:00Z", ["gpt-6", "gpt-6-mini"]),
            makeProvider("claude", "2026-12-18T00:10:00Z", ["opus"]),
          ],
        }),
      );
      expect(seen).toHaveLength(2);
      expect(seen[1]![0]!.models).toHaveLength(2);
      expect(seen[1]![1]).toBe(first[1]);
    } finally {
      unsubscribe();
    }
  });

  it("isolates availableEditorsAtom, keybindingsAtom, and capabilitiesAtom from unrelated config churn", () => {
    const initialConfig = Atom.make<ServerConfig | null>(makeConfig());
    const server = createServerEnvironmentAtoms(makeTestRuntime(), {
      initialConfigValueAtom: () => initialConfig,
    });
    const registry = AtomRegistry.make();
    const editorsSeen: Array<unknown> = [];
    const keybindingsSeen: Array<unknown> = [];
    const capabilitiesSeen: Array<unknown> = [];

    const unsubEditors = registry.subscribe(
      server.availableEditorsAtom(ENV_ID),
      (v) => void editorsSeen.push(v),
      { immediate: true },
    );
    const unsubKeybindings = registry.subscribe(
      server.keybindingsAtom(ENV_ID),
      (v) => void keybindingsSeen.push(v),
      { immediate: true },
    );
    const unsubCapabilities = registry.subscribe(
      server.capabilitiesAtom(ENV_ID),
      (v) => void capabilitiesSeen.push(v),
      { immediate: true },
    );

    try {
      expect(editorsSeen).toHaveLength(1);
      expect(keybindingsSeen).toHaveLength(1);
      expect(capabilitiesSeen).toHaveLength(1);

      // Update providers and settings only: none of the three sliced atoms should emit.
      registry.set(
        initialConfig,
        makeConfig({
          providers: [
            makeProvider("codex", "2026-12-18T00:15:00Z", ["gpt-6", "gpt-6-pro"]),
            makeProvider("claude", "2026-12-18T00:15:00Z", ["opus"]),
          ],
          settings: { enableAssistantStreaming: false } as unknown as ServerConfig["settings"],
        }),
      );
      expect(editorsSeen).toHaveLength(1);
      expect(keybindingsSeen).toHaveLength(1);
      expect(capabilitiesSeen).toHaveLength(1);

      // Change only availableEditors: only availableEditorsAtom emits.
      registry.set(
        initialConfig,
        makeConfig({
          availableEditors: ["cursor", "vscode"] as ServerConfig["availableEditors"],
        }),
      );
      expect(editorsSeen).toHaveLength(2);
      expect(keybindingsSeen).toHaveLength(1);
      expect(capabilitiesSeen).toHaveLength(1);

      // Change only capabilities: only capabilitiesAtom emits.
      registry.set(
        initialConfig,
        makeConfig({
          availableEditors: ["cursor", "vscode"] as ServerConfig["availableEditors"],
          environment: {
            environmentId: ENV_ID,
            serverVersion: "2.0.0",
            capabilities: {
              environmentThemes: false,
              providerWorkspaceSnapshotsOnDemand: true,
            },
          } as unknown as ServerConfig["environment"],
        }),
      );
      expect(editorsSeen).toHaveLength(2);
      expect(keybindingsSeen).toHaveLength(1);
      expect(capabilitiesSeen).toHaveLength(2);
    } finally {
      unsubEditors();
      unsubKeybindings();
      unsubCapabilities();
    }
  });
});
