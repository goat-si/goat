// @vitest-environment jsdom
// Routines on every computer (#7636): the computer picker, routines grouped by computer, changes that go to the computer
// that owns the routine, an empty list that names its computer and points at the one that has routines, and an offline or
// older computer that says so instead of looking empty.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ClientFrame, FleetSnapshot, HostFrame, MachineRef } from "@goat2/contracts-rs";
import { HostClient } from "../../host/client.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import { memoryStorage } from "../../host/outbox.ts";
import type { ConnectionState, Transport } from "../../host/transport.ts";
import { V1I18n } from "../../i18n.tsx";
import { RoutinesMode } from "./RoutinesMode.tsx";
import { routineDraftThread } from "./botOptions.ts";
import { COMPUTER_ANSWER_MS, createComputersRoutinesStore } from "./computerRoutines.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
window.matchMedia ??= ((query: string) => ({
  matches: false, media: query, onchange: null,
  addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {}, dispatchEvent: () => false,
})) as unknown as typeof window.matchMedia;

const A: MachineRef = { nodeId: "node-a", name: "Computer A" };
const B: MachineRef = { nodeId: "node-b", name: "Computer B" };
type Sent = ClientFrame & { readonly machine?: MachineRef; readonly scheduledTaskId?: string };

const task = (id: string, title: string, extra: Record<string, unknown> = {}) => ({
  scheduledTaskId: id, projectId: "default", title, prompt: "Check " + title, enabled: true, freshSession: false,
  schedule: { type: "interval", everyMs: 3_600_000 }, notificationPolicy: "all_runs", nextRunAt: null, lastRunStatus: "never",
  lastRun: null, recentRuns: [], runCount: 0, createdAt: "2026-12-01T00:00:00.000Z", boundThreadId: null, ...extra,
});
type Task = ReturnType<typeof task>;

const computerTasks = (home: Task[] = [], remote: Task[] = []) => ({ [A.nodeId]: home, [B.nodeId]: remote });
const morning = () => task("t1", "Morning brief");
const nightly = (id = "t2", extra?: Record<string, unknown>) => task(id, "Nightly build", extra);
const both = (remoteId = "t2") => computerTasks([morning()], [nightly(remoteId)]);

interface World {
  readonly tasks: Record<string, Task[]>;
  readonly bState?: "online" | "offline";
  /** false: the home host is an older one that forwards no routine frame. */
  readonly remoteRoutines?: boolean;
  /** Computer B runs an older GOAT 2. */
  readonly bOutdated?: boolean;
  readonly bots?: readonly Record<string, unknown>[];
  /** Computer B lists its routines but never its bots. */
  readonly botsNeverAnswer?: boolean;
}

function makeHost(world: World) {
  const frameCbs = new Set<(frame: HostFrame) => void>();
  const stateCbs = new Set<(state: ConnectionState) => void>();
  const sent: Sent[] = [];
  const emit = (frame: unknown) => queueMicrotask(() => { for (const cb of [...frameCbs]) cb(frame as HostFrame); });
  const fleetOf = (b: MachineRef | null, state: "online" | "offline") => ({
    machines: [
      { status: { machine: A, state: "online", path: null, directRoute: null, lastSeenAt: null }, cached: false },
      ...(b ? [{ status: { machine: b, state, path: null, directRoute: null, lastSeenAt: "2026-12-08T00:00:00.000Z" }, cached: false }] : []),
    ],
  }) as unknown as FleetSnapshot;
  const subs = { fleet: "", status: "" };
  const status = (remoteRoutines: boolean) => ({
    type: "host_status", subId: subs.status,
    pressure: { level: "ok", since: "2026-12-08T00:00:00.000Z", reasons: [] },
    disk: { level: "ok", availableBytes: 1, totalBytes: 2 }, admission: { running: 0, waiting: 0, maxRuns: null },
    remoteSettings: true, remoteBots: true, ...(remoteRoutines ? { remoteRoutines: true } : {}),
  });
  /** Computer B changes while the page is open: gone (null), renamed, or in another state. */
  const setB = (b: MachineRef | null, state: "online" | "offline" = "online") => emit({ type: "fleet", subId: subs.fleet, snapshot: fleetOf(b, state) });
  const setReach = (remoteRoutines: boolean) => emit(status(remoteRoutines));
  const transport: Transport = {
    state: "open",
    onFrame(cb) { frameCbs.add(cb); return () => frameCbs.delete(cb); },
    onState(cb) { stateCbs.add(cb); return () => stateCbs.delete(cb); },
    close() { for (const cb of stateCbs) cb("closed"); },
    send(raw: ClientFrame) {
      const frame = raw as Sent;
      sent.push(frame);
      const reqId = (frame as { reqId?: string }).reqId ?? "";
      const ok = (value: Record<string, unknown>) => emit({ type: "command_result", reqId, ok: true, value });
      const fail = (reason: string, message: string) =>
        emit({ type: "command_result", reqId, ok: false, error: { code: "failed_precondition", reason, message, retryable: false } });
      if (frame.type === "subscribe_host_status") {
        subs.status = (frame as { subId: string }).subId;
        emit(status(world.remoteRoutines !== false));
        return;
      }
      if (frame.type === "subscribe_fleet_summary") {
        emit({ type: "error", subId: (frame as { subId: string }).subId, code: "unknown_frame", message: "unknown variant `subscribe_fleet_summary`" } as unknown as HostFrame);
        return;
      }
      if (frame.type === "subscribe_fleet") {
        subs.fleet = (frame as { subId: string }).subId;
        return setB(B, world.bState ?? "online");
      }
      const node = frame.machine?.nodeId ?? A.nodeId;
      const tasks = world.tasks[node] ?? [];
      if (node === B.nodeId && world.bOutdated && frame.type !== "list_bots") {
        return fail("remote_outdated", "Computer B runs an older GOAT 2; update it to manage its routines from this machine");
      }
      const found = tasks.find((item) => item.scheduledTaskId === frame.scheduledTaskId);
      switch (frame.type) {
        case "list_scheduled_tasks": return ok({ scheduledTasks: tasks });
        case "list_bots": return world.botsNeverAnswer ? undefined : ok({ bots: node === B.nodeId ? world.bots ?? [] : [] });
        case "update_scheduled_task": {
          if (!found) return fail("scheduled_task_not_found", "not found on " + node);
          for (const key of ["enabled", "title", "prompt", "schedule", "boundThreadId", "notificationPolicy"] as const) {
            if (frame[key] !== undefined) Object.assign(found, { [key]: frame[key] });
          }
          return ok({ scheduledTask: found });
        }
        case "run_scheduled_task":
          return found ? ok({ scheduledTaskRun: { task: { ...found, lastRunStatus: "running" }, threadId: "thr_run" } }) : fail("scheduled_task_not_found", "not found on " + node);
        case "delete_scheduled_task":
          if (!found) return fail("scheduled_task_not_found", "not found on " + node);
          tasks.splice(tasks.indexOf(found), 1);
          return ok({ scheduledTaskDeleted: true });
        case "create_scheduled_task": {
          const made = task("made", (frame as { title?: string }).title ?? "made");
          tasks.push(made);
          return ok({ scheduledTask: made });
        }
        default: return;
      }
    },
  };
  const reconnect = () => { for (const cb of stateCbs) cb("open"); };
  return { client: new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" }), transport, sent, setB, setReach, reconnect };
}

const mounted: Array<() => Promise<void>> = [];
afterEach(async () => { for (const end of mounted.splice(0)) await end(); });
const settle = () => act(async () => { for (let i = 0; i < 80; i += 1) await Promise.resolve(); });

async function open(world: World, selected: string | null = null) {
  const host = makeHost(world);
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const opened: string[] = [];
  let machine = selected;
  const render = () => act(async () => {
    root.render(
      <HostProvider value={{ client: host.client, now: () => new Date("2026-12-08T00:00:00.000Z"), send: (f: ClientFrame) => host.transport.send(f), transport: host.transport, rawTransport: host.transport } as never}>
        <V1I18n><RoutinesMode
          top={null}
          rail={null}
          selectedMachineId={machine}
          onSelectMachine={(next: string | null) => { machine = next; void render(); }}
          onOpenThread={(id) => opened.push(id)}
        /></V1I18n>
      </HostProvider>,
    );
  });
  await render();
  await settle();
  mounted.push(async () => { await act(async () => root.unmount()); container.remove(); host.client.close(); });
  const q = (selector: string) => container.querySelector<HTMLElement>(selector);
  const main = () => q("[data-routines-settings]")!;
  const click = async (target: HTMLElement | null | undefined) => {
    expect(target).toBeTruthy();
    await act(async () => { target!.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
    await settle();
  };
  const edit = async () => {
    await click([...main().querySelectorAll("button")].find((b) => b.textContent === "Edit"));
    return document.querySelector<HTMLFormElement>('[role="dialog"] form')!;
  };
  const updates = () => host.sent.filter((frame) => frame.type === "update_scheduled_task");
  return { ...host, container, q, main, click, edit, updates, opened, selected: () => machine };
}

const lists = (sent: readonly Sent[], nodeId: string | null) =>
  sent.filter((frame) => frame.type === "list_scheduled_tasks" && (frame.machine?.nodeId ?? null) === nodeId);

describe("Routines computer picker", () => {
  it("shows every computer's routines grouped under the computer that runs them", async () => {
    const page = await open({ tasks: both("t1") });
    expect(page.q('[data-settings-scope-trigger="all"]')?.textContent).toContain("All computers");
    const groupA = page.q('[data-routines-computer="node-a"]')!;
    const groupB = page.q('[data-routines-computer="node-b"]')!;
    expect(groupA.textContent).toContain("Computer A");
    expect(groupA.textContent).toContain("Morning brief");
    expect(groupA.textContent).not.toContain("Nightly build");
    expect(groupB.textContent).toContain("Computer B");
    expect(groupB.textContent).toContain("Nightly build");
    expect([...page.container.querySelectorAll("[data-routine-sidebar-item]")].map((row) => row.textContent).join("|")).toContain("Computer B");
  });

  it("asks only the chosen computer, and the picker switches between them", async () => {
    const page = await open({ tasks: both() }, B.nodeId);
    expect(page.main().textContent).toContain("Nightly build");
    expect(page.main().textContent).not.toContain("Morning brief");
    expect(lists(page.sent, null)).toHaveLength(0);
    await page.click(page.q("[data-settings-scope-trigger]"));
    await page.click(page.q('[data-settings-scope-option="node-a"]'));
    expect(page.selected()).toBe("node-a");
    expect(page.main().textContent).toContain("Morning brief");
    expect(page.main().textContent).not.toContain("Nightly build");
  });

  it("stays out of the way with a home host that cannot reach routines on other computers", async () => {
    const page = await open({ remoteRoutines: false, tasks: both() });
    expect(page.q("[data-settings-scope-trigger]")).toBeNull();
    expect(page.main().textContent).toContain("Morning brief");
    expect(page.sent.filter((frame) => frame.machine !== undefined)).toEqual([]);
  });

  it("never shows this computer's routines in place of a chosen one that the home host cannot reach", async () => {
    const page = await open({ remoteRoutines: false, tasks: both() }, B.nodeId);
    expect(page.selected()).toBe("node-b");
    expect(page.q("[data-settings-scope-trigger]")?.textContent).toContain("Computer B");
    expect(page.main().textContent).toContain("This computer runs an older GOAT 2. Update it to see the routines on Computer B.");
    expect(page.container.textContent).not.toContain("Morning brief");
    expect(page.container.textContent).not.toContain("No routines on");
    expect(page.q("[data-routine-row]")).toBeNull();
    expect(page.sent.filter((frame) => frame.type.endsWith("_scheduled_task") || frame.type === "list_scheduled_tasks")).toEqual([]);
    await page.click(page.q("[data-settings-scope-trigger]"));
    await page.click(page.q('[data-settings-scope-option="node-a"]'));
    expect(page.main().textContent).toContain("Morning brief");
  });
});

describe("Changes go to the computer that owns the routine", () => {
  it("edits a paused routine in place and re-lists the new schedule without losing its runs", async () => {
    const tasks = computerTasks([morning()], [nightly("t1", {
      enabled: false, runCount: 7, lastRunStatus: "succeeded", lastRun: { threadId: "last" },
      boundThreadId: "bot", notificationPolicy: "important_updates",
    })]);
    const page = await open({ tasks });
    await page.click(page.q('[data-routine-filter="paused"]'));
    let form = await page.edit();
    expect(Object.fromEntries(new FormData(form))).toMatchObject({
      routineTitle: "Nightly build", routinePrompt: "Check Nightly build", intervalMinutes: "60", routineBot: "bot",
    });
    await fill(form, { routineTitle: "Discard" });
    await page.click([...form.querySelectorAll("button")].find((b) => b.textContent === "Cancel"));
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    await page.click(page.q('[data-routine-sidebar-item="node-b/t1"]'));
    form = await page.edit();
    expect(new FormData(form).get("routineTitle")).toBe("Nightly build");
    await fill(form, { routineTitle: "Release health", routinePrompt: "  ", intervalMinutes: "0" });
    await submit(form);
    expect(form.querySelectorAll('[aria-invalid="true"]')).toHaveLength(2);
    expect(page.updates()).toHaveLength(0);
    await fill(form, { routinePrompt: "List build failures", intervalMinutes: "45" });
    await submit(form);
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    const fields = { title: "Release health", prompt: "List build failures", schedule: { type: "interval", everyMs: 2_700_000 } };
    expect(page.updates()).toEqual([{
      type: "update_scheduled_task", scheduledTaskId: "t1", machine: B, reqId: expect.any(String),
      clientRequestId: expect.any(String), ...fields,
    }]);
    expect(page.main().textContent).toContain(fields.prompt);
    const again = await open({ tasks }, B.nodeId);
    await again.click(again.q('[data-routine-filter="paused"]'));
    expect(again.main().textContent).toContain(fields.title);
    expect(again.main().textContent).toContain("45");
    expect(tasks[B.nodeId]).toMatchObject([{ ...fields, runCount: 7, lastRun: { threadId: "last" }, enabled: false }]);
    expect(tasks[A.nodeId]).toEqual([morning()]);
  });

  it("clears the last webhook filter without resending credentials or changing the signature", async () => {
    const signature = { header: "X-Build", prefix: "HMAC ", encoding: "hex", secretSet: true, scheme: "hmac" };
    const schedule = { type: "webhook", signature, filters: [{ path: "body.branch", op: "equals", value: "main" }] };
    const page = await open({ tasks: computerTasks([task("hook", "Build notices", { webhookAuth: "hmac", webhookSignature: "set", schedule })]) });
    const form = await page.edit();
    expect(form.querySelector("input[type=password]")).toBeNull();
    expect(new FormData(form).get("webhookFilterValue-0")).toBe("main");
    await page.click(form.querySelector<HTMLButtonElement>("[data-webhook-remove-filter]"));
    await submit(form);
    expect(page.updates()[0]?.schedule).toEqual({ type: "webhook", signature, filters: [] });
  });

  it("keeps a draft through a fleet change and preserves typed filters on save", async () => {
    const fixed = [{ path: "body.retry", op: "equals", value: false }, { path: "body.count", op: "notEquals", value: 4 },
      { path: "body.label", op: "in", value: ["a,b"] }, { path: "body.release stage", op: "equals", value: "beta" }];
    const branch = { path: "body.branch", op: "equals", value: "main" };
    const schedule = { type: "webhook", filters: [...fixed, branch] };
    const page = await open({ tasks: computerTasks([task("hook", "Deploys", { schedule })]) });
    const form = await page.edit();
    await fill(form, { "webhookFilterValue-0": "release" });
    page.setB(B, "offline");
    await settle();
    expect(form.isConnected).toBe(true);
    await submit(form);
    expect(page.updates()[0]?.schedule).toEqual({ type: "webhook", filters: [...fixed, { ...branch, value: "release" }] });
  });

  it("preserves a remote webhook on a text-only edit and keeps refused edits open", async () => {
    const tasks = computerTasks([], [nightly("hook", { schedule: { type: "webhook" } })]);
    const page = await open({ tasks });
    const form = await page.edit();
    expect(form.querySelector('[name="intervalMinutes"]')).toBeNull();
    await fill(form, { routinePrompt: "Inspect event" });
    await act(async () => page.transport.close());
    expect(form.isConnected).toBe(true);
    await submit(form);
    expect(page.updates()).toHaveLength(0);
    await act(async () => page.reconnect());
    tasks[B.nodeId] = [];
    await submit(form);
    expect(form.querySelector('[role="alert"]')?.textContent).toContain("not found on node-b");
    expect(new FormData(form).get("routinePrompt")).toBe("Inspect event");
    expect(page.updates()[0]).toMatchObject({ scheduledTaskId: "hook", prompt: "Inspect event", machine: B });
    expect(page.updates()[0]).not.toHaveProperty("schedule");
  });

  it("pauses by the routine's own id, although both computers use the same id", async () => {
    const page = await open({ tasks: both("t1") });
    const row = page.q('[data-routines-computer="node-b"] [data-routine-row]');
    await page.click(row?.querySelector<HTMLElement>('[role="switch"]'));
    expect(page.sent.find((frame) => frame.type === "update_scheduled_task")).toMatchObject({ scheduledTaskId: "t1", enabled: false, machine: B });
    expect(page.q('[data-routines-computer="node-a"]')?.textContent).toContain("Morning brief");
  });

  it("opens a thread named by another computer's routine as that computer's thread", async () => {
    const createdBy = { kind: "agent", threadId: "thr_9", threadTitle: "Release" };
    const page = await open({ tasks: computerTasks([], [nightly("t2", { createdBy })]) }, B.nodeId);
    await page.click(page.main().querySelector<HTMLElement>("[data-routine-attribution] button"));
    expect(page.opened).toHaveLength(1);
    expect(page.opened[0]).toContain("node-b");
    expect(page.opened[0]).toContain("thr_9");
  });
});

describe("An empty list says which computer, and where the routines are", () => {
  it("names the computer and switches to the one that has routines in one click", async () => {
    const tasks = computerTasks(["1", "2", "3", "4"].map((n) => task("t" + n, "Routine " + n)));
    const page = await open({ tasks }, B.nodeId);
    expect(page.main().textContent).toContain("No routines on Computer B");
    const elsewhere = page.q('[data-routines-elsewhere="node-a"]');
    expect(elsewhere?.textContent).toContain("Computer A has 4 routines");
    await page.click(elsewhere?.matches("button") ? elsewhere : elsewhere?.querySelector<HTMLElement>("button"));
    expect(page.selected()).toBe("node-a");
    expect(page.main().textContent).toContain("Routine 4");
  });

  it("says one routine in the singular, and nothing about a computer that has none", async () => {
    const one = await open({ tasks: computerTasks([], [nightly("t1")]) }, A.nodeId);
    expect(one.main().textContent).toContain("No routines on Computer A");
    expect(one.main().textContent).toContain("Computer B has 1 routine");
    expect(one.main().textContent).not.toContain("1 routines");
    const none = await open({ tasks: computerTasks() }, A.nodeId);
    expect(none.main().textContent).toContain("No routines on Computer A");
    expect(none.q("[data-routines-elsewhere]")).toBeNull();
  });
});

describe("A computer that cannot answer never looks empty", () => {
  it("says the chosen computer is offline and asks it nothing", async () => {
    const page = await open({ bState: "offline", tasks: computerTasks([morning()]) }, B.nodeId);
    expect(page.main().textContent).toContain("Computer B is offline");
    expect(page.main().textContent).not.toContain("No routines on");
    expect(lists(page.sent, B.nodeId)).toHaveLength(0);
  });

  it("keeps the others' routines and names the offline computer when all are shown", async () => {
    const page = await open({ bState: "offline", tasks: computerTasks([morning()]) });
    expect(page.main().textContent).toContain("Morning brief");
    expect(page.q('[data-routines-unreached="node-b"]')?.textContent).toContain("Computer B is offline");
  });

  it("passes on that a computer needs an update", async () => {
    const page = await open({ bOutdated: true, tasks: computerTasks() }, B.nodeId);
    expect(page.main().textContent).toContain("Computer B runs an older GOAT 2");
    expect(page.main().textContent).not.toContain("No routines on");
  });

  it("claims nothing about a computer that did not answer when every other one is empty", async () => {
    const page = await open({ bState: "offline", tasks: computerTasks([], [nightly()]) });
    expect(page.container.textContent).toContain("No routines on the computers that answered");
    expect(page.container.textContent).not.toContain("No routines on any computer");
    expect(page.q('[data-routines-unreached="node-b"]')?.textContent).toContain("Computer B is offline");
    const all = await open({ tasks: computerTasks() });
    expect(all.main().textContent).toContain("No routines on any computer");
  });

  it("does not wait longer for a computer's bots than for its routines", async () => {
    vi.useFakeTimers();
    try {
      const page = await open({ botsNeverAnswer: true, tasks: both() });
      await act(async () => { await vi.advanceTimersByTimeAsync(COMPUTER_ANSWER_MS); });
      await settle();
      expect(page.main().textContent).toContain("Morning brief");
      expect(page.main().textContent).toContain("Nightly build");
    } finally { vi.useRealTimers(); }
  });
});

describe("What stays on the owning computer", () => {
  const appEvent = { schedule: { type: "app_event", provider: "github", connectionId: "conn-1", eventType: "issue_opened", config: {}, sameConversation: false } };

  it("offers an app event's attempts only where they can be read", async () => {
    const tasks = computerTasks([task("t1", "Triage here", appEvent)], [task("t2", "Triage there", appEvent)]);
    const page = await open({ tasks });
    expect(page.q('[data-routines-computer="node-a"] [data-app-event-attempts-open]')).toBeTruthy();
    expect(page.q('[data-routines-computer="node-b"] [data-routine-row]')).toBeTruthy();
    expect(page.q('[data-routines-computer="node-b"] [data-app-event-attempts-open]')).toBeNull();
  });

  it("says where team routines are instead of showing this computer's under another one", async () => {
    const page = await open({ tasks: both() }, B.nodeId);
    await page.click(page.q('[data-routines-surface-tab="team"]'));
    expect(page.q('[role="status"][data-team-routines-elsewhere]')?.textContent).toBe("Team routines show on the computer that keeps them");
    expect(page.sent.some((frame) => frame.type.includes("team_routine"))).toBe(false);
  });
});

describe("New routine for a bot", () => {
  it("finds the bot on its own computer, although every computer has a main bot with the same id", () => {
    const rows = [
      { botId: "goat", threadId: "thr_here", card: { machine: undefined } },
      { botId: "goat", threadId: "thr_there", card: { machine: B } },
    ] as never;
    expect(routineDraftThread(rows, "goat", null)).toBe("thr_here");
    expect(routineDraftThread(rows, "goat", "node-b")).toBe("thr_there");
    expect(routineDraftThread(rows, "goat", "node-c")).toBeNull();
    expect(routineDraftThread(rows, null, null)).toBeNull();
  });
});

async function fill(form: HTMLFormElement, values: Record<string, string>) {
  for (const [name, value] of Object.entries(values)) {
    const field = form.querySelector<HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement>('[name="' + name + '"]')!;
    const proto = field instanceof HTMLTextAreaElement ? HTMLTextAreaElement : field instanceof HTMLSelectElement ? HTMLSelectElement : HTMLInputElement;
    await act(async () => {
      Object.getOwnPropertyDescriptor(proto.prototype, "value")!.set!.call(field, value);
      field.dispatchEvent(new Event(field instanceof HTMLSelectElement ? "change" : "input", { bubbles: true }));
    });
  }
}

async function submit(form: HTMLFormElement) {
  await act(async () => { form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
  await settle();
}

describe("What changes while the page is open", () => {
  it("keeps the chosen computer when the home host stops reaching it", async () => {
    const page = await open({ tasks: both() }, B.nodeId);
    expect(page.main().textContent).toContain("Nightly build");
    page.setReach(false);
    await settle();
    expect(page.main().textContent).toContain("Update it to see the routines on Computer B.");
    expect(page.container.textContent).not.toContain("Morning brief");
    expect(page.q("[data-routine-row]")).toBeNull();
  });

  it("does not turn to this computer when the chosen one leaves the fleet", async () => {
    const page = await open({ tasks: both() }, B.nodeId);
    page.setB(null);
    await settle();
    expect(page.selected()).toBe("node-b");
    expect(page.container.textContent).not.toContain("Morning brief");
    expect(page.q("[data-routine-row]")).toBeNull();
  });

  it("links to a computer by its new name", async () => {
    const page = await open({ tasks: computerTasks([], [nightly()]) }, A.nodeId);
    expect(page.q('[data-routines-elsewhere="node-b"]')?.textContent).toContain("Computer B has 1 routine");
    page.setB({ ...B, name: "Studio" });
    await settle();
    expect(page.q('[data-routines-elsewhere="node-b"]')?.textContent).toContain("Studio has 1 routine");
  });

  it("marks the counts as a minimum while a computer has not answered", async () => {
    const page = await open({ tasks: both() });
    const counts = () => [page.q('[data-routines-sidebar-count="all"]')?.textContent, page.q('[data-routine-filter="all"]')?.textContent];
    expect(counts()).toEqual(["2", "All (2)"]);
    page.setB(B, "offline");
    await settle();
    expect(counts()).toEqual(["1+", "All (1+)"]);
  });
});

describe("New routine on another computer", () => {
  it("never makes a drafted routine on a computer the person did not choose", async () => {
    const page = await open({ tasks: computerTasks([morning()]) });
    await page.click(page.q("[data-routines-sidebar-new]"));
    const form = () => page.main().querySelector("form")!;
    await fill(form(), { routineComputer: "node-b", routineTitle: "Release check", routinePrompt: "Check the release" });
    page.setB(B, "offline");
    await settle();
    expect(form().querySelector<HTMLInputElement>('[name="routineTitle"]')?.value).toBe("Release check");
    expect(form().querySelector<HTMLSelectElement>('[name="routineComputer"]')?.selectedOptions[0]?.textContent).toBe("Computer B");
    expect(form().querySelector('[data-routine-computer-gone]')?.textContent).toBe("Computer B can't take a new routine right now. Choose a computer.");
    await submit(form());
    expect(page.sent.filter((frame) => frame.type === "create_scheduled_task")).toEqual([]);
    await fill(form(), { routineComputer: "node-a" });
    expect(form().querySelector('[data-routine-computer-gone]')).toBeNull();
    await submit(form());
    const made = page.sent.filter((frame) => frame.type === "create_scheduled_task");
    expect(made).toHaveLength(1);
    expect(made[0]?.machine).toBeUndefined();
  });

  it("refuses a computer the store does not have instead of using another", async () => {
    const host = makeHost({ tasks: computerTasks() });
    const here = { nodeId: A.nodeId, name: A.name, ref: A, isLocal: true, online: true, state: "online" } as never;
    const store = createComputersRoutinesStore(host.client, [here]);
    const result = await store.createRoutine({ computerId: "node-b", title: "x", prompt: "y", enabled: true, schedule: { type: "interval", everyMs: 3_600_000 }, notificationPolicy: "all_runs", boundThreadId: null } as never);
    expect(result.ok).toBe(false);
    expect(host.sent.filter((frame) => frame.type === "create_scheduled_task")).toEqual([]);
    host.client.close();
  });

  it("creates it there, and offers no trigger whose secret would have to cross", async () => {
    const page = await open({ tasks: computerTasks() }, B.nodeId);
    await page.click(page.q("[data-routines-sidebar-new]"));
    const form = page.main().querySelector("form")!;
    expect(form.textContent).toContain("Computer B");
    expect([...form.querySelectorAll('[role="radio"]')].map((radio) => radio.textContent).join()).not.toMatch(/webhook|app event/i);
    await fill(form, { routineTitle: "Release check", routinePrompt: "Check the release" });
    await submit(form);
    expect(page.sent.find((frame) => frame.type === "create_scheduled_task")).toMatchObject({ title: "Release check", machine: B });
  });
});
