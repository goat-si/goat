// @vitest-environment jsdom
import { act, createElement, Profiler } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { RegistryContext } from "@effect/atom-react";
import { AtomRegistry } from "effect/reactivity";
import {
  DEFAULT_SERVER_SETTINGS,
  EnvironmentId,
  ProjectId,
  ProviderDriverKind,
  ProviderInstanceId,
  ThreadId,
} from "@goat2/contracts";
import type { ThreadCard } from "@goat2/contracts-rs";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { HostClient } from "../host/client";
import { HostProvider } from "../host/HostProvider";
import { memoryStorage } from "../host/outbox";
import type { ConnectionState, Transport } from "../host/transport";
import type { HostFrame } from "../host/wire";
import { installForgePort, type ForgePort } from "../forge/forgePort";
import { goat2ProvidersAtom, goat2SettingsAtom, installProviderPort, type Goat2ProviderEntry } from "../providerPort";
import { setGoat2HostProjects } from "../newThreadDraft";
import { PopoverCreateHandle } from "./ui/popover";
import { ThreadDetailsPanel } from "./chat/ThreadDetailsPanel";
import { EnvironmentSubagentAvatar, ModelSwitchRow, V2LifecycleRow } from "./chat/V2LifecycleRow";
import { RightPanelTab } from "./RightPanelTab";
import ProjectScriptsControl from "./ProjectScriptsControl";
import { HtmlRenderDocument } from "./files/BrowserDocumentFrame";
import { CommandOutputPanel, useCommandOutputStreaming } from "./chat/CommandOutputPanel";
import type { RightPanelSurface } from "../rightPanelStore";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const commandOutputState = vi.hoisted(() => ({
  text: "line 1\n",
  running: true,
}));

vi.mock("../state/query", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../state/query")>();
  return {
    ...actual,
    useEnvironmentQuery: () => ({
      data: { output: { text: commandOutputState.text, truncated: false }, running: commandOutputState.running },
      error: null,
    }),
  };
});

function makeProviderEntry(
  instanceId: string,
  driver: string,
  checkedAt: string,
  models: ReadonlyArray<string>,
  displayName?: string,
): Goat2ProviderEntry {
  return {
    instanceId,
    driver,
    ...(displayName ? { displayName } : {}),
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

function makeCard(id: string, title: string, overrides: Partial<ThreadCard> = {}): ThreadCard {
  return {
    id,
    kind: "user",
    botId: null,
    title,
    projectId: null,
    parent: null,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-6" },
      runtimeMode: "full-access",
      cwd: "/Users/dev/goat2",
    },
    engineRef: null,
    status: "running",
    needsYou: null,
    latestAnswerExcerpt: "initial",
    children: { running: 0, total: 0 },
    followUpMode: "followup",
    archivedAt: null,
    updatedAt: "2026-12-18T00:00:00.000Z",
    epoch: "e1",
    appliedSeq: 1,
    cardSeq: 1,
    ...overrides,
  } as ThreadCard;
}

function createManualHost(initialCards: ReadonlyArray<ThreadCard>) {
  const frameListeners = new Set<(frame: HostFrame) => void>();
  const stateListeners = new Set<(state: ConnectionState) => void>();
  let state: ConnectionState = "open";
  const transport: Transport = {
    get state() {
      return state;
    },
    send() {},
    close() {
      state = "closed";
      for (const cb of stateListeners) cb(state);
    },
    onState(cb) {
      stateListeners.add(cb);
      return () => stateListeners.delete(cb);
    },
    onFrame(cb) {
      frameListeners.add(cb);
      return () => frameListeners.delete(cb);
    },
  };
  const client = new HostClient(transport, {
    outbox: memoryStorage(),
    cache: {
      load: () => ({
        cards: Object.fromEntries(initialCards.map((c) => [c.id, c])),
        bots: {},
      }),
      save: () => {},
    },
    demo: null,
  });
  const emit = (frame: HostFrame) => {
    for (const cb of frameListeners) cb(frame);
  };
  return { client, emit };
}

function nextPublish(client: HostClient, timeoutMs = 2_000): Promise<void> {
  return new Promise((resolve, reject) => {
    // discipline-allow: test-fixed-sleep bounded timeout guard while awaiting HostClient.subscribe publish
    const timer = setTimeout(() => {
      off();
      reject(new Error(`host client did not publish within ${timeoutMs} ms`));
    }, timeoutMs);
    const off = client.subscribe(() => {
      clearTimeout(timer);
      off();
      resolve();
    });
  });
}

let cleanup: (() => void) | null = null;

afterEach(() => {
  cleanup?.();
  cleanup = null;
  installProviderPort(null);
  installForgePort(null);
  setGoat2HostProjects([]);
  commandOutputState.text = "line 1\n";
  commandOutputState.running = true;
  vi.restoreAllMocks();
});

describe("web panel re-render elimination", () => {
  it("ThreadDetailsPanel does not re-render on live text deltas, noisy card updates, or checkedAt-only provider ticks", async () => {
    const card = makeCard("t-details", "Details thread");
    const { client, emit } = createManualHost([card]);
    const stopWatch = client.watchThread(card.id);
    const cardsSubId = client.getSnapshot().state.cardsSubId!;
    const threadSubId = client.getSnapshot().state.threads[card.id]?.subId ?? "sub-1";

    let pushProviders: ((entries: ReadonlyArray<Goat2ProviderEntry>) => void) | null = null;
    installProviderPort({
      subscribe: (listener) => {
        pushProviders = listener;
        listener([makeProviderEntry("codex", "codex", "2026-12-18T00:00:00.000Z", ["gpt-6"])]);
        return () => {
          pushProviders = null;
        };
      },
      watch: () => () => {},
      call: async () => ({}),
    });

    const registry = AtomRegistry.make();
    const onRender = vi.fn();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanup = () => {
      stopWatch();
      act(() => root.unmount());
      client.close();
      container.remove();
    };

    const noop = () => {};
    const asyncNoop = async () => ({ ok: true as const });
    const anchor = { current: null };
    const handle = PopoverCreateHandle();

    act(() => {
      root.render(
        createElement(
          RegistryContext.Provider,
          { value: registry },
          createElement(
            HostProvider,
            { value: { client, now: () => new Date(), desktop: false, build: null } } as unknown as Parameters<typeof HostProvider>[0],
            createElement(
              Profiler,
              { id: "ThreadDetailsPanel", onRender },
              createElement(ThreadDetailsPanel, {
                anchor,
                handle,
                onPresentationChange: noop,
                environmentId: GOAT2_ENVIRONMENT_ID,
                threadId: ThreadId.make(card.id),
                projectId: ProjectId.make("p-1"),
                worktreePath: null,
                isServerThread: true,
                activeProjectName: "goat2",
                activeProjectScripts: undefined,
                preferredScriptId: null,
                keybindings: [],
                availableEditors: [],
                showOpenInPicker: false,
                openInShortcutEnabled: false,
                gitCwd: null,
                isGitRepo: false,
                offersWorkspaceModes: false,
                envLocked: true,
                availableEnvironments: [],
                environmentsWithoutProject: [],
                onEnvModeChange: noop,
                envMode: "local",
                startFromOrigin: false,
                onStartFromOriginChange: noop,
                onComposerFocusRequest: noop,
                onRunProjectScript: noop,
                onAddProjectScript: asyncNoop as never,
                onUpdateProjectScript: asyncNoop as never,
                onDeleteProjectScript: asyncNoop as never,
              }),
            ),
          ),
        ),
      );
    });

    const baselineRenders = onRender.mock.calls.length;
    expect(baselineRenders).toBeGreaterThanOrEqual(1);

    // 1. Live streaming text_append deltas + noisy card_changed updates (appliedSeq, updatedAt, latestAnswerExcerpt).
    await act(async () => {
      const published = nextPublish(client);
      emit({
        type: "card_changed",
        subId: cardsSubId,
        card: {
          ...card,
          updatedAt: "2026-12-18T00:00:05.000Z",
          appliedSeq: 10,
          cardSeq: 10,
          latestAnswerExcerpt: "streaming token 1 2 3",
          openAsks: 1,
        },
      });
      emit({
        type: "text_append",
        subId: threadSubId,
        threadId: card.id,
        itemId: "item-1",
        offset: 0,
        text: "Hello streaming token",
        streamKind: "assistant_text",
      } as HostFrame);
      await published;
    });

    // 2. checkedAt-only provider ticks.
    act(() => {
      pushProviders?.([makeProviderEntry("codex", "codex", "2026-12-18T00:05:00.000Z", ["gpt-6"])]);
      pushProviders?.([makeProviderEntry("codex", "codex", "2026-12-18T00:06:00.000Z", ["gpt-6"])]);
    });

    expect(onRender.mock.calls.length).toBe(baselineRenders);

    // 3. Semantic change on the thread's providerInstanceId (quiet field) DOES re-render ThreadDetailsPanel.
    await act(async () => {
      const published = nextPublish(client);
      emit({
        type: "card_changed",
        subId: cardsSubId,
        card: {
          ...card,
          appliedSeq: 11,
          cardSeq: 11,
          engine: {
            ...card.engine,
            providerInstanceId: "claudeAgent",
            modelSelection: { instanceId: "claudeAgent", model: "opus" },
          },
        },
      });
      await published;
    });
    expect(onRender.mock.calls.length).toBeGreaterThan(baselineRenders);
  });

  it("V2LifecycleRow subagent avatar, provider switch row, and model switch row ignore checkedAt ticks and unrelated provider updates", () => {
    let pushProviders: ((entries: ReadonlyArray<Goat2ProviderEntry>) => void) | null = null;
    installProviderPort({
      subscribe: (listener) => {
        pushProviders = listener;
        listener([
          makeProviderEntry("codex", "codex", "2026-12-18T00:00:00.000Z", ["gpt-6", "gpt-6-mini"], "Codex Main"),
          makeProviderEntry("claudeAgent", "claudeAgent", "2026-12-18T00:00:00.000Z", ["opus"], "Claude Main"),
        ]);
        return () => {
          pushProviders = null;
        };
      },
      watch: () => () => {},
      call: async () => ({}),
    });

    const registry = AtomRegistry.make();
    const avatarRender = vi.fn();
    const switchRender = vi.fn();
    const modelRender = vi.fn();

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    const handoffItem = {
      id: "h-1",
      type: "handoff",
      status: "completed",
      toProviderInstanceId: ProviderInstanceId.make("codex"),
      title: "handed off 2 turns",
    } as never;

    const modelSwitch = {
      from: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-6" },
      to: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-6-mini" },
    } as never;

    act(() => {
      root.render(
        createElement(
          RegistryContext.Provider,
          { value: registry },
          createElement(
            Profiler,
            { id: "avatar", onRender: avatarRender },
            createElement(EnvironmentSubagentAvatar, {
              environmentId: GOAT2_ENVIRONMENT_ID,
              providerInstanceId: ProviderInstanceId.make("codex"),
              driver: ProviderDriverKind.make("codex"),
              status: "running",
            }),
          ),
          createElement(
            Profiler,
            { id: "switch", onRender: switchRender },
            createElement(V2LifecycleRow, {
              item: handoffItem,
              environmentId: GOAT2_ENVIRONMENT_ID,
              createdAt: "2026-12-18T00:00:00.000Z",
              timestampFormat: "24-hour",
              runs: [],
              onOpenThread: () => {},
            }),
          ),
          createElement(
            Profiler,
            { id: "model", onRender: modelRender },
            createElement(ModelSwitchRow, {
              environmentId: GOAT2_ENVIRONMENT_ID,
              modelSwitch,
            }),
          ),
        ),
      );
    });

    const a0 = avatarRender.mock.calls.length;
    const s0 = switchRender.mock.calls.length;
    const m0 = modelRender.mock.calls.length;

    // 1. checkedAt-only tick on both providers -> zero re-renders.
    act(() => {
      pushProviders?.([
        makeProviderEntry("codex", "codex", "2026-12-18T00:05:00.000Z", ["gpt-6", "gpt-6-mini"], "Codex Main"),
        makeProviderEntry("claudeAgent", "claudeAgent", "2026-12-18T00:05:00.000Z", ["opus"], "Claude Main"),
      ]);
    });
    expect(avatarRender.mock.calls.length).toBe(a0);
    expect(switchRender.mock.calls.length).toBe(s0);
    expect(modelRender.mock.calls.length).toBe(m0);

    // 2. Semantic update to UNRELATED provider (claudeAgent models) + unrelated setting toggle -> zero re-renders for codex rows.
    act(() => {
      pushProviders?.([
        makeProviderEntry("codex", "codex", "2026-12-18T00:06:00.000Z", ["gpt-6", "gpt-6-mini"], "Codex Main"),
        makeProviderEntry("claudeAgent", "claudeAgent", "2026-12-18T00:06:00.000Z", ["opus", "sonnet"], "Claude Main"),
      ]);
      registry.set(goat2SettingsAtom, {
        ...DEFAULT_SERVER_SETTINGS,
        enableAssistantStreaming: false,
      });
    });
    expect(avatarRender.mock.calls.length).toBe(a0);
    expect(switchRender.mock.calls.length).toBe(s0);
    expect(modelRender.mock.calls.length).toBe(m0);

    // 3. Semantic update to codex's displayName DOES re-render avatar, switch row, and model row.
    act(() => {
      pushProviders?.([
        makeProviderEntry("codex", "codex", "2026-12-18T00:07:00.000Z", ["gpt-6", "gpt-6-mini"], "Codex Renamed"),
        makeProviderEntry("claudeAgent", "claudeAgent", "2026-12-18T00:07:00.000Z", ["opus", "sonnet"], "Claude Main"),
      ]);
    });
    expect(avatarRender.mock.calls.length).toBe(a0 + 1);
    expect(switchRender.mock.calls.length).toBe(s0 + 1);
    expect(modelRender.mock.calls.length).toBe(m0 + 1);
    expect(container.textContent).toContain("Codex Renamed");
  });

  it("RightPanelTab pull-request icon ignores forge version bumps and unrelated project updates", () => {
    let version = 1;
    const forgeListeners = new Set<() => void>();
    installForgePort({
      isEnabled: () => true,
      getVersion: () => version,
      getListVersion: () => version,
      subscribe: (listener: () => void) => {
        forgeListeners.add(listener);
        return () => forgeListeners.delete(listener);
      },
    } as unknown as ForgePort);

    const onRender = vi.fn();
    const surface: RightPanelSurface = {
      id: "pull-request:acme/api#42",
      kind: "pull-request",
      projectId: "proj-1",
      host: "github.com",
      repository: "acme/api",
      number: 42,
    };

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    const noop = () => {};

    act(() => {
      root.render(
        createElement(
          Profiler,
          { id: "RightPanelTab", onRender },
          createElement(RightPanelTab, {
            surface,
            width: 160,
            dragDisabled: true,
            active: true,
            pending: false,
            title: "PR #42",
            audio: "none",
            canToggleAudio: false,
            audioRuntimeTabId: null,
            previewUrl: null,
            previewCapturedUrl: null,
            theme: "dark",
            environmentId: GOAT2_ENVIRONMENT_ID,
            pullRequestStatusSeed: { state: "open", isDraft: false },
            renaming: false,
            canRename: false,
            ownsDesktopTitleBar: false,
            tabId: "tab-pr",
            panelId: "panel-pr",
            onActivate: noop,
            onClose: noop,
            onAuxClick: noop,
            onContextMenu: noop,
            onStartRename: noop,
            onFinishRename: noop,
          }),
        ),
      );
    });

    const baseline = onRender.mock.calls.length;

    act(() => {
      version = 2;
      for (const listener of forgeListeners) listener();
      setGoat2HostProjects([
        {
          id: "proj-other",
          name: "Other",
          workspaceRoot: "/tmp/other",
          defaultBranch: "main",
          createdAt: "2026-12-18T00:00:00Z",
          updatedAt: "2026-12-18T00:00:00Z",
        } as never,
      ]);
    });

    expect(onRender.mock.calls.length).toBe(baseline);
  });

  it("ProjectScriptsControl and HtmlRenderDocument do not re-render on provider or settings changes", () => {
    const portState: { push: ((entries: ReadonlyArray<Goat2ProviderEntry>) => void) | null } = { push: null };
    installProviderPort({
      subscribe: (listener) => {
        portState.push = listener;
        listener([makeProviderEntry("codex", "codex", "2026-12-18T00:00:00.000Z", ["gpt-6"])]);
        return () => {
          portState.push = null;
        };
      },
      watch: () => () => {},
      call: async () => ({}),
    });

    const registry = AtomRegistry.make();
    const unmountProviders = registry.mount(goat2ProvidersAtom);
    const scriptsRender = vi.fn();
    const htmlRender = vi.fn();
    const noop = () => {};
    const asyncNoop = async () => ({ ok: true as const });

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      unmountProviders();
      container.remove();
    };

    act(() => {
      root.render(
        createElement(
          RegistryContext.Provider,
          { value: registry },
          createElement(
            Profiler,
            { id: "ProjectScriptsControl", onRender: scriptsRender },
            createElement(ProjectScriptsControl, {
              environmentId: GOAT2_ENVIRONMENT_ID,
              scripts: [],
              onRunScript: noop,
              onAddScript: asyncNoop as never,
              onUpdateScript: asyncNoop as never,
              onDeleteScript: asyncNoop as never,
            }),
          ),
          createElement(
            Profiler,
            { id: "HtmlRenderDocument", onRender: htmlRender },
            createElement(HtmlRenderDocument, {
              src: "about:blank",
              title: "Visual",
              threadRef: { environmentId: GOAT2_ENVIRONMENT_ID, threadId: ThreadId.make("t-1") },
            }),
          ),
        ),
      );
    });

    expect(portState.push).not.toBeNull();
    const s0 = scriptsRender.mock.calls.length;
    const h0 = htmlRender.mock.calls.length;

    // Semantic provider update + settings update must land in goat2ProvidersAtom
    // while not re-rendering either component.
    act(() => {
      portState.push!([makeProviderEntry("codex", "codex", "2026-12-18T00:10:00.000Z", ["gpt-6", "gpt-6-pro"])]);
      registry.set(goat2SettingsAtom, {
        ...DEFAULT_SERVER_SETTINGS,
        enableAssistantStreaming: false,
      });
    });

    expect(
      registry.get(goat2ProvidersAtom)?.find((p) => p.instanceId === "codex")?.models,
    ).toHaveLength(2);
    expect(scriptsRender.mock.calls.length).toBe(s0);
    expect(htmlRender.mock.calls.length).toBe(h0);
  });

  it("CommandOutputPanel does not force scrollHeight layout reads when re-rendered with unchanged text, and useCommandOutputStreaming ignores forge version bumps", () => {
    let version = 1;
    const forgeListeners = new Set<() => void>();
    installForgePort({
      isEnabled: () => true,
      getVersion: () => version,
      getListVersion: () => version,
      subscribe: (listener: () => void) => {
        forgeListeners.add(listener);
        return () => forgeListeners.delete(listener);
      },
    } as unknown as ForgePort);

    let streamingRenders = 0;
    function StreamingProbe() {
      streamingRenders += 1;
      const streaming = useCommandOutputStreaming(GOAT2_ENVIRONMENT_ID);
      return createElement("span", null, String(streaming));
    }

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    const renderAll = (tick: number) =>
      createElement(
        "div",
        { "data-tick": tick },
        createElement(StreamingProbe),
        createElement(CommandOutputPanel, {
          environmentId: GOAT2_ENVIRONMENT_ID,
          threadId: ThreadId.make("t-cmd"),
          itemId: "item-cmd" as never,
        }),
      );

    act(() => {
      root.render(renderAll(1));
    });

    const scroller = container.querySelector(".scroll-edge-fade") as HTMLDivElement;
    expect(scroller).not.toBeNull();
    let scrollHeightReads = 0;
    Object.defineProperty(scroller, "scrollHeight", {
      configurable: true,
      get() {
        scrollHeightReads += 1;
        return 240;
      },
    });

    // Re-render parent with unchanged text -> useLayoutEffect must not touch scrollHeight.
    act(() => {
      root.render(renderAll(2));
    });
    expect(scrollHeightReads).toBe(0);

    // Bump forge version -> useCommandOutputStreaming must not re-render.
    const beforeForge = streamingRenders;
    act(() => {
      version = 2;
      for (const listener of forgeListeners) listener();
    });
    expect(streamingRenders).toBe(beforeForge);

    // Update output text -> useLayoutEffect runs and reads scrollHeight once.
    commandOutputState.text = "line 1\nline 2\n";
    act(() => {
      root.render(renderAll(3));
    });
    expect(scrollHeightReads).toBe(1);
  });
});
