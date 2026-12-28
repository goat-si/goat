// @vitest-environment jsdom
// Routines on every computer (#7636): the computer picker, routines grouped by computer, changes that go to the computer
// that owns the routine, an empty list that names its computer and points at the one that has routines, and an offline or
// older computer that says so instead of looking empty.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import type { ClientFrame, FleetSnapshot, HostFrame, MachineRef } from "@goat2/contracts-rs";
import { HostClient } from "../../host/client.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import { memoryStorage } from "../../host/outbox.ts";
import type { ConnectionState, Transport } from "../../host/transport.ts";
import { RoutinesMode } from "./RoutinesMode.tsx";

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

interface World {
  readonly tasks: Record<string, Task[]>;
  readonly bState?: "online" | "offline";
  /** false: the home host is an older one that forwards no routine frame. */
  readonly remoteRoutines?: boolean;
  /** Computer B runs an older GOAT 2. */
  readonly bOutdated?: boolean;
  readonly bots?: readonly Record<string, unknown>[];
}

function makeHost(world: World) {
  const frameCbs = new Set<(frame: HostFrame) => void>();
  const stateCbs = new Set<(state: ConnectionState) => void>();
  const sent: Sent[] = [];
  const emit = (frame: unknown) => queueMicrotask(() => { for (const cb of [...frameCbs]) cb(frame as HostFrame); });
  const fleet = {
    machines: [
      { status: { machine: A, state: "online", path: null, directRoute: null, lastSeenAt: null }, cached: false },
      { status: { machine: B, state: world.bState ?? "online", path: null, directRoute: null, lastSeenAt: "2026-12-08T00:00:00.000Z" }, cached: false },
    ],
  } as unknown as FleetSnapshot;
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
        emit({
          type: "host_status", subId: (frame as { subId: string }).subId,
          pressure: { level: "ok", since: "2026-12-08T00:00:00.000Z", reasons: [] },
          disk: { level: "ok", availableBytes: 1, totalBytes: 2 }, admission: { running: 0, waiting: 0, maxRuns: null },
          remoteSettings: true, remoteBots: true, ...(world.remoteRoutines === false ? {} : { remoteRoutines: true }),
        });
        return;
      }
      if (frame.type === "subscribe_fleet") return emit({ type: "fleet", subId: (frame as { subId: string }).subId, snapshot: fleet });
      const node = frame.machine?.nodeId ?? A.nodeId;
      const tasks = world.tasks[node] ?? [];
      if (node === B.nodeId && world.bOutdated && frame.type !== "list_bots") {
        return fail("remote_outdated", "Computer B runs an older GOAT 2; update it to manage its routines from this machine");
      }
      const found = tasks.find((item) => item.scheduledTaskId === frame.scheduledTaskId);
      switch (frame.type) {
        case "list_scheduled_tasks": return ok({ scheduledTasks: tasks });
        case "list_bots": return ok({ bots: node === B.nodeId ? world.bots ?? [] : [] });
        case "update_scheduled_task": {
          if (!found) return fail("scheduled_task_not_found", "not found on " + node);
          Object.assign(found, { enabled: (frame as { enabled?: boolean }).enabled ?? found.enabled });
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
  return { client: new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" }), transport, sent };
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
        <RoutinesMode
          top={null}
          rail={null}
          selectedMachineId={machine}
          onSelectMachine={(next: string | null) => { machine = next; void render(); }}
          onOpenThread={(id) => opened.push(id)}
        />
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
  return { ...host, container, q, main, click, opened, selected: () => machine };
}

const lists = (sent: readonly Sent[], nodeId: string | null) =>
  sent.filter((frame) => frame.type === "list_scheduled_tasks" && (frame.machine?.nodeId ?? null) === nodeId);

describe("Routines computer picker", () => {
  it("shows every computer's routines grouped under the computer that runs them", async () => {
    const page = await open({ tasks: { [A.nodeId]: [task("t1", "Morning brief")], [B.nodeId]: [task("t1", "Nightly build")] } });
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
    const page = await open({ tasks: { [A.nodeId]: [task("t1", "Morning brief")], [B.nodeId]: [task("t2", "Nightly build")] } }, B.nodeId);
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
    const page = await open({ remoteRoutines: false, tasks: { [A.nodeId]: [task("t1", "Morning brief")], [B.nodeId]: [task("t2", "Nightly build")] } }, B.nodeId);
    expect(page.q("[data-settings-scope-trigger]")).toBeNull();
    expect(page.main().textContent).toContain("Morning brief");
    expect(page.sent.filter((frame) => frame.machine !== undefined)).toEqual([]);
  });
});

describe("Changes go to the computer that owns the routine", () => {
  it("pauses by the routine's own id, although both computers use the same id", async () => {
    const page = await open({ tasks: { [A.nodeId]: [task("t1", "Morning brief")], [B.nodeId]: [task("t1", "Nightly build")] } });
    const row = page.q('[data-routines-computer="node-b"] [data-routine-row]');
    await page.click(row?.querySelector<HTMLElement>('[role="switch"]'));
    expect(page.sent.find((frame) => frame.type === "update_scheduled_task")).toMatchObject({ scheduledTaskId: "t1", enabled: false, machine: B });
    expect(page.q('[data-routines-computer="node-a"]')?.textContent).toContain("Morning brief");
  });

  it("opens a thread named by another computer's routine as that computer's thread", async () => {
    const page = await open({ tasks: { [A.nodeId]: [], [B.nodeId]: [task("t2", "Nightly build", { createdBy: { kind: "agent", threadId: "thr_9", threadTitle: "Release" } })] } }, B.nodeId);
    await page.click(page.main().querySelector<HTMLElement>("[data-routine-attribution] button"));
    expect(page.opened).toHaveLength(1);
    expect(page.opened[0]).toContain("node-b");
    expect(page.opened[0]).toContain("thr_9");
  });
});

describe("An empty list says which computer, and where the routines are", () => {
  it("names the computer and switches to the one that has routines in one click", async () => {
    const page = await open({ tasks: { [A.nodeId]: ["1", "2", "3", "4"].map((n) => task("t" + n, "Routine " + n)), [B.nodeId]: [] } }, B.nodeId);
    expect(page.main().textContent).toContain("No routines on Computer B");
    const elsewhere = page.q('[data-routines-elsewhere="node-a"]');
    expect(elsewhere?.textContent).toContain("Computer A has 4 routines");
    await page.click(elsewhere?.matches("button") ? elsewhere : elsewhere?.querySelector<HTMLElement>("button"));
    expect(page.selected()).toBe("node-a");
    expect(page.main().textContent).toContain("Routine 4");
  });

  it("says one routine in the singular, and nothing about a computer that has none", async () => {
    const one = await open({ tasks: { [A.nodeId]: [], [B.nodeId]: [task("t1", "Nightly build")] } }, A.nodeId);
    expect(one.main().textContent).toContain("No routines on Computer A");
    expect(one.main().textContent).toContain("Computer B has 1 routine");
    expect(one.main().textContent).not.toContain("1 routines");
    const none = await open({ tasks: { [A.nodeId]: [], [B.nodeId]: [] } }, A.nodeId);
    expect(none.main().textContent).toContain("No routines on Computer A");
    expect(none.q("[data-routines-elsewhere]")).toBeNull();
  });
});

describe("A computer that cannot answer never looks empty", () => {
  it("says the chosen computer is offline and asks it nothing", async () => {
    const page = await open({ bState: "offline", tasks: { [A.nodeId]: [task("t1", "Morning brief")], [B.nodeId]: [] } }, B.nodeId);
    expect(page.main().textContent).toContain("Computer B is offline");
    expect(page.main().textContent).not.toContain("No routines on");
    expect(lists(page.sent, B.nodeId)).toHaveLength(0);
  });

  it("keeps the others' routines and names the offline computer when all are shown", async () => {
    const page = await open({ bState: "offline", tasks: { [A.nodeId]: [task("t1", "Morning brief")], [B.nodeId]: [] } });
    expect(page.main().textContent).toContain("Morning brief");
    expect(page.q('[data-routines-unreached="node-b"]')?.textContent).toContain("Computer B is offline");
  });

  it("passes on that a computer needs an update", async () => {
    const page = await open({ bOutdated: true, tasks: { [A.nodeId]: [], [B.nodeId]: [] } }, B.nodeId);
    expect(page.main().textContent).toContain("Computer B runs an older GOAT 2");
    expect(page.main().textContent).not.toContain("No routines on");
  });
});

describe("New routine on another computer", () => {
  it("creates it there, and offers no trigger whose secret would have to cross", async () => {
    const page = await open({ tasks: { [A.nodeId]: [], [B.nodeId]: [] } }, B.nodeId);
    await page.click(page.q("[data-routines-sidebar-new]"));
    const form = page.main().querySelector("form")!;
    expect(form.textContent).toContain("Computer B");
    expect([...form.querySelectorAll('[role="radio"]')].map((radio) => radio.textContent).join()).not.toMatch(/webhook|app event/i);
    const type = (name: string, value: string) => {
      const field = form.querySelector<HTMLInputElement | HTMLTextAreaElement>('[name="' + name + '"]')!;
      const proto = field instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
      Object.getOwnPropertyDescriptor(proto, "value")!.set!.call(field, value);
      field.dispatchEvent(new Event("input", { bubbles: true }));
    };
    await act(async () => { type("routineTitle", "Release check"); type("routinePrompt", "Check the release"); });
    await act(async () => { form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
    await settle();
    expect(page.sent.find((frame) => frame.type === "create_scheduled_task")).toMatchObject({ title: "Release check", machine: B });
  });
});
