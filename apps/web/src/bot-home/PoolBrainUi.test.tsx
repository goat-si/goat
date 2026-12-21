// @vitest-environment jsdom
// W2-Pool Step 3: the primary computer card (pool_primary_set: confirm, pending, done with switch back, error with retry)
// and the failover notice with its dismissal, on a real HostClient; with the Pool off (no host_status.poolBrain) both draw
// nothing and send nothing.
import { act, createElement } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PoolBrainStatus } from "@goat2/contracts-rs";
import type { HostFrame } from "../host/wire.ts";
import { HostClient } from "../host/client.ts";
import { memoryStorage } from "../host/outbox.ts";
import { BotChatTestTransport, mountWithHost } from "./botChatTestHarness.tsx";
import { HostPoolPrimaryCard, PoolPrimaryCard } from "../slot-features/bot-inspector/PoolPrimaryCard.tsx";
import { HostPoolFailoverBanner } from "./PoolFailoverBanner.tsx";
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let teardown: Array<() => void> = [];
beforeEach(() => {
  localStorage.clear();
});
afterEach(() => {
  for (const fn of teardown.reverse()) fn();
  teardown = [];
  document.body.innerHTML = "";
});

function connected() {
  const transport = new BotChatTestTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  return { transport, client };
}

function mount(node: Parameters<typeof mountWithHost>[1]) {
  const { transport, client } = connected();
  const view = mountWithHost(client, node);
  teardown.push(view.unmount);
  return { transport, client, host: view.host };
}

function emitStatus(transport: BotChatTestTransport, fields: Record<string, unknown>) {
  const sub = transport.sent.find((f) => f.type === "subscribe_host_status");
  if (sub?.type !== "subscribe_host_status") throw new Error("no host_status subscription");
  act(() => transport.emit({ type: "host_status", subId: sub.subId, ...fields } as unknown as HostFrame));
}

const BRAIN: PoolBrainStatus = { machine: "m-travel", primary: "m-home", answering: "m-home" };

const sets = (transport: BotChatTestTransport) => transport.sent.filter((f) => f.type === "pool_primary_set");

async function answer(transport: BotChatTestTransport, index: number, value: { ok: true; primarySet?: string } | { ok: false; message: string }) {
  const frame = sets(transport)[index];
  if (frame?.type !== "pool_primary_set") throw new Error("no pool_primary_set " + index);
  await act(async () => {
    transport.emit((value.ok
      ? { type: "command_result", reqId: frame.reqId, ok: true, value: { poolPrimary: value.primarySet ? { primarySet: value.primarySet } : {} } }
      : { type: "command_result", reqId: frame.reqId, ok: false, error: { code: "unavailable", reason: "not_available", message: value.message, retryable: true } }) as unknown as HostFrame);
    await Promise.resolve();
    await Promise.resolve();
  });
}

function pick(host: HTMLElement, value: string) {
  const select = host.querySelector<HTMLSelectElement>("[data-pool-primary-select]");
  if (!select) throw new Error("no select");
  act(() => {
    Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value")?.set?.call(select, value);
    select.dispatchEvent(new Event("change", { bubbles: true }));
  });
}

function click(host: HTMLElement, selector: string) {
  const button = host.querySelector<HTMLButtonElement>(selector);
  if (!button) throw new Error("no " + selector);
  act(() => button.click());
}

describe("Pool off (no host_status.poolBrain)", () => {
  it("draws nothing and sends nothing beyond what an empty Bot home sends", () => {
    const baseline = mount(createElement("div"));
    emitStatus(baseline.transport, { remoteBots: true });
    const pool = mount(createElement("div", null, createElement(HostPoolPrimaryCard), createElement(HostPoolFailoverBanner)));
    emitStatus(pool.transport, { remoteBots: true, poolMain: { botId: "goat", nodeId: "m-home" } });
    expect(pool.host.querySelector("[data-pool-primary]")).toBeNull();
    expect(pool.host.querySelector("[data-pool-failover]")).toBeNull();
    expect(pool.host.textContent).toBe("");
    expect(pool.transport.sent.map((f) => f.type)).toEqual(baseline.transport.sent.map((f) => f.type));
  });
});

describe("PoolPrimaryCard", () => {
  it("shows who answers, confirms a pick, shows Switching, then the result with a way back to Auto", async () => {
    const { transport, host } = mount(createElement(HostPoolPrimaryCard));
    emitStatus(transport, { poolBrain: BRAIN });
    expect(host.querySelector("[data-pool-answering]")?.textContent).toBe("m-home");
    expect(host.querySelector<HTMLSelectElement>("[data-pool-primary-select]")?.value).toBe("");

    pick(host, "m-travel");
    expect(host.querySelector("[data-pool-primary-confirm]")?.textContent).toContain("Make m-travel the primary computer?");
    expect(sets(transport)).toHaveLength(0);

    click(host, "[data-pool-primary-confirm-yes]");
    expect(sets(transport)[0]).toMatchObject({ type: "pool_primary_set", primary: "m-travel" });
    expect(host.querySelector("[data-pool-primary-pending]")?.textContent).toBe("Switching…");
    expect(host.querySelector<HTMLSelectElement>("[data-pool-primary-select]")?.disabled).toBe(true);

    await answer(transport, 0, { ok: true, primarySet: "m-travel" });
    expect(host.querySelector("[data-pool-primary-done]")?.textContent).toContain("m-travel is now the primary computer.");
    expect(host.querySelector<HTMLSelectElement>("[data-pool-primary-select]")?.disabled).toBe(false);

    click(host, "[data-pool-primary-switch-back]");
    const back = sets(transport)[1];
    expect(back?.type).toBe("pool_primary_set");
    expect(back && "primary" in back).toBe(false);
    await answer(transport, 1, { ok: true });
    expect(host.querySelector("[data-pool-primary-done]")?.textContent).toContain("The primary computer is back on Auto.");
    expect(host.querySelector("[data-pool-primary-switch-back]")?.textContent).toBe("Switch back to m-travel");
  });

  it("Cancel at the confirmation sends nothing and keeps the current primary", () => {
    const { transport, host } = mount(createElement(HostPoolPrimaryCard));
    emitStatus(transport, { poolBrain: { ...BRAIN, primarySet: "m-home" } });
    pick(host, "");
    expect(host.querySelector("[data-pool-primary-confirm]")?.textContent).toContain("Go back to Auto?");
    click(host, "[data-pool-primary-cancel]");
    expect(host.querySelector("[data-pool-primary-confirm]")).toBeNull();
    expect(host.querySelector<HTMLSelectElement>("[data-pool-primary-select]")?.value).toBe("m-home");
    expect(sets(transport)).toHaveLength(0);
  });

  it("a later change by another client replaces the old result with what host_status says", async () => {
    const { transport, host } = mount(createElement(HostPoolPrimaryCard));
    emitStatus(transport, { poolBrain: BRAIN });
    pick(host, "m-travel");
    click(host, "[data-pool-primary-confirm-yes]");
    emitStatus(transport, { poolBrain: { ...BRAIN, primarySet: "m-travel" } });
    await answer(transport, 0, { ok: true, primarySet: "m-travel" });
    expect(host.querySelector("[data-pool-primary-done]")).not.toBeNull();
    emitStatus(transport, { poolBrain: { ...BRAIN, primarySet: "m-home" } });
    expect(host.querySelector("[data-pool-primary-done]")).toBeNull();
    expect(host.querySelector<HTMLSelectElement>("[data-pool-primary-select]")?.value).toBe("m-home");
    emitStatus(transport, { poolBrain: { ...BRAIN, primarySet: "m-travel" } });
    expect(host.querySelector("[data-pool-primary-done]")).toBeNull();
  });

  it("clears feedback when status acknowledges the pick then returns to its original value", async () => {
    const { transport, host } = mount(createElement(HostPoolPrimaryCard));
    emitStatus(transport, { poolBrain: BRAIN });
    pick(host, "m-travel");
    click(host, "[data-pool-primary-confirm-yes]");
    await answer(transport, 0, { ok: true, primarySet: "m-travel" });
    emitStatus(transport, { poolBrain: { ...BRAIN, primarySet: "m-travel" } });
    expect(host.querySelector("[data-pool-primary-done]")).not.toBeNull();
    emitStatus(transport, { poolBrain: BRAIN });
    expect(host.querySelector("[data-pool-primary-done]")).toBeNull();
  });

  it("shows the host's reason when the Pool refuses, and Try again sends the same pick", async () => {
    const { transport, host } = mount(createElement(HostPoolPrimaryCard));
    emitStatus(transport, { poolBrain: BRAIN });
    pick(host, "m-travel");
    click(host, "[data-pool-primary-confirm-yes]");
    await answer(transport, 0, { ok: false, message: "that machine is a worker in the Pool" });
    const alert = host.querySelector("[data-pool-primary-error]");
    expect(alert?.getAttribute("role")).toBe("alert");
    expect(alert?.textContent).toContain("Could not switch the primary computer: that machine is a worker in the Pool");
    click(host, "[data-pool-primary-retry]");
    expect(sets(transport)[1]).toMatchObject({ primary: "m-travel" });
    await answer(transport, 1, { ok: true, primarySet: "m-travel" });
    expect(host.querySelector("[data-pool-primary-error]")).toBeNull();
    expect(host.querySelector("[data-pool-primary-done]")).not.toBeNull();
  });

  it("Automatic Hub via host_status.poolOwner renders transfer guidance and never sends pool_primary_set", () => {
    const onOpenMachines = vi.fn();
    const { transport, host } = mount(createElement(HostPoolPrimaryCard, { onOpenMachines }));
    emitStatus(transport, {
      poolBrain: BRAIN,
      poolOwner: {
        v: 1,
        clusterId: "cluster-1",
        nodeId: "m-home",
        generation: "1",
        rosterRevision: "1",
        phase: "ready",
        roster: { "origin/goat": "goat" },
      },
    });
    expect(host.querySelector("[data-pool-primary]")?.getAttribute("data-pool-mode")).toBe("auto-hub");
    expect(host.querySelector("[data-pool-primary-select]")).toBeNull();
    expect(host.querySelector("[data-pool-answering]")?.textContent).toBe("m-home");
    expect(host.querySelector("[data-pool-auto-hub]")?.textContent).toBe("m-home");
    expect(host.querySelector("[data-pool-auto-hub-guidance]")?.textContent).toContain("Settings");
    click(host, "[data-pool-open-machines]");
    expect(onOpenMachines).toHaveBeenCalledTimes(1);
    expect(sets(transport)).toHaveLength(0);
  });

  it("Automatic Hub via coordinated PoolPrimaryCard prop renders read-only Hub state and never calls onSet", () => {
    const onSet = vi.fn(async () => ({ ok: true as const, primarySet: null }));
    const onOpenMachines = vi.fn();
    const { host } = mount(
      createElement(PoolPrimaryCard, {
        brain: BRAIN,
        choices: [],
        nameOf: (id) => id,
        onSet,
        automaticHub: true,
        onOpenMachines,
      }),
    );
    expect(host.querySelector("[data-pool-primary-select]")).toBeNull();
    expect(host.querySelector("[data-pool-auto-hub]")?.textContent).toBe("m-home");
    click(host, "[data-pool-open-machines]");
    expect(onOpenMachines).toHaveBeenCalledTimes(1);
    expect(onSet).not.toHaveBeenCalled();

    const localHub = mount(
      createElement(PoolPrimaryCard, {
        brain: { ...BRAIN, primary: "m-travel", answering: "m-travel" },
        choices: [],
        nameOf: (id) => (id === "m-travel" ? "Oracle Hub" : id),
        onSet,
        automaticHub: true,
      }),
    );
    expect(localHub.host.querySelector("[data-pool-auto-hub]")?.textContent).toBe("Oracle Hub (this computer)");
    expect(localHub.host.querySelector("[data-pool-open-machines]")).toBeNull();
    expect(onSet).not.toHaveBeenCalled();
  });
});

describe("PoolFailoverBanner", () => {
  it("names the sleeping primary and the stand-in, hides on Dismiss, and shows the next failover again", () => {
    const { transport, host } = mount(createElement(HostPoolFailoverBanner));
    emitStatus(transport, { poolBrain: BRAIN });
    expect(host.querySelector("[data-pool-failover]")).toBeNull();

    const failover = { id: "m-home:4", sleepingMachine: "m-home", answeredBy: "m-travel" };
    emitStatus(transport, { poolBrain: { ...BRAIN, answering: "m-travel", failover } });
    expect(host.querySelector("[data-pool-failover-text]")?.textContent).toBe(
      "m-home is asleep or offline. m-travel answers for the main bot meanwhile.",
    );

    click(host, "[data-pool-failover-dismiss]");
    expect(host.querySelector("[data-pool-failover]")).toBeNull();
    expect(JSON.parse(localStorage.getItem("goat2.poolFailoverDismissed.v1") ?? "[]")).toEqual(["m-home:4"]);
    // The same failover stays dismissed (the store keeps it).
    emitStatus(transport, { poolBrain: { ...BRAIN, answering: "m-travel", failover: { ...failover } } });
    expect(host.querySelector("[data-pool-failover]")).toBeNull();

    emitStatus(transport, { poolBrain: { ...BRAIN, answering: null, failover: { id: "m-home:5", sleepingMachine: "m-home" } } });
    expect(host.querySelector("[data-pool-failover-text]")?.textContent).toBe(
      "m-home is asleep or offline, and no computer that can answer for the main bot is online. Messages wait until it is back.",
    );
  });

  it("goes away when the primary is back", () => {
    const { transport, host } = mount(createElement(HostPoolFailoverBanner));
    emitStatus(transport, { poolBrain: { ...BRAIN, failover: { id: "m-home:4", sleepingMachine: "m-home", answeredBy: "m-travel" } } });
    expect(host.querySelector("[data-pool-failover]")).not.toBeNull();
    emitStatus(transport, { poolBrain: BRAIN });
    expect(host.querySelector("[data-pool-failover]")).toBeNull();
  });

  it("a dismissal holds for the page when the store refuses the write", () => {
    const setItem = Storage.prototype.setItem;
    Storage.prototype.setItem = () => { throw new Error("QuotaExceededError"); };
    teardown.push(() => { Storage.prototype.setItem = setItem; });
    const { transport, host } = mount(createElement(HostPoolFailoverBanner));
    const failover = { id: "m-home:9", sleepingMachine: "m-home", answeredBy: "m-travel" };
    emitStatus(transport, { poolBrain: { ...BRAIN, failover } });
    click(host, "[data-pool-failover-dismiss]");
    expect(host.querySelector("[data-pool-failover]")).toBeNull();
    emitStatus(transport, { poolBrain: { ...BRAIN, answering: "m-travel", failover: { ...failover } } });
    expect(host.querySelector("[data-pool-failover]")).toBeNull();
  });
});
