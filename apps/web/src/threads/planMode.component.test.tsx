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
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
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
import { selectCodexModel } from "./testSelectModel.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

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
      capabilities: {
        ...entry.capabilities,
        sessions: {
          ...entry.capabilities.sessions,
          supportsProviderSwitchingViaHandoff: true,
        },
      },
      ...(entry.instanceId === "claudeAgent"
        ? {
            probe: {
              ...probeRest,
              status: "ready" as const,
              auth: { status: "authenticated" as const },
            },
          }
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

function mountThreadColumn(opts: { storageScope?: string; providerHandoff?: true; card?: ThreadCard | null; supported?: boolean }) {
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
        <HostProvider
          value={{
            client,
            desktop: false,
            build: null,
            now: () => new Date("2026-12-01T00:01:00Z"),
          }}
        >
          <ProvidersProvider port={port}>
            <ThreadColumn key={currentCard?.id ?? "new"} card={currentCard} onStarted={vi.fn()} />
          </ProvidersProvider>
        </HostProvider>,
      );
    });
  };

  renderCard(currentCard);

  const cardsSub = transport.sent.find((f): f is Extract<ClientFrame, { type: "subscribe_cards" }> => f.type === "subscribe_cards");
  if (!cardsSub) throw new Error("Expected subscribe_cards frame");
  act(() => transport.emit({ type: "cards_caught_up", subId: cardsSub.subId, cursor: { epoch: "e1", cardSeq: 0 } }));

  const providersSub = transport.sent.find(
    (f): f is Extract<ClientFrame, { type: "subscribe_providers" }> => f.type === "subscribe_providers",
  );
  if (!providersSub) throw new Error("Expected subscribe_providers frame");

  act(() => {
    transport.emit({
      type: "providers",
      subId: providersSub.subId,
      providers: handoffEntries().map((p) => p.instanceId === "codex" ? { ...p, showInteractionModeToggle: opts.supported ?? true, planMode: { supported: opts.supported ?? true } } : p),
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
      client.retryThreadView(threadKey(remote.id, machine));
      await Promise.resolve();
    });
    const sub = transport.sent.find((frame) => frame.type === "subscribe_thread" && frame.machine?.nodeId === machine.nodeId);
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
      client.retryThreadView(threadKey(remote.id, machine));
      await Promise.resolve();
    });
    const statusSub = transport.sent.find((frame) => frame.type === "subscribe_host_status");
    if (!statusSub || statusSub.type !== "subscribe_host_status") throw new Error("missing host status subscription");
    const sub = transport.sent.find((frame) => frame.type === "subscribe_thread" && frame.machine?.nodeId === machine.nodeId);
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
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 100)); });
    const option = Array.from(document.querySelectorAll<HTMLElement>('[role="option"]')).find((e) => e.textContent?.includes(`/${mode}`));
    expect(option).toBeTruthy();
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
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 100)); });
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
    await act(async () => { modeButton(host)!.click(); await Promise.resolve(); });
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
