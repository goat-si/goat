// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DEFAULT_PROACTIVE_BOT_SETTINGS } from "@goat2/client";
import { toastManager } from "../components/ui/toast.tsx";
import { HostProvider } from "../host/HostProvider.tsx";
import { HostClient } from "../host/client.ts";
import type { CommandResult } from "../host/wire.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { memoryStorage } from "../host/outbox.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { setGoat2Navigator, type NavigateOptions } from "../npm-shims/tanstack-react-router.tsx";
import { ProactiveBriefingCard } from "./ProactiveBriefingCard.tsx";
import { ProactiveControlRow } from "./ProactiveControls.tsx";
import { ProactiveDraftModal } from "./ProactiveDraftModal.tsx";
import { ProactiveInspectorSection } from "../slot-features/bot-inspector/ProactiveInspectorSection.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
const FIXED_NOW = new Date("2026-12-12T08:30:00.000Z");
const FOUR_HOURS_MS = 4 * 60 * 60_000;

const refused = (message: string): CommandResult => ({
  type: "command_result",
  reqId: "refused",
  ok: false,
  error: { code: "unavailable", reason: "not_connected", message, retryable: true },
});

async function flush(times = 8) {
  await act(async () => {
    for (let i = 0; i < times; i++) {
      // discipline-allow: test-fixed-sleep 0ms macrotask turn flush for FakeHost + React act()
      await new Promise((r) => setTimeout(r, 0));
    }
  });
}

function mount(element: ReactNode) {
  const fake = new FakeHost(demoWorld(), { connect: "open", latency: 0, now: () => FIXED_NOW.toISOString() });
  fake.enableProactiveScene();
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => {
    root.render(<HostProvider value={{ client, now: () => FIXED_NOW, desktop: false, build: null }}>{element}</HostProvider>);
  });
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return { fake, client, host };
}

async function click(el: Element | null | undefined) {
  expect(el).toBeTruthy();
  act(() => {
    (el as HTMLElement).click();
  });
  await flush();
}

const actions = (fake: FakeHost) => fake.received.flatMap((f) => (f.type === "proactive_action" ? [f.action] : []));

const origRAF = globalThis.requestAnimationFrame;
const origCAF = globalThis.cancelAnimationFrame;

beforeEach(() => {
  setWebLocaleForTest("en");
  globalThis.requestAnimationFrame = ((cb: FrameRequestCallback) =>
    // discipline-allow: test-fixed-sleep 0ms jsdom requestAnimationFrame polyfill
    setTimeout(() => cb(FIXED_NOW.getTime()), 0)) as unknown as typeof requestAnimationFrame;
  globalThis.cancelAnimationFrame = ((id: number) => clearTimeout(id)) as unknown as typeof cancelAnimationFrame;
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  vi.restoreAllMocks();
  setGoat2Navigator(() => {});
  setWebLocaleForTest(null);
  globalThis.requestAnimationFrame = origRAF;
  globalThis.cancelAnimationFrame = origCAF;
});

describe("proactive controls", () => {
  it("pauses for four hours on top of the latest settings, not the ones the row was drawn with", async () => {
    const { fake, client, host } = mount(<ProactiveControlRow />);
    await flush();
    await act(async () => {
      await client.updateSettings({ proactiveBot: { ...fake.settingsSnapshot().proactiveBot!, mutedRepos: ["acme/later"] } });
    });
    await click(host.querySelector("[data-proactive-pause]"));
    const saved = fake.settingsSnapshot().proactiveBot;
    expect(saved?.pausedUntilMs).toBe(FIXED_NOW.getTime() + FOUR_HOURS_MS);
    expect(saved?.mutedRepos).toEqual(["acme/later"]);
    expect(saved?.enabled).toBe(true);
  });

  it("turns off with an Undo that restores the previous value and keeps later changes", async () => {
    const add = vi.spyOn(toastManager, "add");
    const { fake, client, host } = mount(<ProactiveControlRow />);
    await flush();
    await click(host.querySelector("[data-proactive-turn-off]"));
    expect(fake.settingsSnapshot().proactiveBot?.enabled).toBe(false);
    expect(host.querySelector<HTMLButtonElement>("[data-proactive-turn-off]")?.disabled).toBe(true);
    await act(async () => {
      await client.updateSettings({ proactiveBot: { ...fake.settingsSnapshot().proactiveBot!, nudgeCooldownMinutes: 45 } });
    });
    const toast = add.mock.calls.at(-1)?.[0] as { title: string; actionProps: { children: string; onClick: () => void } };
    expect(toast.title).toBe("Proactive updates turned off");
    expect(toast.actionProps.children).toBe("Undo");
    act(() => toast.actionProps.onClick());
    await flush();
    expect(fake.settingsSnapshot().proactiveBot?.enabled).toBe(true);
    expect(fake.settingsSnapshot().proactiveBot?.nudgeCooldownMinutes).toBe(45);
  });

  it("keeps the card's controls and the inspector in step, through Turn off and Undo", async () => {
    const add = vi.spyOn(toastManager, "add");
    const { host } = mount(
      <>
        <ProactiveControlRow />
        <ProactiveInspectorSection />
      </>,
    );
    await flush();
    const inspectorPause = () => host.querySelector("[data-proactive-inspector-pause]");
    expect(inspectorPause()).not.toBeNull();
    await click(host.querySelector("[data-proactive-turn-off]"));
    expect(inspectorPause()).toBeNull();
    const toast = add.mock.calls.at(-1)?.[0] as { actionProps: { onClick: () => void } };
    act(() => toast.actionProps.onClick());
    await flush();
    expect(inspectorPause()).not.toBeNull();
    expect(host.querySelector<HTMLButtonElement>("[data-proactive-turn-off]")?.disabled).toBe(false);
  });

  it("shows an error and shows no success toast when saving fails", async () => {
    const add = vi.spyOn(toastManager, "add");
    const { client, host } = mount(<ProactiveControlRow />);
    await flush();
    vi.spyOn(client, "updateSettings").mockResolvedValue(refused("Settings are read only."));
    await click(host.querySelector("[data-proactive-turn-off]"));
    expect(host.querySelector("[data-proactive-control-error]")?.textContent).toBe("Settings are read only.");
    expect(add).not.toHaveBeenCalled();
  });

  it("opens the main bot's Proactive settings on this machine", async () => {
    const seen: NavigateOptions[] = [];
    setGoat2Navigator((options) => seen.push(options));
    const { host } = mount(<ProactiveControlRow />);
    await flush();
    await click(host.querySelector("[data-proactive-open-settings]"));
    expect(seen).toEqual([
      expect.objectContaining({
        to: "/settings/bots-channels",
        hash: "proactive-briefings",
        search: expect.objectContaining({ scopeMachine: "", botId: expect.any(String) }),
      }),
    ]);
  });
});

describe("briefing card", () => {
  it("offers Pause 4h, Turn off and Settings", async () => {
    const { host } = mount(<ProactiveBriefingCard onOpenThread={() => {}} />);
    await flush();
    const labels = [...host.querySelectorAll("[data-proactive-controls] button")].map((button) => button.textContent);
    expect(labels).toEqual(["Pause 4h", "Turn off", "Settings"]);
  });

  it("folds past three items and marks the briefing read when an item is opened, keeping the card", async () => {
    const onOpenThread = vi.fn();
    const { fake, host } = mount(<ProactiveBriefingCard onOpenThread={onOpenThread} />);
    await flush();
    expect(host.querySelectorAll("[data-proactive-item]")).toHaveLength(3);
    expect(host.querySelectorAll("[data-proactive-why-surfaced]")).toHaveLength(3);
    const more = host.querySelector("[data-proactive-show-more]");
    expect(more?.textContent).toBe("Show 1 more");
    await click(more);
    expect(host.querySelectorAll("[data-proactive-item]")).toHaveLength(4);
    await click(host.querySelector("[data-proactive-open-thread]"));
    expect(onOpenThread).toHaveBeenCalledTimes(1);
    expect(actions(fake).filter((a) => a.action === "mark_briefing_read")).toHaveLength(1);
    expect(host.querySelector("[data-proactive-briefing-card]")).not.toBeNull();
    expect(host.querySelector("[data-proactive-unread-dot]")).toBeNull();
  });

  it("opens the settings of the rule that surfaced an item", async () => {
    const seen: NavigateOptions[] = [];
    setGoat2Navigator((options) => seen.push(options));
    const { host } = mount(<ProactiveBriefingCard onOpenThread={() => {}} />);
    await flush();
    await click(host.querySelector("[data-proactive-show-more]"));
    const links = host.querySelectorAll("[data-proactive-rule-settings]");
    expect(links).toHaveLength(1);
    await click(links[0] ?? null);
    expect(seen).toEqual([{ to: "/settings/bots-channels", hash: "proactive-briefings" }]);
  });

  it("marks the briefing read when Open PR is used", async () => {
    const { fake, host } = mount(<ProactiveBriefingCard onOpenThread={() => {}} />);
    await flush();
    const link = host.querySelector<HTMLAnchorElement>("[data-proactive-open-pr]");
    link?.addEventListener("click", (event) => event.preventDefault());
    await click(link);
    expect(actions(fake).filter((a) => a.action === "mark_briefing_read")).toHaveLength(1);
  });
});

describe("draft approval", () => {
  it("gets a new nonce after a failed send and never resends on its own", async () => {
    const { fake, client } = mount(<div />);
    await flush();
    const listed = await client.command({ type: "proactive_action", action: { action: "list_briefings" } });
    const draft = listed.ok ? listed.value?.proactive?.drafts?.[0] : undefined;
    expect(draft).toBeDefined();
    cleanup?.();

    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    const command = client.command.bind(client);
    const sent: string[] = [];
    vi.spyOn(client, "command").mockImplementation(async (body, clientRequestId) => {
      if (body.type === "proactive_action" && body.action.action === "send_draft") {
        sent.push(body.action.approvalNonce);
        if (sent.length === 1) return refused("The channel did not take it.");
      }
      return command(body, clientRequestId);
    });
    act(() => {
      root.render(
        <HostProvider value={{ client, now: () => FIXED_NOW, desktop: false, build: null }}>
          <ProactiveDraftModal draft={draft!} onClose={() => {}} />
        </HostProvider>,
      );
    });
    cleanup = () => {
      act(() => root.unmount());
      host.remove();
    };
    await flush();
    const prepared = () => actions(fake).filter((a) => a.action === "prepare_draft_send").length;
    expect(prepared()).toBe(1);
    const send = () => document.body.querySelector<HTMLButtonElement>("[data-proactive-draft-send]");
    await click(send());
    expect(prepared()).toBe(2);
    expect(sent).toHaveLength(1);
    expect(document.body.querySelector("[data-proactive-draft-error]")?.textContent).toBe("The channel did not take it.");
    expect(send()?.disabled).toBe(false);
    await click(send());
    expect(sent).toHaveLength(2);
    expect(sent[1]).not.toBe(sent[0]);
  });
});
