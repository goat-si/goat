// @vitest-environment jsdom
// Exercises the real thread composer. Most cases override the plan-mode gate (gate.enabled true/false); with
// gate.enabled === null the production switch in planMode.ts decides (owner 2026-12-05: Plan mode is off).
import { act, forwardRef } from "react";
import type { V1ComposerEditorHandle } from "../surfaces.ts";
import { resetNewThreadWorkspace, setRemoteNewThreadOptions, targetNewThreadMachine } from "../surfaces.ts";

vi.mock("@legendapp/list/react", () => ({
  LegendList: (props: { data: readonly unknown[]; renderItem: (info: { item: unknown; index: number }) => React.ReactNode }) => (
    <div>{props.data.map((item, index) => <div key={index}>{props.renderItem({ item, index })}</div>)}</div>
  ),
}));
const gate = vi.hoisted(() => ({ enabled: true as boolean | null }));
vi.mock("./planMode.ts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./planMode.ts")>();
  return {
    ...actual,
    interactionModeAvailable: (v: Parameters<typeof actual.interactionModeAvailable>[0]) =>
      gate.enabled === null ? actual.interactionModeAvailable(v) : gate.enabled && v.supported && !v.remote && !v.bot,
  };
});
let editor: V1ComposerEditorHandle | null = null;
vi.mock("../surfaces.ts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../surfaces.ts")>();
  return { ...actual, V1ComposerEditor: forwardRef<V1ComposerEditorHandle, React.ComponentProps<typeof actual.V1ComposerEditor>>((props, ref) => <actual.V1ComposerEditor {...props} ref={(value) => { editor = value; if (typeof ref === "function") ref(value); else if (ref) ref.current = value; }} />) };
});
import { createRoot } from "react-dom/client";
import { beforeAll, afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ModelPicker as DeferredModelPicker } from "../providers/deferredModelPicker.ts";
import { DEFAULT_HOST_SETTINGS } from "@goat2/client";
import { newChatStarter } from "../mux/newChatTerminal.ts";
import { ThreadColumn } from "./ThreadMode.tsx";
import { HostProvider } from "../host/HostProvider.tsx";
import { HostClient } from "../host/client.ts";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame, ThreadCard } from "../host/wire.ts";
import { ProvidersProvider } from "../providers/context.tsx";
import { hostProviderPort } from "../providers/hostProviderPort.ts";
import type { ServerProviderEntry } from "../providers/wire.ts";
import { item as makeItem } from "../host/fakeHost.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { selectCodexModel } from "../test/testSelectModel.ts";
import { composerDraftKeyForThread, getComposerDraft, setComposerDraftQuote } from "../composer/composerDraftStore.ts";
// V1ComposerTriggerMenu lazy-loads ComposerTriggerMenu; preloading it keeps dynamic import latency out of slash tests (#6777).
import "../composer/ComposerTriggerMenu.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
vi.setConfig({ testTimeout: 30_000 });

const origRangeRect = Range.prototype.getBoundingClientRect;
const origMatchMedia = window.matchMedia;
const origRAF = globalThis.requestAnimationFrame;
const origCAF = globalThis.cancelAnimationFrame;
const origRO = globalThis.ResizeObserver;
const origScrollIntoView = HTMLElement.prototype.scrollIntoView;
const origFonts = Object.getOwnPropertyDescriptor(document, "fonts");

beforeEach(() => {
  Object.defineProperty(document, "fonts", { configurable: true, value: { addEventListener: vi.fn(), removeEventListener: vi.fn(), ready: Promise.resolve() } });
  window.localStorage.clear();
  resetNewThreadWorkspace();
  gate.enabled = true;
  window.matchMedia = vi.fn((query: string) => ({
    matches: false,
    media: query,
    onchange: null,
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
    addListener: vi.fn(),
    removeListener: vi.fn(),
    dispatchEvent: vi.fn(() => false),
  })) as unknown as typeof window.matchMedia;
  globalThis.requestAnimationFrame = ((cb: FrameRequestCallback) => {
    cb(0);
    return 1;
  }) as typeof requestAnimationFrame;
  globalThis.cancelAnimationFrame = vi.fn() as unknown as typeof cancelAnimationFrame;
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    } as unknown as typeof ResizeObserver;
  }
  HTMLElement.prototype.scrollIntoView = vi.fn();
});

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  resetNewThreadWorkspace();
  editor = null;
  cleanup = null;
  document.body.innerHTML = "";
  Range.prototype.getBoundingClientRect = origRangeRect;
  window.matchMedia = origMatchMedia;
  globalThis.requestAnimationFrame = origRAF;
  globalThis.cancelAnimationFrame = origCAF;
  globalThis.ResizeObserver = origRO;
  HTMLElement.prototype.scrollIntoView = origScrollIntoView;
  if (origFonts) Object.defineProperty(document, "fonts", origFonts);
  else Reflect.deleteProperty(document, "fonts");
});

class ScriptedTransport implements Transport {
  state: ConnectionState = "open";
  sent: ClientFrame[] = [];
  private frameCbs = new Set<(f: HostFrame) => void>();
  private stateCbs = new Set<(s: ConnectionState) => void>();
  send(frame: ClientFrame) {
    this.sent.push(frame);
  }
  onFrame(cb: (f: HostFrame) => void) {
    this.frameCbs.add(cb);
    return () => {
      this.frameCbs.delete(cb);
    };
  }
  onState(cb: (s: ConnectionState) => void) {
    this.stateCbs.add(cb);
    return () => {
      this.stateCbs.delete(cb);
    };
  }
  emit(frame: HostFrame) {
    for (const cb of this.frameCbs) cb(frame);
  }
  close() {}
}

function handoffEntries(): ServerProviderEntry[] {
  return demoProviderEntries("2026-12-01T00:00:00Z").map((entry) => {
    const { message: _drop, ...probeRest } = entry.probe;
    return {
      ...entry,
      capabilities: { ...entry.capabilities, sessions: { ...entry.capabilities.sessions, supportsProviderSwitchingViaHandoff: true } },
      ...(entry.instanceId === "claudeAgent"
        ? { probe: { ...probeRest, status: "ready" as const, auth: { status: "authenticated" as const } } }
        : {}),
    };
  });
}

function startedCard(patch: Partial<ThreadCard> = {}): ThreadCard {
  return {
    id: "t-started",
    kind: "user",
    title: "Started thread",
    projectId: null,
    botId: null,
    parent: null,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" },
      runtimeMode: "full-access",
      cwd: "/tmp/demo",
    },
    engineRef: { driver: "codex", id: "sess-1" },
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: "Finished initial step.",
    latestRunCompletedAt: "2026-12-01T00:00:00Z",
    children: { running: 0, total: 0 },
    followUpMode: "steer",
    archivedAt: null,
    updatedAt: "2026-12-01T00:00:01Z",
    epoch: "e1",
    appliedSeq: 2,
    cardSeq: 2,
    ...patch,
  } as ThreadCard;
}

function mountThreadColumn(opts: { storageScope?: string; providerHandoff?: true; card?: ThreadCard | null; supported?: boolean; persistence?: boolean }) {
  const transport = new ScriptedTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null, storageScope: opts.storageScope ?? null });
  const port = hostProviderPort(client);
  let currentCard: ThreadCard | null = opts.card === undefined ? startedCard() : opts.card;

  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);

  const renderCard = (nextCard: ThreadCard | null) => {
    currentCard = nextCard;
    act(() => {
      root.render(
        <HostProvider value={{ client, desktop: false, build: null, now: () => new Date("2026-12-01T00:01:00Z") }}>
          <ProvidersProvider port={port}>
            <ThreadColumn key={currentCard?.id ?? "new"} card={currentCard} onStarted={vi.fn()} />
          </ProvidersProvider>
        </HostProvider>,
      );
    });
  };

  renderCard(currentCard);
  const settings = transport.sent.find(frame => frame.type === "subscribe_settings");
  if (settings) act(() => transport.emit({ type: "settings", subId: settings.subId, settings: DEFAULT_HOST_SETTINGS }));

  const cardsSub = transport.sent.find((f): f is Extract<ClientFrame, { type: "subscribe_cards" }> => f.type === "subscribe_cards");
  if (!cardsSub) throw new Error("Expected subscribe_cards frame");
  act(() => transport.emit({ type: "cards_caught_up", subId: cardsSub.subId, cursor: { epoch: "e1", cardSeq: 0 } }));

  const providersSub = transport.sent.find(
    (f): f is Extract<ClientFrame, { type: "subscribe_providers" }> => f.type === "subscribe_providers",
  );
  if (!providersSub) throw new Error("Expected subscribe_providers frame");

  const entries = handoffEntries();
  const selection = startedCard().engine.modelSelection;
  if (opts.persistence) {
    const model = entries.find((entry) => entry.instanceId === selection.instanceId)!.probe.models.find((item) => item.slug === selection.model)!;
    model.capabilities!.optionDescriptors!.push({ type: "boolean", id: "persistenceMode", label: "Persistence mode" });
  }
  act(() => {
    transport.emit({
      type: "providers",
      subId: providersSub.subId,
      providers: entries.map((p) => p.instanceId === selection.instanceId ? { ...p, showInteractionModeToggle: opts.supported ?? true, planMode: { supported: opts.supported ?? true } } : p),
      ...(opts.providerHandoff ? { providerHandoff: true } : {}),
    });
  });

  cleanup = () => {
    act(() => {
      port.dispose();
      root.unmount();
    });
    host.remove();
    client.close();
  };

  const changeCommands = () =>
    transport.sent.filter(
      (f): f is Extract<ClientFrame, { type: "change_thread" }> => f.type === "change_thread",
    );

  return { transport, client, renderCard, changeCommands, host };
}

function modeButton(host: HTMLElement): HTMLButtonElement | null {
  return host.querySelector<HTMLButtonElement>('button[aria-label*="mode. Click"]');
}
function write(text: string) {
  if (!editor) throw new Error("missing editor");
  act(() => editor!.setValue(text));
}
async function enter(host: HTMLElement) {
  await act(async () => {
    host.querySelector<HTMLElement>('[data-testid="composer-editor"]')!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    await Promise.resolve();
  });
}

beforeAll(() => DeferredModelPicker.preload()); // The picker panel is its own chunk: loaded first, as the idle preload does.
describe("interaction mode composer", () => {
  it("does not offer a local workspace save for a remote plan when thread IDs collide", async () => {
    const machine = { nodeId: "remote-node", name: "Remote" };
    const local = startedCard({ id: "same-id" });
    const remote = startedCard({ id: "same-id", machine, title: "Remote" });
    const { host, transport, client } = mountThreadColumn({ card: remote });
    const cards = transport.sent.find((frame) => frame.type === "subscribe_cards");
    if (!cards || cards.type !== "subscribe_cards") throw new Error("missing card subscription");
    await act(async () => {
      transport.emit({ type: "card_changed", subId: cards.subId, card: local });
      transport.emit({ type: "card_changed", subId: cards.subId, card: remote });
      transport.emit({ type: "cards_caught_up", subId: cards.subId, cursor: { epoch: "e1", cardSeq: remote.cardSeq } });
      client.retryThreadView(threadKey(remote.id, machine));
      await Promise.resolve();
    });
    const sub = transport.sent.findLast((frame) => frame.type === "subscribe_thread" && frame.machine?.nodeId === machine.nodeId);
    if (!sub || sub.type !== "subscribe_thread") throw new Error("missing remote subscription");
    const at = "2026-12-01T00:00:00Z";
    await act(async () => {
      transport.emit({ type: "thread_event", subId: sub.subId, threadId: remote.id, machine, line: {
        v: 1, seq: 1, at, type: "item.completed", runId: "r1", engineLocator: null,
        item: makeItem(remote.id, "r1", "plan1", at, { type: "proposed_plan", planId: "plan1", markdown: "# Remote plan", streaming: false }),
      } });
      transport.emit({ type: "thread_caught_up", subId: sub.subId, threadId: remote.id, machine, cursor: { epoch: "e1", seq: 1 } });
      await Promise.resolve();
    });
    const actions = host.querySelector<HTMLButtonElement>('button[aria-label="Plan actions"]');
    expect(actions).not.toBeNull();
    await act(async () => { actions!.click(); await Promise.resolve(); });
    const save = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((node) => node.textContent?.includes("Save to workspace"));
    expect(save).toBeDefined();
    expect(save?.getAttribute("aria-disabled")).toBe("true");
    await act(async () => { save?.click(); await Promise.resolve(); });
    expect(transport.sent.filter((frame) => frame.type === "workspace_write_file")).toEqual([]);
    await act(async () => {
      transport.emit({ type: "card_removed", subId: cards.subId, threadId: remote.id, machine, cardSeq: remote.cardSeq + 1 });
      transport.emit({ type: "cards_caught_up", subId: cards.subId, cursor: { epoch: "e1", cardSeq: remote.cardSeq + 1 } });
      await Promise.resolve();
    });
    const stillDisabled = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((node) => node.textContent?.includes("Save to workspace"));
    expect(stillDisabled?.getAttribute("aria-disabled")).toBe("true");
    await act(async () => { stillDisabled?.click(); await Promise.resolve(); });
    expect(transport.sent.filter((frame) => frame.type === "workspace_write_file")).toEqual([]);
  });
  it("routes remote plan save to the remote machine when remotePanels is advertised and disables it after card_removed", async () => {
    const machine = { nodeId: "remote-node", name: "Remote" };
    const local = startedCard({ id: "same-id" });
    const remote = startedCard({ id: "same-id", machine, title: "Remote" });
    const { host, transport, client } = mountThreadColumn({ card: remote });
    const cards = transport.sent.find((frame) => frame.type === "subscribe_cards");
    if (!cards || cards.type !== "subscribe_cards") throw new Error("missing card subscription");
    await act(async () => {
      transport.emit({ type: "card_changed", subId: cards.subId, card: local });
      transport.emit({ type: "card_changed", subId: cards.subId, card: remote });
      transport.emit({ type: "cards_caught_up", subId: cards.subId, cursor: { epoch: "e1", cardSeq: remote.cardSeq } });
      client.retryThreadView(threadKey(remote.id, machine));
      await Promise.resolve();
    });
    const statusSub = transport.sent.find((frame) => frame.type === "subscribe_host_status");
    if (!statusSub || statusSub.type !== "subscribe_host_status") throw new Error("missing host status subscription");
    const sub = transport.sent.findLast((frame) => frame.type === "subscribe_thread" && frame.machine?.nodeId === machine.nodeId);
    if (!sub || sub.type !== "subscribe_thread") throw new Error("missing remote subscription");
    const at = "2026-12-01T00:00:00Z";
    await act(async () => {
      transport.emit({ type: "host_status", subId: statusSub.subId, remotePanels: true } as unknown as HostFrame);
      transport.emit({ type: "thread_event", subId: sub.subId, threadId: remote.id, machine, line: {
        v: 1, seq: 1, at, type: "item.completed", runId: "r1", engineLocator: null,
        item: makeItem(remote.id, "r1", "plan1", at, { type: "proposed_plan", planId: "plan1", markdown: "# Remote plan", streaming: false }),
      } });
      transport.emit({ type: "thread_caught_up", subId: sub.subId, threadId: remote.id, machine, cursor: { epoch: "e1", seq: 1 } });
      await Promise.resolve();
    });
    const actions = host.querySelector<HTMLButtonElement>('button[aria-label="Plan actions"]');
    expect(actions).not.toBeNull();
    await act(async () => { actions!.click(); await Promise.resolve(); });
    const save = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((node) => node.textContent?.includes("Save to workspace"));
    expect(save).toBeDefined();
    expect(save?.getAttribute("aria-disabled")).toBeNull();
    // Removing the remote card must immediately disable workspace save and never fall back to the colliding local thread.
    await act(async () => {
      transport.emit({ type: "card_removed", subId: cards.subId, threadId: remote.id, machine, cardSeq: remote.cardSeq + 1 });
      transport.emit({ type: "cards_caught_up", subId: cards.subId, cursor: { epoch: "e1", cardSeq: remote.cardSeq + 1 } });
      await Promise.resolve();
    });
    const disabledAfterRemove = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((node) => node.textContent?.includes("Save to workspace"));
    expect(disabledAfterRemove?.getAttribute("aria-disabled")).toBe("true");
    await act(async () => { disabledAfterRemove?.click(); await Promise.resolve(); });
    expect(transport.sent.filter((frame) => frame.type === "workspace_write_file")).toEqual([]);
  });
  it("keeps an empty thread's compact command in the composer without sending", async () => {
    const { host, transport } = mountThreadColumn({ card: null });
    write("/compact");
    await enter(host);
    expect(host.querySelector('[role="alert"]')?.textContent).toContain("Start the thread first");
    expect(editor?.getValue()).toBe("/compact");
    expect(transport.sent.some((frame) => frame.type === "start_thread" || frame.type === "send_input")).toBe(false);
  });
  it("explains when older conversation history is unknown", async () => {
    const { host, transport } = mountThreadColumn({ card: startedCard() });
    write("/compact");
    await enter(host);
    expect(host.querySelector('[role="alert"]')?.textContent).toContain("Conversation history is unavailable");
    expect(transport.sent.some((frame) => frame.type === "send_input")).toBe(false);
  });
  it("toggles optimistically, rolls back refusal, and follows later cards and reload", async () => {
    const { host, transport, changeCommands, renderCard } = mountThreadColumn({});
    expect(modeButton(host)?.textContent).toContain("Build");
    await act(async () => { modeButton(host)!.click(); await Promise.resolve(); });
    expect(modeButton(host)?.textContent).toContain("Plan");
    const cmd = changeCommands()[0]!;
    expect(cmd.interactionMode).toBe("plan");
    await act(async () => {
      transport.emit({ type: "command_result", reqId: cmd.reqId, ok: false, error: { code: "permission_denied", reason: "not_allowed", message: "refused", retryable: false } });
      await Promise.resolve();
    });
    expect(modeButton(host)?.textContent).toContain("Build");
    expect(host.textContent).toContain("refused");
    renderCard(startedCard({ interactionMode: "plan", cardSeq: 3 }));
    expect(modeButton(host)?.textContent).toContain("Plan");
    renderCard(startedCard({ interactionMode: "default", cardSeq: 4 }));
    expect(modeButton(host)?.textContent).toContain("Build");
    renderCard(null);
    renderCard(startedCard({ interactionMode: "plan", cardSeq: 5 }));
    expect(modeButton(host)?.textContent).toContain("Plan");
  });

  it("intercepts standalone commands, clears input, and never sends provider messages", async () => {
    const { host, transport, changeCommands } = mountThreadColumn({});
    write("/plan");
    await enter(host);
    expect(changeCommands().at(-1)?.interactionMode).toBe("plan");
    expect(editor!.getValue()).toBe("");
    expect(transport.sent.filter((f) => f.type === "send_input")).toHaveLength(0);
    write("/default");
    await enter(host);
    expect(changeCommands().at(-1)?.interactionMode).toBe("default");
    expect(editor!.getValue()).toBe("");
    expect(transport.sent.filter((f) => f.type === "send_input")).toHaveLength(0);
  });

  it("hides the toggle for unsupported and remote cards", () => {
    const { host, renderCard } = mountThreadColumn({ supported: false });
    expect(modeButton(host)).toBeNull();
    renderCard(startedCard({ machine: { nodeId: "remote", name: "remote" } }));
    expect(modeButton(host)).toBeNull();
  });
});

it("selects /plan and /default from the slash menu", async () => {
  const { host, changeCommands } = mountThreadColumn({});
  for (const mode of ["plan", "default"] as const) {
    act(() => editor!.insertText(`/${mode}`));
    let option: HTMLElement | undefined;
    await vi.waitFor(
      async () => {
        await act(async () => {});
        option = Array.from(document.querySelectorAll<HTMLElement>('[role="option"]')).find((e) =>
          e.textContent?.includes(`/${mode}`),
        );
        expect(option).toBeTruthy();
      },
      { timeout: 5_000 },
    );
    await act(async () => { option!.click(); await Promise.resolve(); });
    expect(changeCommands().at(-1)?.interactionMode).toBe(mode);
    expect(editor!.getValue()).toBe("");
    expect(modeButton(host)?.textContent).toContain(mode === "plan" ? "Plan" : "Build");
  }
});

it("omits interactionMode from a local start while the switch is off", async () => {
  gate.enabled = false;
  const { host, transport } = mountThreadColumn({ card: null });
  selectCodexModel(host);
  expect(modeButton(host)).toBeNull();
  write("start local");
  await enter(host);
  const start = transport.sent.find((f) => f.type === "start_thread");
  expect(start).toBeTruthy();
  expect(start).not.toHaveProperty("interactionMode");
});

it("pre-selects the first healthy local provider on New Chat (NEW-CHAT-MODEL-01)", async () => {
  const { host, transport } = mountThreadColumn({ card: null });
  write("start with default healthy provider");
  await enter(host);
  expect(transport.sent.filter((frame) => frame.type === "start_thread")).toHaveLength(1);
  expect(transport.sent.find((frame) => frame.type === "start_thread")).toMatchObject({
    text: "start with default healthy provider",
    modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" },
  });
});

it("keeps a remote new draft unsent until a model is explicitly picked", async () => {
  const { host, transport } = mountThreadColumn({ card: null });
  act(() => targetNewThreadMachine({ nodeId: "remote", name: "remote" }));
  act(() => setRemoteNewThreadOptions({ nodeId: "remote", name: "remote" }, [], handoffEntries(), []));
  write("start after selection");
  await enter(host);
  expect(transport.sent.filter((frame) => frame.type === "start_thread")).toHaveLength(0);
  expect(editor?.getValue()).toBe("start after selection");
  selectCodexModel(host);
  await enter(host);
  expect(transport.sent.filter((frame) => frame.type === "start_thread")).toHaveLength(1);
  expect(transport.sent.find((frame) => frame.type === "start_thread")).toMatchObject({
    text: "start after selection",
    modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" },
    machine: { nodeId: "remote", name: "remote" },
  });
});

it("hides the control and omits interactionMode for a remote target even with the switch on", async () => {
  const { host, transport } = mountThreadColumn({ card: null });
  selectCodexModel(host);
  expect(modeButton(host)).not.toBeNull();
  act(() => targetNewThreadMachine({ nodeId: "remote", name: "remote" }));
  // S1b: Send waits for the remote machine's catalog; the picker would load it over the peer options RPC.
  act(() => setRemoteNewThreadOptions({ nodeId: "remote", name: "remote" }, [], handoffEntries(), []));
  selectCodexModel(host);
  expect(modeButton(host)).toBeNull();
  write("start remote");
  await enter(host);
  const start = transport.sent.find((f) => f.type === "start_thread");
  expect(start).toHaveProperty("machine.nodeId", "remote");
  expect(start).toMatchObject({ modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" } });
  expect(start).not.toHaveProperty("interactionMode");
});

it("starts a remote worktree from HEAD when no ref picker is available", async () => {
  const { host, transport } = mountThreadColumn({ card: null });
  const machine = { nodeId: "remote", name: "remote" };
  const project = { id: "remote-repo", title: "Repo", workspaceRoot: "/repo", defaultModelSelection: null, scripts: [], createdAt: "2026-01-01T00:00:00Z", updatedAt: "2026-01-01T00:00:00Z", deletedAt: null };
  act(() => targetNewThreadMachine(machine));
  act(() => setRemoteNewThreadOptions(machine, [project], handoffEntries(), [project.id]));
  selectCodexModel(host);
  expect(host.querySelector('select[aria-label="Project"]')).toBeNull();
  const projectTrigger = host.querySelector<HTMLElement>("[data-draft-project-trigger]")!;
  expect(projectTrigger).not.toBeNull();
  await act(async () => { projectTrigger.click(); });
  const repoOption = Array.from(document.querySelectorAll<HTMLElement>('[role="option"]')).find((el) => el.textContent?.includes("Repo"))!;
  expect(repoOption).toBeDefined();
  await act(async () => { repoOption.click(); });
  const workspaceTrigger = host.querySelector<HTMLButtonElement>('button[aria-label="Workspace"]')!;
  expect(workspaceTrigger).not.toBeNull();
  await act(async () => { workspaceTrigger.click(); });
  const worktreeItem = Array.from(document.querySelectorAll<HTMLElement>('[role="menuitemradio"]')).find((el) => el.textContent?.includes("New worktree"))!;
  expect(worktreeItem).toBeDefined();
  await act(async () => { worktreeItem.click(); });
  expect(host.textContent).toContain("From current branch");
  write("start remote worktree");
  await enter(host);
  expect(transport.sent.find((f) => f.type === "start_thread")).toMatchObject({ machine, modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" }, workspaceStrategy: { type: "worktree", baseRef: "HEAD", startFromOrigin: true } });
});

it("hides the toggle on a remote card with a supported provider", () => {
  const { host } = mountThreadColumn({ card: startedCard({ machine: { nodeId: "remote", name: "remote" } }) });
  expect(modeButton(host)).toBeNull();
});

it("sends a selected mode on a local start when enabled", async () => {
  const { host, transport } = mountThreadColumn({ card: null });
  selectCodexModel(host);
  act(() => modeButton(host)!.click());
  write("start in plan mode");
  await enter(host);
  const start = transport.sent.find((f) => f.type === "start_thread");
  expect(start).toHaveProperty("interactionMode", "plan");
});

it("omits interactionMode for an unsupported provider on a local start", async () => {
  const { host, transport } = mountThreadColumn({ card: null, supported: false });
  selectCodexModel(host);
  expect(modeButton(host)).toBeNull();
  write("start with unsupported provider");
  await enter(host);
  const start = transport.sent.find((f) => f.type === "start_thread");
  expect(start).toBeTruthy();
  expect(start).not.toHaveProperty("interactionMode");
});

it("sends a slash command with arguments as ordinary provider input", async () => {
  const { host, transport, changeCommands } = mountThreadColumn({});
  write("/plan details");
  await enter(host);
  expect(changeCommands()).toHaveLength(0);
  const sent = transport.sent.find((f) => f.type === "send_input");
  expect(sent).toHaveProperty("text", "/plan details");
});

it("treats /plan as normal input when the switch is off", async () => {
  gate.enabled = false;
  const { host, transport, changeCommands } = mountThreadColumn({});
  write("/plan");
  await enter(host);
  expect(changeCommands()).toHaveLength(0);
  expect(transport.sent.find((f) => f.type === "send_input")).toHaveProperty("text", "/plan");
});

describe("production plan switch (owner 2026-12-05: Plan mode is off everywhere)", () => {
  beforeEach(() => { gate.enabled = null; });

  it("renders no Plan/Build toggle and no /plan command for a provider that supports Plan", async () => {
    const { host, transport } = mountThreadColumn({ card: null });
    selectCodexModel(host);
    expect(modeButton(host)).toBeNull();
    act(() => editor!.insertText("/pl"));
    await vi.waitFor(
      async () => {
        await act(async () => {});
        expect(document.querySelector('[data-composer-trigger-menu="true"]')).not.toBeNull();
      },
      { timeout: 5_000 },
    );
    const options = Array.from(document.querySelectorAll<HTMLElement>('[role="option"]')).map((e) => e.textContent ?? "");
    expect(options.some((text) => text.includes("/plan"))).toBe(false);
    write("start a thread");
    await enter(host);
    const start = transport.sent.find((f) => f.type === "start_thread");
    expect(start).toBeTruthy();
    expect(start).not.toHaveProperty("interactionMode");
  });

  it("loads a thread saved in plan mode as default and sends /plan as text", async () => {
    const { host, transport, changeCommands } = mountThreadColumn({ card: startedCard({ interactionMode: "plan" }) });
    expect(modeButton(host)).toBeNull();
    write("/plan");
    await enter(host);
    expect(changeCommands()).toHaveLength(0);
    expect(transport.sent.find((f) => f.type === "send_input")).toHaveProperty("text", "/plan");
  });
});

it("updates a displayed command failure when the language changes", async () => {
  const { loadWebLocale, setWebLocaleForTest } = await import("../i18n/index");
  const ko = (await import("../i18n/translations/ko.ts")).default;
  await loadWebLocale("ko");
  setWebLocaleForTest("ko");
  try {
    const { host, transport, changeCommands } = mountThreadColumn({});
    await act(async () => { host.querySelector<HTMLButtonElement>('button[aria-label="' + ko["composerView.buildTooltip"] + '"]')!.click(); await Promise.resolve(); });
    const cmd = changeCommands()[0]!;
    await act(async () => {
      transport.emit({ type: "command_result", reqId: cmd.reqId, ok: false, error: { code: "unavailable", reason: "not_connected", message: "Not connected to the host.", retryable: true } });
      await Promise.resolve();
    });
    expect(host.textContent).toContain(ko["context.offline"]);
    act(() => setWebLocaleForTest("en"));
    expect(host.textContent).toContain("Not connected to the host.");
  } finally {
    act(() => setWebLocaleForTest(null));
  }
});

describe("thread persistence", () => {
  // Composer controls v23: the rail shows Persistent as ∞ in the effort slot; the switch itself is the ∞ circle in the
  // effort popover (and atop the picker's fader).
  const railInfinity = (host: HTMLElement) => host.querySelector<HTMLButtonElement>("button[data-model-effort][data-persistent]");
  const effortPanelToggle = async (host: HTMLElement) => {
    if (!document.querySelector("[data-effort-layer]")) await act(async () => host.querySelector<HTMLButtonElement>("[data-model-effort]")!.click());
    return document.querySelector<HTMLButtonElement>("[data-effort-layer] [data-persistence-toggle]");
  };
  const closeEffort = async (host: HTMLElement) => {
    if (document.querySelector("[data-effort-layer]")) await act(async () => host.querySelector<HTMLButtonElement>("[data-model-effort]")!.click());
  };
  const persistenceLocked = async (host: HTMLElement) => {
    const rail = host.querySelector<HTMLButtonElement>("[data-model-effort]");
    if (!rail || rail.disabled) return true;
    const locked = (await effortPanelToggle(host))?.disabled === true;
    await closeEffort(host);
    return locked;
  };
  const catchUp = (transport: ScriptedTransport, card: ThreadCard) => {
    const sub = transport.sent.find((frame): frame is Extract<ClientFrame, { type: "subscribe_thread" }> => frame.type === "subscribe_thread")!;
    act(() => transport.emit({ type: "thread_caught_up", subId: sub.subId, threadId: card.id, cursor: { epoch: card.epoch, seq: card.appliedSeq } }));
    return sub;
  };
  const persistentCard = (patch: Partial<ThreadCard> = {}) => {
    const card = startedCard(patch);
    card.engine.modelSelection.options = [{ id: "persistenceMode", value: true }];
    return card;
  };
  it("toggles a draft both ways and starts only the opted-in draft with persistence", async () => {
    const { host, transport } = mountThreadColumn({ card: null, persistence: true });
    expect(railInfinity(host)).toBeNull();
    const flip = async () => {
      const toggle = (await effortPanelToggle(host))!;
      await act(async () => toggle.click());
      await closeEffort(host);
    };
    await flip();
    expect(railInfinity(host)).not.toBeNull();
    await flip();
    expect(railInfinity(host)).toBeNull();
    await flip();
    expect(railInfinity(host)).not.toBeNull();
    write("Continue the task");
    await enter(host);
    expect(transport.sent.find((frame) => frame.type === "start_thread")).toMatchObject({
      modelSelection: { options: expect.arrayContaining([{ id: "persistenceMode", value: true }]) },
    });
  });

  it("hides unsupported persistence even when the saved selection predates a catalog downgrade", async () => {
    const { host, transport, renderCard, changeCommands } = mountThreadColumn({});
    expect(railInfinity(host)).toBeNull();
    renderCard(persistentCard());
    catchUp(transport, startedCard());
    expect(railInfinity(host)).toBeNull();
    expect(host.querySelector("[data-persistence-status]")).toBeNull();
    for (const trigger of ["[data-model-effort]", "[data-model-chip-trigger]"]) {
      await act(async () => host.querySelector<HTMLButtonElement>(trigger)!.click());
      expect(document.querySelector("[data-persistence-toggle]")).toBeNull();
    }
    expect(changeCommands()).toEqual([]);
  });

  it("unlocks after a live model update without waiting for another replay cursor", async () => {
    const card = startedCard();
    const { host, transport, renderCard, changeCommands } = mountThreadColumn({ card, persistence: true });
    expect(railInfinity(host)).toBeNull();
    await act(async () => host.querySelector<HTMLButtonElement>("[data-model-effort]")!.click());
    expect(document.querySelector<HTMLButtonElement>("[data-effort-layer] [data-persistence-toggle]")?.disabled).toBe(true);
    const sub = catchUp(transport, card);
    await act(async () => host.querySelector<HTMLButtonElement>("[data-model-chip-trigger]")!.click());
    const panel = document.querySelector<HTMLButtonElement>('[data-persistence-toggle="panel"]')!;
    expect(panel.getAttribute("aria-pressed")).toBe("false");
    expect(document.querySelector('[data-option-row="persistenceMode"]')).toBeNull();
    await act(async () => panel.click());
    const change = changeCommands()[0]!;
    expect(change.modelSelection?.options).toContainEqual({ id: "persistenceMode", value: true });
    await act(async () => {
      transport.emit({ type: "thread_event", subId: sub.subId, threadId: card.id,
        line: { v: 1, seq: 3, at: card.updatedAt, type: "thread.changed", modelSelection: change.modelSelection! } });
      transport.emit({ type: "command_result", reqId: change.reqId, ok: true });
    });
    expect(panel.disabled).toBe(true);
    const next = startedCard({ appliedSeq: 3, cardSeq: 3, engine: { ...card.engine, modelSelection: change.modelSelection! } });
    renderCard(next);
    expect(railInfinity(host)).not.toBeNull();
    expect(panel.disabled).toBe(false);
    expect(panel.getAttribute("aria-pressed")).toBe("true");
    renderCard({ ...next, epoch: "different-epoch" });
    expect(panel.disabled).toBe(true);
  });

  it("keeps goal and stop controls independent and restores pause after a refusal", async () => {
    Range.prototype.getBoundingClientRect ??= () => new DOMRect();
    const card = persistentCard({ status: "running", activeRunId: "run-b" });
    const { host, transport, renderCard } = mountThreadColumn({ card, persistence: true });
    catchUp(transport, card);
    const action = (name: string) => [...host.querySelectorAll<HTMLButtonElement>("[data-persistence-status] button")].find((b) => b.textContent === name);
    await act(async () => action("Pause")!.click());
    const pause = transport.sent.find((frame): frame is Extract<ClientFrame, { type: "persistence_control" }> => frame.type === "persistence_control")!;
    await act(async () => transport.emit({ type: "command_result", reqId: pause.reqId, ok: false,
      error: { code: "permission_denied", reason: "not_allowed", message: "refused", retryable: false } }));
    expect(host.textContent).toContain("refused");
    expect(action("Pause")?.disabled).toBe(false);
    for (const status of ["active", "activating", "future"]) {
      renderCard({ ...card, goal: { objective: "Keep working", status } });
      expect(action("Pause")).toBeUndefined();
      expect(action("Stop")?.disabled).toBe(false);
      // One persistence banner, attached in the composer's banner dock beside Goal, never folded into the stack's peek.
      const banners = host.querySelectorAll("[data-persistence-status]");
      expect(banners).toHaveLength(1);
      expect(banners[0]!.closest("[data-goat2-composer] [data-slot=composer-banner-attachment]")).not.toBeNull();
      expect(banners[0]!.closest("[data-composer-banner-stack-expanded-items]")).toBeNull();
      if (status === "active") expect(host.querySelector("[data-goat2-composer] [data-composer-banner-drawer]")?.textContent).toContain("Keep working");
      expect(banners[0]!.querySelector("[role=status]")?.textContent).toBe("Persistence mode · Use the goal controls");
    }
    renderCard({ ...card, fenced: { at: card.updatedAt, reason: "log_write_failed" } });
    expect(action("Pause")).toBeUndefined();
    expect(await persistenceLocked(host)).toBe(true);
    renderCard(card);
    await act(async () => action("Stop")!.click());
    expect(transport.sent.filter((frame) => frame.type === "stop_thread")).toMatchObject([{ threadId: card.id }]);
    expect(transport.sent.filter((frame) => frame.type === "goal_control")).toEqual([]);
    expect(transport.sent.filter((frame) => frame.type === "persistence_control")).toHaveLength(1);
  });

  it("allows retry on missing confirmation without inventing a paused state", async () => {
    const card = persistentCard({ status: "running", activeRunId: "run-timeout" });
    const { host, transport } = mountThreadColumn({ card, persistence: true });
    catchUp(transport, card);
    vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout"] });
    try {
      const pause = host.querySelector<HTMLButtonElement>("[data-persistence-status] button")!;
      expect(pause.textContent).toBe("Pause");
      await act(async () => pause.click());
      const command = transport.sent.find((frame): frame is Extract<ClientFrame, { type: "persistence_control" }> => frame.type === "persistence_control")!;
      await act(async () => transport.emit({ type: "command_result", reqId: command.reqId, ok: true }));
      expect(pause.disabled).toBe(true);
      await act(async () => { await vi.advanceTimersByTimeAsync(15_001); });
      expect(pause.disabled).toBe(false);
      expect(host.querySelector("[data-persistence-status] [role=alert]")).not.toBeNull();
      expect(host.querySelector("[data-persistence-status]")?.textContent).not.toContain("Resume");
      await act(async () => pause.click());
      expect(transport.sent.filter((frame) => frame.type === "persistence_control")).toHaveLength(2);
    } finally {
      vi.useRealTimers();
    }
  });

  it("keeps one persistence banner while queued messages come and go (#7974)", async () => {
    const errors = vi.spyOn(console, "error");
    const card = persistentCard({ status: "running", activeRunId: "run-q" });
    const { host, transport } = mountThreadColumn({ card, persistence: true });
    const sub = catchUp(transport, card);
    const emit = (seq: number, event: object) => act(() => transport.emit({ type: "thread_event", subId: sub.subId, threadId: card.id, line: { v: 1, seq, at: card.updatedAt, ...event } as never }));
    const counts = () => ["[data-persistence-status]", "[data-composer-queued-messages]"].map((banner) => host.querySelectorAll(banner).length);
    for (let i = 0; i < 12; i++) {
      emit(3 + i * 2, { type: "input.accepted", inputId: `q-${i}`, from: { kind: "user" }, mode: "followup", text: "Next", clientRequestId: `c-${i}` });
      expect.soft(counts()).toEqual([1, 1]);
      emit(4 + i * 2, { type: "input.changed", inputId: `q-${i}`, cancelled: true });
      expect.soft(counts()).toEqual([1, 0]);
    }
    expect(errors.mock.calls.filter(([message]) => String(message).includes("same key"))).toEqual([]);
    errors.mockRestore();
  });

  it("binds pause to the live run, blocks reentry and waits for a confirmed pause to resume", async () => {
    const card = persistentCard({ status: "running", activeRunId: "run-a" });
    const { host, transport, renderCard, changeCommands } = mountThreadColumn({ card, persistence: true });
    catchUp(transport, card);
    const action = (name: string) => [...host.querySelectorAll<HTMLButtonElement>("[data-persistence-status] button")].find((b) => b.textContent === name);
    expect(railInfinity(host)).not.toBeNull();
    expect(await persistenceLocked(host)).toBe(true);
    expect(changeCommands()).toEqual([]);
    expect(action("Stop")?.disabled).toBe(false);
    expect(action("Pause")?.disabled).toBe(false);
    await act(async () => { action("Pause")!.click(); action("Pause")!.click(); });
    const controls = () => transport.sent.filter((f): f is Extract<ClientFrame, { type: "persistence_control" }> => f.type === "persistence_control");
    expect(controls()).toMatchObject([{ threadId: card.id, action: "pause", expectedRunId: "run-a" }]);
    expect(action("Resume")).toBeUndefined();
    expect(action("Stop")?.disabled).toBe(false);
    const pause = controls()[0]!;
    await act(async () => transport.emit({ type: "command_result", reqId: pause.reqId, ok: true }));
    expect(action("Pause")?.disabled).toBe(true);
    renderCard(persistentCard({ latestRunOutcome: "interrupted" }));
    expect(action("Resume")).toBeUndefined();
    const paused = persistentCard({ persistencePausedRunId: "run-a", latestRunOutcome: "interrupted" });
    renderCard({ ...paused, engineRef: null });
    expect(action("Resume")?.disabled).toBe(true);
    renderCard({ ...paused, handoffPending: { contextHandoffId: "move" } });
    expect(action("Resume")?.disabled).toBe(true);
    renderCard({ ...paused, openAsks: 1 });
    expect(action("Resume")?.disabled).toBe(true);
    renderCard(paused);
    expect(action("Resume")?.disabled).toBe(false);
    await act(async () => action("Resume")!.click());
    expect(controls()).toMatchObject([{ action: "pause" }, { threadId: card.id, action: "resume", expectedRunId: "run-a" }]);
  });
});

it("keeps the draft and file picker scope on the machine that owns a colliding thread id", () => {
  const card = startedCard({ id: "collision" });
  const { host, renderCard } = mountThreadColumn({ card });
  const draft = () => host.querySelector('[data-testid="composer-editor"]')?.textContent;
  write("local only");
  expect(draft()).toContain("local only");
  renderCard({ ...card, machine: { nodeId: "other", name: "Other" } });
  expect(draft()).not.toContain("local only");
  write("remote only");
  renderCard(card);
  expect(draft()).toContain("local only");
});

it("never shows the prior endpoint's same-id draft when ownership changes", () => {
  const card = startedCard({ id: "two-owners" });
  mountThreadColumn({ card, storageScope: "owner-a" });
  write("Draft from A");
  cleanup?.();
  const { host } = mountThreadColumn({ card, storageScope: "owner-b" });
  expect(host.querySelector('[data-testid="composer-editor"]')?.textContent).not.toContain("Draft from A");
});

it("Cmd+J waits for the default and remembers this machine only on a confirmed new thread", async () => {
  const { transport, host } = mountThreadColumn({ card: null });
  selectCodexModel(host);
  const settings = transport.sent.find(frame => frame.type === "subscribe_settings")!;
  const key = "goat2:last-execution-machine:v1";
  localStorage.setItem(key, "prior");
  act(() => transport.emit({ type: "settings", subId: settings.subId, settings: { ...DEFAULT_HOST_SETTINGS, defaultExecutionMachine: "missing" } }));
  expect(await newChatStarter()!()).toBeNull();
  expect(transport.sent.some(frame => frame.type === "start_thread")).toBe(false);
  act(() => Array.from(host.querySelectorAll("button")).find(button => button.textContent === "Use this machine")!.click());
  await act(async () => {
    const result = newChatStarter()!();
    const start = transport.sent.find(frame => frame.type === "start_thread")!;
    expect(start.machine).toBeUndefined();
    expect(localStorage.getItem(key)).toBe("prior");
    transport.emit({ type: "command_result", reqId: start.reqId, ok: true, value: { threadId: "chat-for-terminal" } });
    expect(await result).toBe("chat-for-terminal");
  });
  expect(localStorage.getItem(key)).toBeNull();
});

describe("a new thread with a quote in its draft", () => {
  it("starts with the quote above the words and leaves none behind", async () => {
    const { host, transport } = mountThreadColumn({ card: null });
    const key = composerDraftKeyForThread(null);
    act(() => setComposerDraftQuote(key, { excerpt: "Fixed the login.", messageId: "m-1" }));
    write("Fix this too");
    await enter(host);
    const start = transport.sent.find((frame) => frame.type === "start_thread");
    if (start?.type !== "start_thread") throw new Error("nothing started");
    expect(start.text).toBe("> Fixed the login.\n\nFix this too");
    await act(async () => {
      transport.emit({ type: "command_result", reqId: start.reqId, ok: true, value: { threadId: "t-started" } } as unknown as HostFrame);
      await Promise.resolve();
    });
    expect(getComposerDraft(key).text).toBe("");
    expect(getComposerDraft(key).quotedMessage).toBeUndefined();
  });
});
