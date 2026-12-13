// @vitest-environment jsdom
// #5893: a person clears a task the bot started (a failed one included) from the bot's Tasks list: the row's context menu
// opens the shell's menu for it (app/useTaskRowMenu.ts), and a ledger row whose worker is archived here leaves the list.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { BotWorkRow } from "@goat2/contracts-rs";
import type { ThreadCard } from "../../host/wire.ts";
import { liveBotWorkRows } from "../../bot-home/botActivity.ts";
import { BotOverviewTasks } from "./BotOverviewTasks.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
});

function render(node: ReturnType<typeof createElement>): HTMLElement {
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

const task = (id: string, patch: Partial<ThreadCard> = {}): ThreadCard =>
  ({
    id,
    kind: "worker",
    title: `Task ${id}`,
    projectId: null,
    botId: "main",
    parent: { threadId: "t-bot", byItemId: `i-${id}` },
    engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "m" }, runtimeMode: "full-access", cwd: "/repo" },
    engineRef: null,
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: "",
    children: { running: 0, total: 0 },
    followUpMode: "steer",
    archivedAt: null,
    updatedAt: "2026-12-13T08:10:00Z",
    epoch: "e1",
    appliedSeq: 1,
    cardSeq: 1,
    ...patch,
  }) as ThreadCard;

const row = (threadId: string, patch: Partial<BotWorkRow> = {}): BotWorkRow =>
  ({ workKey: threadId, threadId, title: "PR #5890 simulator evidence", state: "working", since: "2026-12-13T08:10:00Z", machine: null, ...patch }) as BotWorkRow;

function rightClick(host: HTMLElement, key: string): MouseEvent {
  const button = host.querySelector<HTMLButtonElement>(`button[data-task="${key}"]`);
  expect(button).not.toBeNull();
  const event = new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 10, clientY: 20 });
  act(() => {
    button!.dispatchEvent(event);
  });
  return event;
}

describe("bot task cleanup (#5893)", () => {
  it("opens the row menu of a failed task and of a running one, saying which runs", () => {
    const onTaskMenu = vi.fn();
    const host = render(
      createElement(BotOverviewTasks, {
        tasks: [
          task("fail-1", { status: "failed", title: "PR #5890 simulator evidence" }),
          task("run-1", { status: "running", activeRunId: "r1", activeRunStartedAt: "2026-12-13T08:59:00Z" }),
        ],
        now: new Date("2026-12-13T09:00:00Z"),
        onOpenTask: vi.fn(),
        onTaskMenu,
      }),
    );
    expect(rightClick(host, "fail-1").defaultPrevented).toBe(true);
    rightClick(host, "run-1");
    expect(onTaskMenu.mock.calls).toEqual([
      ["fail-1", false, { x: 10, y: 20 }],
      ["run-1", true, { x: 10, y: 20 }],
    ]);
  });

  it("opens the menu from the keyboard (Shift+F10) and holds a task with a live run as running", () => {
    const onTaskMenu = vi.fn();
    const host = render(
      createElement(BotOverviewTasks, {
        tasks: [task("ask-1", { status: "needs_you", activeRunId: "r2" })],
        now: new Date("2026-12-13T09:00:00Z"),
        onOpenTask: vi.fn(),
        onTaskMenu,
      }),
    );
    const button = host.querySelector<HTMLButtonElement>('button[data-task="ask-1"]')!;
    act(() => {
      button.dispatchEvent(new KeyboardEvent("keydown", { key: "F10", shiftKey: true, bubbles: true, cancelable: true }));
    });
    expect(onTaskMenu).toHaveBeenCalledWith("ask-1", true, expect.objectContaining({ x: expect.any(Number), y: expect.any(Number) }));
  });

  it("leaves the browser's menu alone when the list offers none", () => {
    const host = render(createElement(BotOverviewTasks, { tasks: [task("fail-1", { status: "failed" })], now: new Date(), onOpenTask: vi.fn() }));
    expect(rightClick(host, "fail-1").defaultPrevented).toBe(false);
  });

  it("drops the ledger row of a worker archived here, and keeps it once unarchived", () => {
    const rows = [row("t-dead"), row("t-live", { title: "Docs" })];
    const archived = { "t-dead": task("t-dead", { archivedAt: "2026-12-13T08:20:00Z" }), "t-live": task("t-live") };
    expect(liveBotWorkRows(rows, archived)?.map((r) => r.threadId)).toEqual(["t-live"]);
    expect(liveBotWorkRows(rows, { "t-dead": task("t-dead") })).toBe(rows);
    // A remote worker's card lives under its machine-scoped key and matches only the row of its machine.
    const remote = [row("t-r", { machine: "Mac Studio" }), row("t-r", { machine: "Build Linux", workKey: "other" })];
    const remoteCards = { "peer-1:t-r": task("t-r", { archivedAt: "2026-12-13T08:20:00Z", machine: { nodeId: "peer-1", name: "Mac Studio" } }) };
    expect(liveBotWorkRows(remote, remoteCards)?.map((r) => r.machine)).toEqual(["Build Linux"]);
    expect(liveBotWorkRows(undefined, archived)).toBeUndefined();
    const host = render(
      createElement(BotOverviewTasks, {
        tasks: [],
        work: liveBotWorkRows(rows, archived),
        now: new Date("2026-12-13T09:00:00Z"),
        onOpenTask: vi.fn(),
      }),
    );
    expect([...host.querySelectorAll("[data-task-ledger]")].map((e) => e.getAttribute("data-task-ledger"))).toEqual(["t-live"]);
  });
});
