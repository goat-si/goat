// @vitest-environment jsdom
// The resets and one-shot opens ModelChip settles during render: a new model-change queue drops the old pick, its error
// and its late answers; a deferred provider switch is dropped once the selection shows that provider or the chip turns
// off; each new openRequestNonce opens the picker once.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { beforeAll, afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ModelPicker as DeferredModelPicker } from "./deferredModelPicker.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import type { HostClient } from "../host/client.ts";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { ProvidersProvider } from "./context.tsx";
import { __resetFavoritesCacheForTests } from "./favorites.ts";
import type { HostProviderPort } from "./hostProviderPort.ts";
import { ModelChip, useBotModelChange, type Selection } from "./ModelChip.tsx";
import { refusedSwitch, setRefusedSwitch } from "../workspace-transfer/workspaceRefusal.ts";
import type { ServerProviderEntry } from "./wire.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
let host: HTMLDivElement | null = null;
const origScrollIntoView = HTMLElement.prototype.scrollIntoView;

function mount(): Root {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  return root;
}

function makePort(entries: ServerProviderEntry[]): HostProviderPort {
  return {
    subscribe: (listener: (list: ReadonlyArray<ServerProviderEntry>) => void) => {
      listener(entries);
      return () => {};
    },
    onRefused: () => () => {},
    watchState: () => () => {},
    call: vi.fn().mockResolvedValue(undefined) as unknown as HostProviderPort["call"],
  } as unknown as HostProviderPort;
}

/** Demo providers with Claude signed in and every provider able to switch through a handoff. */
function handoffEntries(): ServerProviderEntry[] {
  return demoProviderEntries("2026-11-30T11:55:00.000Z").map((entry) => {
    const { message: _drop, ...probe } = entry.probe;
    return {
      ...entry,
      capabilities: { ...entry.capabilities, sessions: { ...entry.capabilities.sessions, supportsProviderSwitchingViaHandoff: true } },
      ...(entry.instanceId === "claudeAgent" ? { probe: { ...probe, status: "ready" as const, auth: { status: "authenticated" as const } } } : {}),
    };
  });
}

beforeEach(() => {
  document.body.innerHTML = "";
  localStorage.removeItem("goat2.favoriteModels");
  __resetFavoritesCacheForTests();
  HTMLElement.prototype.scrollIntoView = vi.fn();
  setWebLocaleForTest("en");
});

afterEach(() => {
  const mounted = root;
  if (mounted) act(() => mounted.unmount());
  root = null;
  host?.remove();
  host = null;
  setWebLocaleForTest(null);
  HTMLElement.prototype.scrollIntoView = origScrollIntoView;
  vi.restoreAllMocks();
});

beforeAll(() => DeferredModelPicker.preload()); // The picker panel is its own chunk: loaded first, as the idle preload does.
describe("useQueuedModelChange across queues", () => {
  it("drops the pick and error of the previous queue, and answers that arrive for it, also after switching back", async () => {
    const resolvers: Array<(value: { ok: boolean; error?: { message: string } }) => void> = [];
    const client = {
      command: vi.fn(() => new Promise<{ ok: boolean; error?: { message: string } }>((resolve) => { resolvers.push(resolve); })),
      getSnapshot: () => ({ state: { cards: {}, bots: {} }, connection: "open" }),
      subscribe: () => () => {},
      setDocumentHidden: vi.fn(),
    } as unknown as HostClient;
    let latest: ReturnType<typeof useBotModelChange> | null = null;
    function Probe({ threadId }: { threadId: string }) {
      latest = useBotModelChange("main", threadId, current);
      return null;
    }
    const current: Selection = { instanceId: "codex", model: "gpt-6.1-sol" };
    const claude: Selection = { instanceId: "claudeAgent", model: "claude-opus-5-5" };
    const show = (threadId: string) =>
      act(() => {
        root!.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><Probe threadId={threadId} /></HostProvider>);
      });
    mount();

    show("t-a");
    act(() => { latest!.change?.(claude); });
    expect(latest!.selection).toEqual(claude);
    await act(async () => { await Promise.resolve(); });
    expect(resolvers).toHaveLength(1);

    // Another thread: its chip shows its own model, not the pick still waiting on thread A.
    show("t-b");
    expect(latest!.selection).toEqual(current);
    expect(latest!.error).toBeNull();

    // Back on thread A before the host answers: the earlier pick was dropped with the switch, and its refusal stays quiet.
    show("t-a");
    expect(latest!.selection).toEqual(current);
    await act(async () => {
      resolvers[0]!({ ok: false, error: { message: "Provider is disabled." } });
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(latest!.error).toBeNull();
    expect(latest!.selection).toEqual(current);

    // A pick on this queue still shows and still reports its own refusal.
    act(() => { latest!.change?.(claude); });
    expect(latest!.selection).toEqual(claude);
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
    await act(async () => {
      resolvers.at(-1)!({ ok: false, error: { message: "Still disabled." } });
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(latest!.error).toBe("Still disabled.");
    expect(latest!.selection).toEqual(current);
    act(() => { latest!.change?.({ ...claude, instanceId: "claude-work" }); });
    await act(async () => { await Promise.resolve(); });
    await act(async () => {
      resolvers.at(-1)!({ ok: false, error: { message: "This chat holds Google Workspace data (Gmail), and Work Claude needs your permission to receive it. Allow it, then try again." } });
    });
    const target = refusedSwitch("t-a")?.refusal.instanceId;
    setRefusedSwitch("t-a", null);
    expect(target).toBe("claude-work");
  });
});

describe("ModelChip render-time settling", () => {
  const entries = handoffEntries();
  const locked = { driver: "codex", acpAgentId: null, handoff: true } as const;

  it("drops a deferred provider switch once the selection already shows that provider, so the turn's end applies nothing", () => {
    const onChange = vi.fn();
    const renderChip = (selection: Selection, turnActive: boolean) =>
      act(() => {
        root!.render(
          <ProvidersProvider port={makePort(entries)}>
            <ModelChip selection={selection} onChange={onChange} label="Thread" locked={locked} switchingStopsTurn={turnActive} scopeKey="thread-1" />
          </ProvidersProvider>,
        );
      });
    mount();
    renderChip({ instanceId: "codex", model: "gpt-6.1-sol" }, true);
    act(() => { host!.querySelector<HTMLButtonElement>('button[aria-haspopup="dialog"]')!.click(); });
    act(() => { document.querySelector<HTMLButtonElement>('button[aria-label="Claude"]')?.click(); });
    const opus = [...document.querySelectorAll<HTMLButtonElement>("button[data-model-row]")].find((b) => b.textContent?.includes("Claude Opus 5.5"));
    act(() => { opus!.click(); });
    expect(host!.querySelector("[data-deferred-switch]")).not.toBeNull();

    // The thread moved to Claude some other way while the turn ran: the strip goes in the same render.
    renderChip({ instanceId: "claudeAgent", model: "claude-opus-5-5" }, true);
    expect(host!.querySelector("[data-deferred-switch]")).toBeNull();
    renderChip({ instanceId: "claudeAgent", model: "claude-opus-5-5" }, false);
    expect(onChange).not.toHaveBeenCalled();
  });

  it("opens the picker once per new openRequestNonce, never for the first one or while the chip is off", () => {
    const renderChip = (nonce: number, disabled = false) =>
      act(() => {
        root!.render(
          <ProvidersProvider port={makePort(entries)}>
            <ModelChip selection={{ instanceId: "codex", model: "gpt-6.1-sol" }} onChange={vi.fn()} label="Thread" disabled={disabled} openRequestNonce={nonce} />
          </ProvidersProvider>,
        );
      });
    const trigger = () => host!.querySelector<HTMLButtonElement>('button[aria-haspopup="dialog"]')!;
    mount();
    renderChip(3);
    expect(trigger().getAttribute("aria-expanded")).toBe("false");

    renderChip(4);
    expect(trigger().getAttribute("aria-expanded")).toBe("true");

    // Closed by the person: a re-render with the same nonce does not open it again.
    act(() => { document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })); });
    expect(trigger().getAttribute("aria-expanded")).toBe("false");
    renderChip(4);
    expect(trigger().getAttribute("aria-expanded")).toBe("false");

    // A request while the chip is off is used up, not kept for later.
    renderChip(5, true);
    renderChip(5);
    expect(trigger().getAttribute("aria-expanded")).toBe("false");
  });
});
