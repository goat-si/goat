// @vitest-environment jsdom
import { act, type ComponentProps } from "react";
import { createRoot } from "react-dom/client";
import { beforeAll, afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ModelPicker as DeferredModelPicker } from "../providers/deferredModelPicker.ts";
import { setInputValue } from "./__tests__/botChatFixtures.tsx";
import { NewBotDialog } from "./NewBot.tsx";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import koCatalog from "../i18n/translations/ko.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import type { HostClient } from "../host/client.ts";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { ProvidersProvider } from "../providers/context.tsx";
import type { HostProviderPort } from "../providers/hostProviderPort.ts";
import { noModelReason } from "../providers/ModelChip.tsx";
import { setProvidersOpener, type ProvidersTarget } from "../providers/navigation.ts";
import type { ServerProviderEntry } from "../providers/wire.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
const origScrollIntoView = HTMLElement.prototype.scrollIntoView;
const origMatchMedia = window.matchMedia;
const origRO = globalThis.ResizeObserver;

type DialogProps = ComponentProps<typeof NewBotDialog>;

function renderDialog(client: HostClient, port: HostProviderPort, props: Partial<DialogProps> = {}, now = () => new Date()) {
  const { onClose = vi.fn(), onCreated = vi.fn(), ...rest } = props;
  const node = (
    <HostProvider value={{ client, now, desktop: false, build: null }}>
      <ProvidersProvider port={port}>
        <NewBotDialog onClose={onClose} onCreated={onCreated} {...rest} />
      </ProvidersProvider>
    </HostProvider>
  );
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(node));
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

function openMoreOptions(host: HTMLElement) {
  const toggle = host.querySelector<HTMLButtonElement>("button[data-new-bot-more]");
  expect(toggle).not.toBeNull();
  if (toggle?.getAttribute("aria-expanded") !== "true") act(() => toggle?.click());
}

const nameInput = (host: HTMLElement) => host.querySelector<HTMLInputElement>('input[aria-label="Name"]')!;

function mountDialog(options: {
  entries?: readonly ServerProviderEntry[] | null;
  initial?: DialogProps["initial"];
  now?: () => Date;
} = {}) {
  const { entries = multiProviderEntries(), initial, now } = options;
  const { port, push } = makePort(entries);
  const { client, command } = makeClient();
  const onClose = vi.fn();
  const onCreated = vi.fn();
  const host = renderDialog(client, port, { onClose, onCreated, initial }, now);
  return { host, command, push, onClose, onCreated };
}

async function submit(button: HTMLElement) {
  await act(async () => {
    button.click();
    await Promise.resolve();
  });
}

function multiProviderEntries(): ServerProviderEntry[] {
  const base = demoProviderEntries("2026-12-01T10:00:00.000Z");
  return base.map((entry) => {
    if (entry.instanceId === "claudeAgent") {
      const { message: _msg, ...probe } = entry.probe;
      return {
        ...entry,
        enabled: true,
        probe: {
          ...probe,
          status: "ready" as const,
          auth: { status: "authenticated" as const, label: "Claude Pro" },
        },
      };
    }
    if (entry.instanceId === "grok") {
      return { ...entry, enabled: true };
    }
    if (entry.instanceId === "antigravity") {
      const { message: _msg, ...probe } = entry.probe;
      return {
        ...entry,
        enabled: true,
        probe: {
          ...probe,
          status: "ready" as const,
          auth: { status: "authenticated" as const, label: "Google" },
          models: [
            { slug: "gemini-3.5-pro", name: "Gemini 3.5 Pro", isCustom: false, isDefault: true, capabilities: null },
          ],
        },
      };
    }
    return entry;
  });
}

function makePort(initialEntries: ReadonlyArray<ServerProviderEntry> | null) {
  let current = initialEntries;
  const listeners = new Set<(list: ReadonlyArray<ServerProviderEntry>) => void>();
  const port = {
    subscribe: (listener: (list: ReadonlyArray<ServerProviderEntry>) => void) => {
      listeners.add(listener);
      if (current !== null) listener(current);
      return () => {
        listeners.delete(listener);
      };
    },
    onRefused: () => () => {},
    watchState: () => () => {},
    call: vi.fn().mockResolvedValue(undefined),
  } as unknown as HostProviderPort;
  const push = (next: ReadonlyArray<ServerProviderEntry>) => {
    current = next;
    for (const l of listeners) l(next);
  };
  return { port, push };
}

function makeClient(commandImpl = vi.fn().mockResolvedValue({ ok: true, value: { botId: "bot-new" } })) {
  return {
    client: {
      command: commandImpl,
      watchSettings(cb: (value: unknown) => void) { cb({ defaultExecutionMachine: "last" }); return () => {}; },
      watchFleet(cb: (value: unknown) => void) { cb({ snapshot: { machines: [] } }); return () => {}; },
      clientSettingsCommand: vi.fn().mockResolvedValue({ ok: true, value: {} }),
      getSnapshot: () => ({ state: { cards: {}, bots: {} }, connection: "open" }),
      subscribe: () => () => {},
      setDocumentHidden: vi.fn(),
    } as unknown as HostClient,
    command: commandImpl,
  };
}

beforeEach(() => {
  document.body.innerHTML = "";
  HTMLElement.prototype.scrollIntoView = vi.fn();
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
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    } as unknown as typeof ResizeObserver;
  }
});

afterEach(() => {
  localStorage.removeItem("goat2:last-execution-machine:v1");
  cleanup?.();
  cleanup = null;
  setWebLocaleForTest(null);
  HTMLElement.prototype.scrollIntoView = origScrollIntoView;
  window.matchMedia = origMatchMedia;
  globalThis.ResizeObserver = origRO;
  vi.restoreAllMocks();
});

beforeAll(() => DeferredModelPicker.preload()); // The picker panel is its own chunk: loaded first, as the idle preload does.
describe("NewBotDialog multi-provider model picker", () => {
  it("exposes the animated face presets, AI avatar generation, and image upload tabs", () => {
    const { host } = mountDialog();

    expect(host.querySelector('[data-goat2-hidden-control="bot-photo"]')).toBeNull();
    expect(host.querySelector('button[data-face-tab="face"]')).not.toBeNull();
    expect(host.querySelector('button[data-face-tab="generate"]')).not.toBeNull();
    expect(host.querySelector('button[data-face-tab="upload"]')).not.toBeNull();
    expect(host.querySelector('button[data-shape="cat"]')).not.toBeNull();
  });

  it("leaves the model empty when providerEntries arrives after mount", () => {
    const entries = multiProviderEntries().map((e) =>
      e.instanceId === "codex"
        ? {
            ...e,
            probe: {
              ...e.probe,
              models: [
                { slug: "gpt-6.2-astra", name: "GPT-6.2 Astra", isCustom: false, isDefault: true, capabilities: null },
              ],
            },
          }
        : e,
    );
    const { host, push } = mountDialog({ entries: null });

    openMoreOptions(host);

    const trigger = host.querySelector<HTMLButtonElement>('button[aria-haspopup="dialog"]');
    expect(trigger).not.toBeNull();
    expect(trigger?.getAttribute("aria-label")).toBe("New bot model: Choose a model");

    // Catalog arrival alone is not a model choice.
    act(() => {
      push(entries);
    });
    expect(trigger?.getAttribute("aria-label")).toBe("New bot model: Choose a model");
    expect(trigger?.textContent).toContain("Choose a model");
  });

  it("allows picking any enabled non-Codex provider/model (Claude, Antigravity, Grok) and submits it in create_bot", async () => {
    const { host, command, onCreated } = mountDialog();

    act(() => setInputValue(nameInput(host), "Research"));

    openMoreOptions(host);

    const trigger = host.querySelector<HTMLButtonElement>('button[aria-haspopup="dialog"]')!;
    act(() => trigger.click());

    // All enabled providers are unlocked (no data-locked-out attributes on the rail).
    expect(document.querySelector("[data-locked-out]")).toBeNull();

    const pickModel = (provider: string, model: string) => {
      const rail = document.querySelector<HTMLButtonElement>(`button[aria-label="${provider}"]`);
      expect(rail).not.toBeNull();
      act(() => rail!.click());
      const row = [...document.querySelectorAll<HTMLButtonElement>("button[data-model-row]")].find((b) => b.textContent?.includes(model));
      expect(row).toBeInstanceOf(HTMLButtonElement);
      act(() => row!.click());
    };
    pickModel("Claude", "Claude Opus 5.5");
    expect(trigger.getAttribute("aria-label")).toBe("Research model: claude-opus-5-5");
    pickModel("Antigravity", "Gemini 3.5 Pro");
    expect(trigger.getAttribute("aria-label")).toBe("Research model: gemini-3.5-pro");
    pickModel("Grok", "Grok Code");
    expect(trigger.getAttribute("aria-label")).toBe("Research model: grok-code");

    // Submit create_bot with the chosen Grok selection.
    const createBtn = host.querySelector<HTMLElement>('[aria-label="Create bot"]')!;
    await submit(createBtn);

    expect(command).toHaveBeenCalledWith(
      expect.objectContaining({
        type: "create_bot",
        name: "Research",
        modelSelection: { instanceId: "grok", model: "grok-code" },
      }),
    );
    expect(onCreated).toHaveBeenCalledWith("bot-new");
  });

  it("closes only the model picker on Escape before closing NewBotDialog", () => {
    const { host, onClose } = mountDialog();

    openMoreOptions(host);

    const trigger = host.querySelector<HTMLButtonElement>('button[aria-haspopup="dialog"]')!;
    act(() => trigger.click());
    expect(document.querySelector("[data-model-chip-popup]")).not.toBeNull();

    const escape = () => act(() => {
      trigger.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    // First Escape closes the popup only.
    escape();
    expect(document.querySelector("[data-model-chip-popup]")).toBeNull();
    expect(onClose).not.toHaveBeenCalled();

    // Second Escape closes the dialog.
    escape();
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("still enforces name validation and startable provider checks", async () => {
    const disabledEntries = multiProviderEntries().map((e) => ({ ...e, enabled: false }));
    const { host, command } = mountDialog({ entries: disabledEntries });

    const createBtn = host.querySelector<HTMLElement>('[aria-label="Create bot"]')!;

    // Empty name is refused before provider check.
    await submit(createBtn);
    expect(host.querySelector('[role="alert"]')?.textContent).toBe("Give the bot a name.");
    expect(command).not.toHaveBeenCalled();

    // Valid name with no enabled providers is refused with noModelReason.
    act(() => setInputValue(nameInput(host), "Reviewer"));
    await submit(createBtn);
    expect(host.querySelector('[role="alert"]')?.textContent).toBe(noModelReason);
    expect(command).not.toHaveBeenCalled();
  });
});

describe("NewBotDialog leaving for Settings > Providers", () => {
  it("closes, opens this machine's Providers and keeps what was typed for the next New bot", async () => {
    const opened: ProvidersTarget[] = [];
    setProvidersOpener((target) => opened.push(target));
    const signedOut = multiProviderEntries().map((e) => (e.instanceId === "claudeAgent" ? { ...e, probe: { ...e.probe, auth: { status: "unauthenticated" as const } } } : e));
    const { port } = makePort(signedOut);
    const { client } = makeClient();
    const onClose = vi.fn();
    const dialog = () => renderDialog(client, port, { onClose });
    const host = dialog();
    act(() => setInputValue(nameInput(host), "Triage"));
    openMoreOptions(host);
    act(() => host.querySelector<HTMLButtonElement>("[data-model-chip-trigger]")!.click());
    act(() => document.querySelector<HTMLButtonElement>('[data-rail-provider="claudeAgent"]')!.click());
    await act(async () => { document.querySelector<HTMLButtonElement>("[data-needs-you-action]")!.click(); await Promise.resolve(); });
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(opened).toEqual([{ instanceId: "claudeAgent", scopeMachine: null }]);
    cleanup?.();
    expect(nameInput(dialog()).value).toBe("Triage");
    setProvidersOpener(null);
  });
});

describe("NewBotDialog closed by accident", () => {
  it("keeps the name over Escape and a click outside, for this host alone, and drops it on Cancel", () => {
    const { port } = makePort(multiProviderEntries());
    const { client } = makeClient();
    const dialog = (on = client) => {
      cleanup?.();
      return renderDialog(on, port, { onClose: () => cleanup?.() });
    };
    let host = dialog();
    act(() => setInputValue(nameInput(host), "Release notes"));
    act(() => { nameInput(host).dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })); });
    host = dialog();
    expect(nameInput(host).value).toBe("Release notes");
    act(() => host.querySelector<HTMLElement>("[data-backdrop]")!.click());
    expect(nameInput(dialog(makeClient().client)).value).toBe("");
    host = dialog();
    expect(nameInput(host).value).toBe("Release notes");
    act(() => host.querySelector<HTMLElement>('[role="button"][aria-label="Cancel"]')!.click());
    expect(nameInput(dialog()).value).toBe("");
  });
});

it("keeps what was typed for the next bot while the first one is still being created", async () => {
  const { port } = makePort(multiProviderEntries());
  let done = (_result: unknown) => {};
  const { client } = makeClient(vi.fn(() => new Promise((resolve) => { done = resolve; })) as never);
  const dialog = () => {
    cleanup?.();
    return renderDialog(client, port, {
      onClose: () => {},
      initial: { modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" } },
    });
  };
  let host = dialog();
  act(() => setInputValue(nameInput(host), "First"));
  await act(async () => host.querySelector<HTMLElement>('[role="button"][aria-label="Create bot"]')!.click());
  host = dialog();
  act(() => setInputValue(nameInput(host), "Second"));
  await act(async () => done({ ok: true, value: { botId: "bot-1" } }));
  host = dialog();
  expect(nameInput(host).value).toBe("Second");
});

describe("NewBotDialog one-step creation (S2e)", () => {
  it("shows name and face up front and folds Purpose and Model under More options with defaults filled in", async () => {
    const { host, command, onCreated } = mountDialog({ initial: { modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" } } });

    expect(host.querySelector('input[aria-label="Name"]')).not.toBeNull();
    expect(host.querySelector("[data-shape]")).not.toBeNull();
    expect(host.querySelector('[aria-label="Shuffle"]')).not.toBeNull();
    const more = host.querySelector<HTMLButtonElement>("button[data-new-bot-more]")!;
    expect(more.getAttribute("aria-expanded")).toBe("false");
    expect(more.textContent).toContain("More options");
    expect(more.textContent).toContain("GPT-6.1 Sol");
    expect(host.querySelector('textarea[aria-label="What it does"]')).toBeNull();
    expect(host.querySelector('button[aria-haspopup="dialog"]')).toBeNull();

    act(() => setInputValue(nameInput(host), "Scout"));
    await submit(host.querySelector<HTMLElement>('[aria-label="Create bot"]')!);
    expect(command).toHaveBeenCalledWith(expect.objectContaining({
      type: "create_bot",
      name: "Scout",
      purpose: "",
      face: expect.objectContaining({ goat: false }),
      modelSelection: expect.objectContaining({ instanceId: "codex", model: "gpt-6.1-sol" }),
    }));
    expect(onCreated).toHaveBeenCalledWith("bot-new");

    act(() => more.click());
    expect(more.getAttribute("aria-expanded")).toBe("true");
    expect(host.querySelector('textarea[aria-label="What it does"]')).not.toBeNull();
    expect(host.querySelector('button[aria-haspopup="dialog"]')).not.toBeNull();
  });

  it("does not close on Escape while an IME composition is active", () => {
    const { host, onClose } = mountDialog();
    const name = nameInput(host);
    act(() => {
      name.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true, isComposing: true }));
    });
    expect(onClose).not.toHaveBeenCalled();
  });

  it("renders NewBotDialog labels, placeholders, and validation errors in Korean", async () => {
    await loadWebLocale("ko");
    setWebLocaleForTest("ko");
    const { host } = mountDialog();

    const dialog = host.querySelector('[role="dialog"]');
    expect(dialog?.getAttribute("aria-label")).toBe(koCatalog["nav.newBot"]);
    expect(host.textContent).toContain(koCatalog["settings.bot.identity.shuffle"]);
    expect(host.textContent).toContain(koCatalog["newBot.moreOptions"]);
    expect(host.textContent).toContain(koCatalog["newBot.create"]);

    const createBtn = host.querySelector<HTMLElement>(`[aria-label="${koCatalog["newBot.create"]}"]`)!;
    act(() => createBtn.click());
    expect(host.querySelector('[role="alert"]')?.textContent).toBe(koCatalog["settings.bot.identity.nameMissing"]);
  });

  it("highlights the matching swatch and draws the hex fill when initial face color is a hex string", () => {
    const { host } = mountDialog({
      initial: { face: { shape: "round", color: "#e9782f", goat: false } },
      now: () => new Date("2026-12-01T10:00:00Z"),
    });
    expect(host.querySelector<HTMLElement>('[data-color="ember"]')?.getAttribute("aria-pressed")).toBe("true");
    expect(host.querySelector<HTMLElement>('[data-color="goat"]')?.getAttribute("aria-pressed")).toBe("false");
    expect(host.querySelector<SVGPathElement>('[data-part="body"]')?.getAttribute("fill")).toBe("#E9782F");
  });
});

it("blocks unresolved defaults, uses the remote catalog with no local providers, and remembers only a successful create", async () => {
  const { client, command } = makeClient(vi.fn().mockResolvedValue({ ok: true, value: { botId: "bot-new", threadId: "pilot-chat" } }));
  const studio = { nodeId: "studio", name: "Studio" };
  const mini = { nodeId: "mini", name: "Mini" };
  let settings!: (value: { defaultExecutionMachine: string }) => void;
  const watchMachineProviders = vi.fn((machine, emit) => {
    emit(multiProviderEntries().filter(e => e.instanceId === (machine.nodeId === studio.nodeId ? "codex" : "antigravity")));
    return () => {};
  });
  Object.assign(client, {
    watchSettings(cb: typeof settings) { settings = cb; return () => {}; },
    watchFleet(cb: (value: unknown) => void) {
      cb({ snapshot: { machines: [studio, mini].map(machine => ({ status: { machine, state: "online", path: "direct" } })) } });
      return () => {};
    },
    watchHostCapability(_field: string, emit: (value: boolean) => void) { emit(true); return () => {}; },
    watchMachineProviders,
    onMachineProvidersRefused: () => () => {},
    watchMachineProviderState: () => () => {},
  });
  const onCreated = vi.fn();
  const { port } = makePort([]);
  const key = "goat2:last-execution-machine:v1";
  localStorage.removeItem(key);
  const host = renderDialog(client, port, {
    onCreated,
    initial: { name: "Pilot", modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" } },
  });
  const create = () => host.querySelector<HTMLElement>('[aria-label="Create bot"]')!.click();
  await act(async () => create());
  expect(command).not.toHaveBeenCalled();
  await act(async () => settings({ defaultExecutionMachine: "removed" }));
  expect(host.textContent).toContain("removed is no longer in your fleet.");
  await act(async () => create());
  expect(command).not.toHaveBeenCalled();
  await act(async () => settings({ defaultExecutionMachine: "studio" }));
  const select = host.querySelector<HTMLSelectElement>('select[aria-label="Runs on"]')!;
  expect(select.value).toBe("studio");
  expect(watchMachineProviders).toHaveBeenCalledWith(studio, expect.any(Function));
  await act(async () => { select.value = "mini"; select.dispatchEvent(new Event("change", { bubbles: true })); });
  expect(host.textContent).toContain("Gemini 3.5 Pro");
  command.mockResolvedValueOnce({ ok: false, error: { message: "Refused" } });
  await act(async () => create());
  expect(localStorage.getItem(key)).toBeNull();
  await act(async () => create());
  expect(command).toHaveBeenLastCalledWith(expect.objectContaining({ type: "create_bot", name: "Pilot", machine: mini,
    modelSelection: expect.objectContaining({ instanceId: "antigravity", model: "gemini-3.5-pro" }) }));
  expect(onCreated).toHaveBeenCalledWith("bot-new", mini, "pilot-chat");
  expect(localStorage.getItem(key)).toBe("mini");
  localStorage.removeItem(key);
});

function destinationDialog() {
  const { client, command } = makeClient();
  const studio = { nodeId: "studio", name: "Studio" };
  const catalog = multiProviderEntries().filter(e => e.instanceId === "codex")
    .map(entry => ({ ...entry, probe: { ...entry.probe, models: [...entry.probe.models].reverse() } }));
  let setting = "studio";
  let online = true;
  let publish!: (entries: ServerProviderEntry[]) => void;
  Object.assign(client, {
    clientSettingsCommand: vi.fn().mockResolvedValue({ ok: true, value: {
      defaultModelSelection: { instanceId: "codex", model: "gpt-6.1-terra" },
    } }),
    watchSettings(emit: (value: unknown) => void) { emit({ defaultExecutionMachine: setting }); return () => {}; },
    watchFleet(emit: (value: unknown) => void) {
      emit({ snapshot: { machines: [{ status: { machine: studio, state: online ? "online" : "offline", path: "direct" } }] } });
      return () => {};
    },
    watchHostCapability(_field: string, emit: (value: boolean) => void) { emit(true); return () => {}; },
    watchMachineProviders(_machine: unknown, emit: typeof publish) { publish = emit; emit(catalog); return () => {}; },
    onMachineProvidersRefused: () => () => {},
    watchMachineProviderState: () => () => {},
  });
  const { port } = makePort(catalog);
  const show = () => renderDialog(client, port);
  const host = show();
  act(() => setInputValue(nameInput(host), "Pilot"));
  return { host, command, catalog, client, update: (entries: ServerProviderEntry[]) => act(() => publish(entries)),
    reopen(next: string, available: boolean) {
      cleanup?.();
      setting = next;
      online = available;
      return show();
    },
  };
}

it("uses the remote catalog default even when the connected client's saved model is also listed", async () => {
  const { host, command, client } = destinationDialog();
  expect(client.clientSettingsCommand).not.toHaveBeenCalled();
  await act(async () => host.querySelector<HTMLElement>('[aria-label="Create bot"]')!.click());
  expect(command).toHaveBeenCalledWith(expect.objectContaining({
    machine: expect.objectContaining({ nodeId: "studio" }),
    modelSelection: expect.objectContaining({ model: "gpt-6.1-sol" }),
  }));
});

it("keeps a picked remote model when the catalog drops it and refuses to substitute another model", async () => {
  const { host, command, catalog, update } = destinationDialog();
  await act(async () => {});
  openMoreOptions(host);
  act(() => host.querySelector<HTMLButtonElement>('button[aria-haspopup="dialog"]')!.click());
  const row = [...document.querySelectorAll<HTMLButtonElement>("[data-model-row]")].find(item => item.textContent?.includes("GPT-6 Luna"));
  act(() => row!.click());
  update(catalog.map(entry => ({ ...entry, probe: { ...entry.probe, models: entry.probe.models.filter(m => m.slug !== "gpt-6-luna") } })));
  await act(async () => host.querySelector<HTMLElement>('[aria-label="Create bot"]')!.click());
  expect(command).not.toHaveBeenCalled();
  expect(host.querySelector('[role="alert"]')?.textContent).toContain("gpt-6-luna");
});

it.each(["local", "remote", "offline"])("restores and revalidates an explicit %s destination after Media Studio", async kind => {
  const api = await import("../media-gen/api.ts");
  vi.spyOn(api, "isMediaGenApiAvailable").mockReturnValue(true);
  vi.spyOn(api, "fetchMediaCapabilities").mockResolvedValue({ models: [] });
  const { host, reopen } = destinationDialog();
  const pick = (value: string) => act(() => {
    const select = host.querySelector("select")!;
    select.value = value;
    select.dispatchEvent(new Event("change", { bubbles: true }));
  });
  pick("this-machine");
  if (kind !== "local") pick("studio");
  await act(async () => host.querySelector<HTMLButtonElement>('[data-face-tab="generate"]')!.click());
  await act(async () => host.querySelector<HTMLButtonElement>("[data-face-ai-open-settings]")!.click());
  const restored = reopen(kind === "local" ? "studio" : "last", kind !== "offline");
  await act(async () => {});
  expect(restored.querySelector<HTMLInputElement>('input[aria-label="Name"]')?.value).toBe("Pilot");
  if (kind === "offline") {
    expect(restored.textContent).toContain("Studio is offline.");
    expect(restored.querySelector('[aria-label="Create bot"]')?.getAttribute("aria-disabled")).toBe("true");
  } else {
    expect(restored.querySelector("select")?.value).toBe(kind === "local" ? "this-machine" : "studio");
  }
});

describe("NewBotDialog Auto-Hub targeting (#6827)", () => {
  const HUB = { nodeId: "linux-hub", name: "Linux Hub" };
  const LOCAL = { nodeId: "win-peer", name: "Windows Peer" };
  const READY_OWNER = {
    v: 1,
    clusterId: "cluster-1",
    nodeId: HUB.nodeId,
    generation: "2",
    rosterRevision: "3",
    phase: "ready",
    roster: { "linux-hub/goat": "goat" },
  };

  const readyHubStatus = () => ({
    type: "host_status",
    subId: "s1",
    remoteBots: true,
    poolOwner: READY_OWNER,
    poolMain: { nodeId: HUB.nodeId, botId: "goat" },
  });

  function autoHubDialog(opts: {
    status: Record<string, unknown> | null;
    hubOnline?: boolean;
    remoteBots?: boolean;
  }) {
    const { client, command } = makeClient(
      vi.fn().mockResolvedValue({ ok: true, value: { botId: "bot-hub", threadId: "thr-hub" } }),
    );
    const hubCatalog = multiProviderEntries().filter((e) => e.instanceId === "antigravity");
    const watchMachineProviders = vi.fn((_machine, emit) => {
      emit(hubCatalog);
      return () => {};
    });
    Object.assign(client, {
      watchSettings(cb: (value: unknown) => void) {
        cb({ defaultExecutionMachine: "last" });
        return () => {};
      },
      watchFleet(cb: (value: unknown) => void) {
        cb({
          snapshot: {
            machines: [
              { status: { machine: LOCAL, state: "online", path: null } },
              { status: { machine: HUB, state: opts.hubOnline === false ? "offline" : "online", path: "direct" } },
            ],
          },
        });
        return () => {};
      },
      watchHostCapability(_field: string, emit: (value: boolean) => void) {
        emit(opts.remoteBots ?? true);
        return () => {};
      },
      watchHostStatus(cb: (status: unknown, event: string) => void) {
        cb(opts.status, opts.status ? "status" : "reset");
        return () => {};
      },
      watchMachineProviders,
      onMachineProvidersRefused: () => () => {},
      watchMachineProviderState: () => () => {},
    });
    const onCreated = vi.fn();
    const { port } = makePort([]);
    const host = renderDialog(client, port, { onCreated });
    return { host, command, onCreated, watchMachineProviders };
  }

  it("targets the remote Fleet Hub on a non-Hub peer even when defaultExecutionMachine is last", async () => {
    const key = "goat2:last-execution-machine:v1";
    localStorage.removeItem(key);
    const { host, command, onCreated, watchMachineProviders } = autoHubDialog({
      status: readyHubStatus(),
    });
    expect(host.querySelector('select[aria-label="Runs on"]')).toBeNull();
    expect(watchMachineProviders).toHaveBeenCalledWith(HUB, expect.any(Function));
    act(() => setInputValue(nameInput(host), "HubBot"));
    await act(async () => host.querySelector<HTMLElement>('[aria-label="Create bot"]')!.click());
    expect(command).toHaveBeenCalledWith(
      expect.objectContaining({
        type: "create_bot",
        name: "HubBot",
        machine: HUB,
        modelSelection: expect.objectContaining({ instanceId: "antigravity", model: "gemini-3.5-pro" }),
      }),
    );
    expect(onCreated).toHaveBeenCalledWith("bot-hub", HUB, "thr-hub");
    expect(localStorage.getItem(key)).toBeNull();
  });

  it("blocks creation without local fallback when the Fleet Hub is offline or preparing", async () => {
    const { host, command } = autoHubDialog({
      status: readyHubStatus(),
      hubOnline: false,
    });
    expect(host.textContent).toContain("Linux Hub is offline.");
    expect(host.textContent).not.toContain("Use this machine");
    act(() => setInputValue(nameInput(host), "HubBot"));
    await act(async () => host.querySelector<HTMLElement>('[aria-label="Create bot"]')!.click());
    expect(command).not.toHaveBeenCalled();
  });
});
