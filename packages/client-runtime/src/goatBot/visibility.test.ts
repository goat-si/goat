import {
  ChannelChildWorkId,
  EnvironmentId,
  ThreadId,
  type BotRemoteWork,
  type BotThreadRow,
} from "@goat2/contracts";
import { describe, expect, it } from "vite-plus/test";

import { scopeThreadRef, scopedThreadKey } from "../environment/scoped.ts";
import { resolveRemoteBotWork } from "./remoteWork.ts";
import {
  goatBotListedWork,
  goatBotObservationThreadKeys,
  type GoatBotVisibilityThread,
  type GoatBotWorkRef,
} from "./visibility.ts";

const HOME = EnvironmentId.make("environment-home");
const REMOTE = EnvironmentId.make("environment-remote");

type Via = "thread_launch" | "create_threads" | "ssh_thread_launch" | "delegate_task";

function thread(
  id: string,
  options: {
    readonly environmentId?: EnvironmentId;
    readonly subagentOf?: string;
    readonly launchedBy?: string;
    readonly launcherEnvironment?: EnvironmentId;
    readonly via?: Via;
    readonly promoted?: boolean;
    readonly workKind?: "coding" | "chore";
    readonly worktreePath?: string;
  } = {},
): GoatBotVisibilityThread {
  return {
    environmentId: options.environmentId ?? HOME,
    id: ThreadId.make(id),
    worktreePath: options.worktreePath ?? null,
    lineage: {
      parentThreadId: options.subagentOf === undefined ? null : ThreadId.make(options.subagentOf),
      relationshipToParent: options.subagentOf === undefined ? null : "subagent",
    },
    source:
      options.launchedBy === undefined
        ? {}
        : {
            launchedBy: {
              kind: options.promoted === true ? "promotion" : "launch",
              threadId: ThreadId.make(options.launchedBy),
              environmentId: options.launcherEnvironment ?? null,
              via: options.via ?? "thread_launch",
              ...(options.workKind === undefined ? {} : { workKind: options.workKind }),
            },
          },
  };
}

const NOW = "2026-11-09T00:00:00.000Z";

function launchRow(
  id: string,
  workKind: "coding" | "chore" | undefined,
  environmentId = HOME,
): BotThreadRow {
  return {
    kind: "coding",
    taskId: "channel-task:a" as never,
    environmentId,
    threadId: ThreadId.make(id),
    state: "bound",
    lastActivityAt: NOW,
    ...(workKind === undefined ? {} : { workKind }),
  };
}

function taskRow(worker?: { readonly id: string; readonly environmentId?: EnvironmentId }) {
  return {
    kind: "task",
    task: {
      taskId: "channel-task:a" as never,
      title: "Stop the port 3774 server",
      status: "running",
      updatedAt: NOW,
    },
    view: { taskId: "channel-task:a" as never, pinnedAt: null, doneAt: null, readThrough: null },
    lastActivityAt: NOW,
    unread: false,
    mainMessagesSinceQuiet: 0,
    ...(worker === undefined
      ? {}
      : {
          worker: {
            environmentId: worker.environmentId ?? HOME,
            threadId: ThreadId.make(worker.id),
          },
        }),
  } as BotThreadRow;
}

const key = (id: string, environmentId = HOME) =>
  scopedThreadKey(scopeThreadRef(environmentId, ThreadId.make(id)));

const hidden = (
  threads: ReadonlyArray<GoatBotVisibilityThread>,
  rows?: ReadonlyArray<BotThreadRow>,
) => {
  const listedWork: ReadonlyArray<GoatBotWorkRef> | undefined =
    rows === undefined ? undefined : goatBotListedWork(rows);
  return [...goatBotObservationThreadKeys({ threads, ...(listedWork ? { listedWork } : {}) })]
    .filter((entry) => threads.some((t) => key(t.id, t.environmentId) === entry))
    .toSorted();
};

const SESSION = "goat-bot-session:conversation";

describe("goatBotObservationThreadKeys", () => {
  it("hides GOAT 2 bot sessions, their subagents and their coding work", () => {
    const session = thread("thr_123");
    const coding = thread("coding", { subagentOf: "thr_123" });
    const threads = [{ ...session, source: { ...session.source, botSession: true } }, thread("child", { subagentOf: "thr_123" }), { ...coding, source: { ...coding.source, botWorkKind: "coding" } }, thread("person")];
    expect(hidden(threads)).toEqual([key("thr_123"), key("child"), key("coding")].toSorted());
  });

  it("hides session threads by their id prefix only", () => {
    expect(hidden([thread(SESSION), thread("not-goat-bot-session:x")])).toEqual([key(SESSION)]);
  });

  it("regression GB-W-01: hides the main bot's and member bots' conversation threads by id", () => {
    const threads = [
      thread("channel-bot:main"),
      thread("channel-member-bot:member"),
      thread("channel-bot-ish"),
      thread("member-observer", { subagentOf: "channel-member-bot:member" }),
    ];
    expect(hidden(threads)).toEqual(
      [
        key("channel-bot:main"),
        key("channel-member-bot:member"),
        key("member-observer"),
      ].toSorted(),
    );
  });

  it("hides a chore and the coding the bot launched, with their subagents", () => {
    const threads = [
      thread(SESSION),
      thread("channel-child-work:chore", { launchedBy: SESSION, workKind: "chore" }),
      thread("chore-subagent", { subagentOf: "channel-child-work:chore" }),
      thread("channel-child-work:coding", { launchedBy: SESSION, workKind: "coding" }),
    ];
    const rows = [
      taskRow(),
      launchRow("channel-child-work:chore", "chore"),
      launchRow("channel-child-work:coding", "coding"),
    ];
    expect(hidden(threads, rows)).toEqual(
      [
        key(SESSION),
        key("channel-child-work:chore"),
        key("chore-subagent"),
        key("channel-child-work:coding"),
      ].toSorted(),
    );
  });

  it("regression: hides a chore by its own record before the bot's rows load and after they leave it out", () => {
    const threads = [
      thread("channel-child-work:chore", { launchedBy: SESSION, workKind: "chore" }),
      thread("chore-task", { launchedBy: "channel-child-work:chore", via: "delegate_task" }),
    ];
    const all = [key("channel-child-work:chore"), key("chore-task")].toSorted();
    // Not loaded yet, loaded without its row (its task retired), and listed.
    expect(hidden(threads)).toEqual(all);
    expect(hidden(threads, [taskRow()])).toEqual(all);
    expect(hidden(threads, [launchRow("channel-child-work:chore", "chore")])).toEqual(all);
  });

  it("hides bot work by the thread's own kind, coding and kinds this client does not know included", () => {
    const withKind = (
      id: string,
      botWorkKind: string,
      options: Parameters<typeof thread>[1] = {},
    ): GoatBotVisibilityThread => {
      const base = thread(id, options);
      return { ...base, source: { ...base.source, botWorkKind } };
    };
    const threads = [
      withKind("general-launch", "general", { launchedBy: SESSION, worktreePath: "/wt/general" }),
      thread("general-subagent", { subagentOf: "general-launch" }),
      withKind("coding-launch", "coding", { launchedBy: SESSION, worktreePath: "/wt/coding" }),
      // A kind a newer host writes still names a bot's work, as web reads it.
      withKind("newer-launch", "review", { launchedBy: SESSION, worktreePath: "/wt/newer" }),
      withKind("promoted-general", "general", { launchedBy: SESSION, promoted: true }),
    ];
    expect(hidden(threads)).toEqual(
      [key("general-launch"), key("general-subagent"), key("coding-launch"), key("newer-launch")].toSorted(),
    );
  });

  it("regression: hides a bot launch recorded before work kinds, in a worktree or not", () => {
    const threads = [
      thread("channel-child-work:old-chore", { launchedBy: SESSION }),
      thread("channel-child-work:old-coding", { launchedBy: SESSION, worktreePath: "/wt/old" }),
      thread("old-launch", { launchedBy: SESSION }),
      // A person's launch with the same shape stays theirs.
      thread("person-launch", { launchedBy: "person", worktreePath: "/wt/person" }),
    ];
    const all = [
      key("channel-child-work:old-chore"),
      key("channel-child-work:old-coding"),
      key("old-launch"),
    ].toSorted();
    expect(hidden(threads)).toEqual(all);
    expect(hidden(threads, [taskRow()])).toEqual(all);
  });

  it("hides a task's worker by its id in every environment, with its subagents", () => {
    const threads = [
      thread("channel-worker:a"),
      thread("channel-worker:a", { environmentId: REMOTE }),
      thread("worker-subagent", { subagentOf: "channel-worker:a" }),
    ];
    expect(hidden(threads, [taskRow({ id: "channel-worker:a" })])).toEqual(
      [key("channel-worker:a"), key("channel-worker:a", REMOTE), key("worker-subagent")].toSorted(),
    );
  });

  it("regression: hides a task's worker by its id before rows load, after its task retires, and for Slack", () => {
    const threads = [
      thread("channel-worker:a"),
      thread("remote-channel-worker:b"),
      // A child whose worker is not loaded on this client is still known by the worker's id.
      thread("worker-task", { launchedBy: "channel-worker:elsewhere", via: "delegate_task" }),
    ];
    const all = [
      key("channel-worker:a"),
      key("remote-channel-worker:b"),
      key("worker-task"),
    ].toSorted();
    expect(hidden(threads)).toEqual(all);
    expect(hidden(threads, [taskRow()])).toEqual(all);
  });

  it("keeps a worker or chore the user promoted to top level visible", () => {
    const threads = [
      thread("channel-worker:promoted", { launchedBy: SESSION, promoted: true }),
      thread("promoted-worker-task", {
        launchedBy: "channel-worker:promoted",
        via: "delegate_task",
      }),
      thread("promoted-worker-subagent", { subagentOf: "channel-worker:promoted" }),
      thread("channel-child-work:promoted", { launchedBy: SESSION, promoted: true }),
    ];
    expect(hidden(threads)).toEqual([]);
  });

  it("matches a listed launch only in the environment the row names", () => {
    const threads = [
      thread("channel-child-work:chore", {
        environmentId: REMOTE,
        // A person's launch, so only the row could hide it.
        launchedBy: "person",
        worktreePath: "/wt/chore",
      }),
    ];
    expect(hidden(threads, [launchRow("channel-child-work:chore", "chore")])).toEqual([]);
  });

  it("hides subagents below a session", () => {
    const threads = [
      thread(SESSION),
      thread("observer", { subagentOf: SESSION }),
      thread("nested", { subagentOf: "observer" }),
    ];
    expect(hidden(threads)).toEqual([key(SESSION), key("observer"), key("nested")].toSorted());
  });

  it("follows delegated launches to another machine that has no parent lineage", () => {
    const threads = [
      thread(SESSION),
      thread("remote-task", {
        environmentId: REMOTE,
        launchedBy: SESSION,
        launcherEnvironment: HOME,
        via: "delegate_task",
      }),
      thread("remote-nested", {
        environmentId: REMOTE,
        launchedBy: "remote-task",
        via: "delegate_task",
      }),
    ];
    expect(hidden(threads)).toEqual(
      [key(SESSION), key("remote-task", REMOTE), key("remote-nested", REMOTE)].toSorted(),
    );
  });

  it("recognizes a delegating session that is not loaded on this client", () => {
    const threads = [
      thread("remote-task", {
        environmentId: REMOTE,
        launchedBy: SESSION,
        launcherEnvironment: HOME,
        via: "delegate_task",
      }),
    ];
    expect(hidden(threads)).toEqual([key("remote-task", REMOTE)]);
  });

  it("hides coding work a session launched with everything below it", () => {
    const threads = [
      thread(SESSION),
      thread("worktree", { launchedBy: SESSION, via: "thread_launch" }),
      thread("ssh-work", { launchedBy: SESSION, via: "ssh_thread_launch", workKind: "coding" }),
      thread("worktree-task", { launchedBy: "worktree", via: "delegate_task" }),
      thread("worktree-subagent", { subagentOf: "worktree" }),
    ];
    expect(hidden(threads, [taskRow()])).toEqual(
      [key(SESSION), key("worktree"), key("ssh-work"), key("worktree-task"), key("worktree-subagent")].toSorted(),
    );
  });

  it("stops at a thread the user promoted to top level, even when a row lists it", () => {
    const threads = [
      thread(SESSION),
      thread("promoted", { launchedBy: SESSION, promoted: true }),
      thread("promoted-task", { launchedBy: "promoted", via: "delegate_task" }),
    ];
    expect(hidden(threads, [launchRow("promoted", "chore")])).toEqual([key(SESSION)]);
  });

  it("leaves every child of a person's thread to today's folding", () => {
    const threads = [
      thread("user-thread"),
      thread("task", {
        subagentOf: "user-thread",
        launchedBy: "user-thread",
        via: "delegate_task",
      }),
      thread("launched", { launchedBy: "user-thread" }),
      thread("fork"),
    ];
    expect(hidden(threads)).toEqual([]);
  });

  it("does not carry a session's children to the same id in another environment", () => {
    const threads = [
      thread(SESSION),
      thread("observer", { subagentOf: SESSION }),
      thread("observer", {
        environmentId: REMOTE,
        launchedBy: "user-thread",
        via: "delegate_task",
      }),
    ];
    expect(hidden(threads)).toEqual([key(SESSION), key("observer")].toSorted());
  });

  it("ends on launch loops from copied databases without hiding them", () => {
    const loop = [
      thread("a", { launchedBy: "b", via: "delegate_task" }),
      thread("b", { launchedBy: "a", via: "delegate_task" }),
    ];
    expect(hidden(loop)).toEqual([]);
    expect(
      hidden(
        [...loop, thread("c", { subagentOf: SESSION }), thread(SESSION)].concat(
          thread("a2", { launchedBy: "c", via: "delegate_task" }),
          thread("b2", { launchedBy: "a2", via: "delegate_task" }),
        ),
      ),
    ).toEqual([key(SESSION), key("a2"), key("b2"), key("c")].toSorted());
  });
});

const BOX = EnvironmentId.make("environment-box");
const WORKER = "channel-worker:task-a";

function remoteItem(
  options: {
    readonly id?: string;
    readonly threadId?: string | null;
    readonly environmentId?: EnvironmentId | null;
    readonly workKind?: "coding" | "chore" | null;
    readonly state?: BotRemoteWork["state"];
  } = {},
): BotRemoteWork {
  return {
    childWorkId: ChannelChildWorkId.make(options.id ?? "cw-remote"),
    taskId: "channel-task:a" as never,
    callerThreadId: ThreadId.make(WORKER),
    host: "box",
    state: options.state ?? "bound",
    lastActivityAt: NOW,
    ...(options.threadId === null
      ? {}
      : { threadId: ThreadId.make(options.threadId ?? "remote-chore") }),
    ...(options.environmentId === null ? {} : { environmentId: options.environmentId ?? BOX }),
    ...(options.workKind === null ? {} : { workKind: options.workKind ?? "chore" }),
  };
}

/** The destination's own record of the launch, as goat_ssh_thread_launch forwards it. */
const remoteChore = (
  id = "remote-chore",
  options: {
    readonly environmentId?: EnvironmentId;
    /** null: a destination that never recorded one. */
    readonly workKind?: "coding" | "chore" | null;
    readonly launcherEnvironment?: EnvironmentId;
    readonly launchedBy?: string;
    readonly via?: Via;
    readonly promoted?: boolean;
  } = {},
) =>
  thread(id, {
    environmentId: options.environmentId ?? BOX,
    launchedBy: options.launchedBy ?? WORKER,
    launcherEnvironment: options.launcherEnvironment ?? HOME,
    via: options.via ?? "ssh_thread_launch",
    ...(options.workKind === null ? {} : { workKind: options.workKind ?? "chore" }),
    ...(options.promoted === true ? { promoted: true } : {}),
  });

const hiddenRemote = (threads: ReadonlyArray<GoatBotVisibilityThread>) =>
  [...goatBotObservationThreadKeys({ threads, listedWork: goatBotListedWork([taskRow()]) })]
    .filter((entry) => threads.some((t) => key(t.id, t.environmentId) === entry))
    .toSorted();

describe("GOAT Bot work on another machine", () => {
  it("regression: hides a chore by the destination's own record, listed or not, reachable or not", () => {
    const threads = [
      remoteChore(),
      thread("chore-subagent", { environmentId: BOX, subagentOf: "remote-chore" }),
    ];
    expect(hiddenRemote(threads)).toEqual(
      [key("remote-chore", BOX), key("chore-subagent", BOX)].toSorted(),
    );
    // Any bot's chore leaves the list, whichever launcher, machine or route it names.
    for (const shell of [
      remoteChore("remote-chore", { launchedBy: "channel-worker:other" }),
      remoteChore("remote-chore", { launcherEnvironment: REMOTE }),
      remoteChore("remote-chore", { via: "thread_launch" }),
    ]) {
      expect(hiddenRemote([shell])).toEqual([key("remote-chore", BOX)]);
    }
  });

  it("hides coding and work the destination never classified by the bot's launch record", () => {
    expect(hiddenRemote([remoteChore("remote-chore", { workKind: null })])).toEqual([key("remote-chore", BOX)]);
    expect(hiddenRemote([remoteChore("remote-chore", { workKind: "coding" })])).toEqual([key("remote-chore", BOX)]);
    // A person's launch to another machine stays theirs.
    expect(hiddenRemote([remoteChore("remote-chore", { workKind: null, launchedBy: "person" })])).toEqual([]);
  });

  it("keeps a promoted thread visible even though it was the bot's chore", () => {
    expect(hiddenRemote([remoteChore("remote-chore", { promoted: true })])).toEqual([]);
  });

  it("hides each environment's chore by its own record when the same id exists elsewhere", () => {
    const threads = [
      remoteChore(),
      // Same id, a person's launches: their own records keep them listed.
      remoteChore("remote-chore", { environmentId: REMOTE, workKind: null, launchedBy: "person" }),
      thread("remote-chore", { launchedBy: "person" }),
    ];
    expect(hiddenRemote(threads)).toEqual([key("remote-chore", BOX)]);
  });
});

describe("resolveRemoteBotWork", () => {
  it("opens the destination thread only on a connected machine with a proven identity", () => {
    const openable = (environmentId: EnvironmentId) => environmentId === BOX;
    expect(resolveRemoteBotWork(remoteItem(), openable)).toEqual({
      kind: "open",
      host: "box",
      ref: { environmentId: BOX, threadId: ThreadId.make("remote-chore") },
    });
    for (const item of [
      remoteItem({ environmentId: REMOTE }),
      remoteItem({ environmentId: null }),
      remoteItem({ threadId: null }),
    ]) {
      expect(resolveRemoteBotWork(item, openable)).toEqual({
        kind: "unavailable",
        host: "box",
        label: "Unavailable",
      });
    }
  });

  it("says how a launch that lost its host or was dismissed ended, and never opens it", () => {
    const openable = () => true;
    for (const [state, label] of [
      ["failed", "Failed"],
      ["cancelled", "Cancelled"],
      ["released", "Not started"],
      ["completed", "Finished"],
    ] as const) {
      const item = remoteItem({ state, environmentId: null, threadId: null });
      expect(resolveRemoteBotWork(item, openable)).toEqual({
        kind: "unavailable",
        host: "box",
        label,
      });
    }
  });
});

it("hides current Home links only with matching remote launcher provenance", () => {
  const refs = [
    {
      taskId: "task" as never,
      environmentId: HOME,
      threadId: ThreadId.make("worker"),
      kind: "worker" as const,
    },
    {
      taskId: "task" as never,
      environmentId: HOME,
      threadId: ThreadId.make("coding"),
      kind: "coding" as const,
    },
    ...["remote-coding", "wrong", "missing"].map((id) => ({
      taskId: "task" as never,
      environmentId: REMOTE,
      threadId: ThreadId.make(id),
      kind: "remote" as const,
      launchedFrom: { environmentId: HOME, threadId: ThreadId.make(SESSION) },
    })),
  ];
  const threads = [
    thread("worker"),
    thread("coding", { launchedBy: SESSION, workKind: "coding" }),
    thread("remote-coding", {
      environmentId: REMOTE,
      launchedBy: SESSION,
      launcherEnvironment: HOME,
      via: "ssh_thread_launch",
      workKind: "coding",
    }),
    thread("wrong", {
      environmentId: REMOTE,
      launchedBy: "someone-else",
      launcherEnvironment: HOME,
      via: "ssh_thread_launch",
    }),
    thread("missing", { environmentId: REMOTE, launchedBy: SESSION, via: "ssh_thread_launch" }),
  ];
  const visibleKeys = (links: typeof refs) =>
    [...goatBotObservationThreadKeys({ threads, homeWork: links })]
      .filter((value) => threads.some((t) => key(t.id, t.environmentId) === value))
      .toSorted();
  // "wrong" names another launcher, so its Home link does not hide it. "missing" lacks the launcher's
  // environment, so its link does not match either, but its record names a bot conversation: the bot's work.
  expect(visibleKeys(refs)).toEqual(
    [key("worker"), key("coding"), key("remote-coding", REMOTE), key("missing", REMOTE)].toSorted(),
  );
  // Bot coding leaves by its own record without Home's link (web #4739).
  expect(visibleKeys(refs.filter((ref) => ref.threadId !== "remote-coding"))).toEqual(
    [key("worker"), key("coding"), key("remote-coding", REMOTE), key("missing", REMOTE)].toSorted(),
  );
});

it("carries the bot observation closure across a delegated child's top-level launch", () => {
  const threads = [
    thread(SESSION),
    thread("delegate", { launchedBy: SESSION, via: "delegate_task" }),
    thread("launch", { launchedBy: "delegate", via: "thread_launch" }),
    thread("person"),
    thread("person-launch", { launchedBy: "person", via: "thread_launch" }),
  ];
  // What a bot's delegated child launches is the bot's work, as web walks a card's launcher.
  const keys = [...goatBotObservationThreadKeys({ threads, homeWork: [] })];
  expect(keys).toContain(key("launch"));
  expect(keys).not.toContain(key("person-launch"));
  expect([
    ...goatBotObservationThreadKeys({
      threads,
      homeWork: [
        {
          taskId: "task" as never,
          environmentId: HOME,
          threadId: ThreadId.make("launch"),
          kind: "coding",
        },
      ],
    }),
  ]).toContain(key("launch"));
});

// Web #4739 (apps/web/src/threads/botCodingFold.ts botWorkOwnerOf): with GOAT Bot threads hidden, anything whose
// lineage reaches bot work stays out of lists, coding work too, running or finished. Before the fix a bot's coding
// thread left the "Bots · N running" fold when its run ended and showed up in Threads with its children.
describe("finished bot coding work stays out of lists", () => {
  const withKind = (base: GoatBotVisibilityThread, botWorkKind: string): GoatBotVisibilityThread => ({
    ...base,
    source: { ...base.source, botWorkKind },
  });
  const session = (id: string): GoatBotVisibilityThread => {
    const base = thread(id);
    return { ...base, source: { ...base.source, botSession: true, botId: "main" } };
  };

  it("hides GOAT 2 coding work by its own kind, with its subagents, tasks and the threads it launched", () => {
    const threads = [
      session("thr_main"),
      withKind(thread("coding", { launchedBy: "thr_main", worktreePath: "/wt/coding" }), "coding"),
      thread("coding-subagent", { subagentOf: "coding" }),
      thread("coding-task", { launchedBy: "coding", via: "delegate_task" }),
      thread("coding-launch", { launchedBy: "coding", via: "thread_launch" }),
      thread("mine"),
      thread("mine-launch", { launchedBy: "mine", via: "thread_launch" }),
    ];
    expect(hidden(threads)).toEqual(
      [key("thr_main"), key("coding"), key("coding-subagent"), key("coding-task"), key("coding-launch")].toSorted(),
    );
  });

  it("hides coding work on another machine whose launching bot is not loaded here", () => {
    const remote = withKind(
      thread("remote-coding", {
        environmentId: REMOTE,
        launchedBy: "thr_main",
        launcherEnvironment: HOME,
        via: "ssh_thread_launch",
      }),
      "coding",
    );
    const sub = thread("remote-sub", { environmentId: REMOTE, subagentOf: "remote-coding" });
    expect(hidden([remote, sub])).toEqual([key("remote-coding", REMOTE), key("remote-sub", REMOTE)].toSorted());
  });

  it("hides a kind this client does not know, as web does", () => {
    expect(hidden([withKind(thread("review", { launchedBy: "thr_main", worktreePath: "/wt/r" }), "review")])).toEqual([
      key("review"),
    ]);
  });

  it("hides coding a bot conversation launched by its launch record, with or without a work kind", () => {
    const threads = [
      thread("ssh-coding", { launchedBy: SESSION, via: "ssh_thread_launch", workKind: "coding" }),
      thread("old-coding", { launchedBy: SESSION, worktreePath: "/wt/old" }),
      thread("worker-coding", { launchedBy: "channel-worker:a", via: "thread_launch", workKind: "coding" }),
    ];
    expect(hidden(threads, [taskRow()])).toEqual(
      [key("ssh-coding"), key("old-coding"), key("worker-coding")].toSorted(),
    );
  });

  it("hides a launch from a loaded bot session that an older peer sent without any kind", () => {
    const threads = [session("thr_main"), thread("old-peer", { launchedBy: "thr_main", via: "ssh_thread_launch" })];
    expect(hidden(threads)).toEqual([key("thr_main"), key("old-peer")].toSorted());
  });

  it("matches a launcher only in its own environment: a same-id person thread elsewhere stays visible", () => {
    const threads = [
      session("thr_x"),
      thread("thr_x", { environmentId: REMOTE }),
      thread("person-launch", { environmentId: REMOTE, launchedBy: "thr_x", via: "thread_launch" }),
      thread("bot-launch", { environmentId: REMOTE, launchedBy: "thr_x", launcherEnvironment: HOME, via: "ssh_thread_launch" }),
    ];
    expect(hidden(threads)).toEqual([key("thr_x"), key("bot-launch", REMOTE)].toSorted());
  });

  it("keeps coding work the user promoted, and its children, visible", () => {
    const threads = [
      session("thr_main"),
      withKind(thread("promoted", { launchedBy: "thr_main", promoted: true }), "coding"),
      thread("promoted-sub", { subagentOf: "promoted" }),
      thread("promoted-launch", { launchedBy: "promoted", via: "thread_launch" }),
    ];
    expect(hidden(threads)).toEqual([key("thr_main")]);
  });

  it("ends on a launch cycle without hiding people's threads", () => {
    const threads = [
      thread("a", { launchedBy: "b", via: "thread_launch" }),
      thread("b", { launchedBy: "a", via: "thread_launch" }),
    ];
    expect(hidden(threads)).toEqual([]);
  });
});

// C-gate review: the walk takes web's side-chat step, and a promotion ends the walk on every edge.
describe("bot work lineage through side chats and promotions", () => {
  const session = (id: string): GoatBotVisibilityThread => {
    const base = thread(id);
    return { ...base, source: { ...base.source, botSession: true, botId: "main" } };
  };
  const coding = (id: string): GoatBotVisibilityThread => {
    const base = thread(id, { launchedBy: "thr_main" });
    return { ...base, source: { ...base.source, botWorkKind: "coding" } };
  };
  const sideChat = (id: string, of: string, environmentId = HOME): GoatBotVisibilityThread => ({
    ...thread(id, { environmentId }),
    sideChatOf: ThreadId.make(of),
  });

  it("hides what a side chat of bot work launches, as web walks a side chat to its main thread", () => {
    const threads = [
      session("thr_main"),
      coding("coding"),
      sideChat("side", "coding"),
      thread("side-launch", { launchedBy: "side", via: "thread_launch" }),
      // A side chat of a person's thread keeps its launches theirs.
      thread("mine"),
      sideChat("my-side", "mine"),
      thread("my-side-launch", { launchedBy: "my-side", via: "thread_launch" }),
      // Same main id on another machine: a side chat is on its main thread's machine.
      sideChat("far-side", "coding", REMOTE),
      thread("far-side-launch", { environmentId: REMOTE, launchedBy: "far-side", via: "thread_launch" }),
    ];
    expect(hidden(threads)).toEqual(
      [key("thr_main"), key("coding"), key("side"), key("side-launch")].toSorted(),
    );
  });

  it("keeps a promoted subagent of bot work, and its children, the user's", () => {
    const base = thread("promoted-sub", { subagentOf: "coding", launchedBy: "coding", promoted: true });
    const threads = [
      session("thr_main"),
      coding("coding"),
      base,
      thread("promoted-sub-child", { subagentOf: "promoted-sub" }),
    ];
    expect(hidden(threads)).toEqual([key("thr_main"), key("coding")].toSorted());
  });
});
