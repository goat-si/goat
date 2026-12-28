// @vitest-environment jsdom
// P1-15 (#7088): the empty bot composer offers the host's next prompt under the thread composer's rules.
import { act, createElement } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { BotChat } from "../app/BotChat.tsx";
import type { MachineRef } from "@goat2/contracts-rs";
import { setComposerDraftBotTarget } from "../composer/composerDraftStore.ts";
import type { ThreadCard } from "../host/wire.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { botRow, connectedClient, emitAssistant, installTimelineDomShims, makeBotCard, mountWithHost, threadSubId } from "./botChatTestHarness.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let teardown: Array<() => void> = [];
beforeEach(() => {
  vi.useFakeTimers();
  window.localStorage.clear();
  setWebLocaleForTest("en");
});
afterEach(() => {
  for (const fn of teardown.reverse()) fn();
  teardown = [];
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
  vi.useRealTimers();
});

/** Runs everything due now: the timers are faked, so nothing waits on the clock. */
const flush = () => act(async () => { await vi.advanceTimersByTimeAsync(0); });

async function openChat(threadId: string, patch: Partial<ThreadCard> = {}) {
  teardown.push(installTimelineDomShims());
  const card = makeBotCard(threadId, patch);
  const { transport, client } = connectedClient(card);
  const mounted = mountWithHost(client, createElement(BotChat, { bot: { ...botRow(card), botId: "bot-" + threadId }, onOpenTask: vi.fn(), onOpenWork: vi.fn() }));
  teardown.push(mounted.unmount);
  const machine: MachineRef | undefined = card.machine;
  act(() => emitAssistant(transport, threadId, 1, "msg-1", "The release notes are ready.", "r-1", machine));
  await flush();
  const offer = async (text: string | null, sourceRunId = "r-1") => {
    act(() => transport.emit({
      type: "prompt_suggestion",
      subId: threadSubId(transport),
      threadId,
      ...(machine ? { machine } : {}),
      suggestion: text === null ? null : { text, sourceRunId, generatedAt: "2026-12-24T00:00:00Z" },
    }));
    await flush();
  };
  return { transport, host: mounted.host, offer };
}

const ghost = (host: HTMLElement) => host.querySelector<HTMLElement>('[data-composer-suggestion="true"]');
const textbox = (host: HTMLElement) => host.querySelector<HTMLElement>('[data-composer-editor-container] [role="textbox"]')!;

describe("the bot composer's next prompt", () => {
  it("shows for a bot on another machine, Esc hides it for that run and Tab takes the next one", async () => {
    const machine = { nodeId: "studio-node", name: "studio" };
    const { transport, host, offer } = await openChat("t-suggest-remote", { machine });
    expect(transport.sent.find((f) => f.type === "subscribe_thread")).toMatchObject({ threadId: "t-suggest-remote", machine });
    await offer("Post them to the team");
    expect(ghost(host)?.textContent).toBe("Post them to the teamTab");
    const press = async (key: string) => {
      act(() => { textbox(host).dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true })); });
      await flush();
    };
    await press("Escape");
    expect(ghost(host)).toBeNull();
    // The machine sends it again after a reconnect: still dismissed for this run.
    await offer("Post them to the team");
    expect(ghost(host)).toBeNull();
    await offer("Tag the release", "r-2");
    expect(ghost(host)?.textContent).toBe("Tag the releaseTab");
    await press("Tab");
    expect(textbox(host).textContent).toContain("Tag the release");
    expect(ghost(host)).toBeNull();
  });

  it("shows in place of the placeholder and Tab fills it in without sending", async () => {
    const { transport, host, offer } = await openChat("t-suggest-1");
    expect(ghost(host)).toBeNull();
    await offer("Post them to the team");
    expect(ghost(host)?.textContent).toBe("Post them to the teamTab");
    expect(host.querySelector('[data-composer-placeholder="true"]')).toBeNull();
    const sent = transport.sent.length;
    act(() => { textbox(host).dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true, cancelable: true })); });
    await flush();
    expect(textbox(host).textContent).toContain("Post them to the team");
    expect(ghost(host)).toBeNull();
    expect(transport.sent.slice(sent).some((frame) => JSON.stringify(frame).includes("Post them to the team"))).toBe(false);
  });

  it("leaves when the host withdraws it", async () => {
    const { host, offer } = await openChat("t-suggest-2");
    await offer("Post them to the team");
    expect(ghost(host)).not.toBeNull();
    await offer(null);
    expect(ghost(host)).toBeNull();
  });

  it.each([
    ["a run is going", { status: "running", activeRunId: "r-2" }],
    ["a request waits for the person", { openAsks: 1 }],
    ["plan mode is on", { engine: { ...makeBotCard("x").engine, interactionMode: "plan" } }],
    ["the thread cannot be written", { fenced: { reason: "damaged" } }],
  ] as ReadonlyArray<readonly [string, Partial<ThreadCard>]>)("offers nothing while %s", async (label, patch) => {
    const id = "t-suggest-" + label.replaceAll(" ", "-");
    const waiting = await openChat(id, patch);
    await waiting.offer("Post them to the team");
    expect(ghost(waiting.host)).toBeNull();
    // The same chat without it offers the prompt.
    const plain = await openChat(id + "-plain");
    await plain.offer("Post them to the team");
    expect(ghost(plain.host)).not.toBeNull();
  });

  it("offers nothing while the draft goes to another bot, and again once it does not", async () => {
    const { host, offer } = await openChat("t-suggest-target");
    await offer("Post them to the team");
    act(() => setComposerDraftBotTarget("bot:bot-t-suggest-target", { botId: "ops", name: "Ops" }));
    await flush();
    expect(host.querySelector("[data-composer-bot-target]")).not.toBeNull();
    expect(ghost(host)).toBeNull();
    act(() => setComposerDraftBotTarget("bot:bot-t-suggest-target", null));
    await flush();
    expect(ghost(host)).not.toBeNull();
  });
});
