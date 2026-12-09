import {
  goatBotListedWork,
  goatBotObservationThreadKeys,
} from "@goat/client-runtime/state/threads";
import type { EnvironmentThreadShell } from "@goat/client-runtime/state/shell";
import { EnvironmentId, ThreadId } from "@goat/contracts";
import { describe, expect, it } from "vite-plus/test";

import { makeThreadShellFixture } from "../../test-fixtures";
import { buildThreadListV2Items, getThreadListV2OrderedSection } from "./threadListV2";

const environmentId = EnvironmentId.make("environment-1");
const NOW = "2026-06-02T00:00:00.000Z";

function makeThread(
  id: string,
  overrides: Partial<EnvironmentThreadShell> = {},
  launch?: {
    readonly by: string;
    readonly via: "thread_launch" | "delegate_task";
    readonly workKind?: "coding" | "chore";
  },
): EnvironmentThreadShell {
  const thread = makeThreadShellFixture({
    environmentId,
    id: ThreadId.make(id),
    title: id,
    ...overrides,
  });
  if (launch === undefined) return thread;
  return {
    ...thread,
    source: {
      ...thread.source,
      launchedBy: {
        kind: "launch",
        threadId: ThreadId.make(launch.by),
        environmentId: null,
        environmentLabel: null,
        threadTitle: null,
        via: launch.via,
        ...(launch.workKind === undefined ? {} : { workKind: launch.workKind }),
      },
    },
  };
}

const SESSION = "goat-bot-session:conversation";
const pinned = (key: string) => ({ pinnedAt: "2026-06-01T00:00:00.000Z", pinOrderKey: key });

describe("threadListV2 with GOAT Bot threads", () => {
  it("lists bot coding subagents after the fold releases them", () => {
    const base = makeThread("coding-child");
    const coding = { ...base, source: { ...base.source, botWorkKind: "coding" }, lineage: { ...base.lineage, relationshipToParent: "subagent" as const, parentThreadId: ThreadId.make("thr_main") } };
    const build = (hiddenBotThreadKeys: ReadonlySet<string>) => buildThreadListV2Items({ threads: [coding], environmentId: null, searchQuery: "", now: NOW, hiddenBotThreadKeys }).items.map((item) => String(item.thread.id));
    expect(build(new Set([`${environmentId}:coding-child`]))).toEqual([]);
    expect(build(new Set())).toEqual(["coding-child"]);
  });
  it("hides GOAT 2 bot sessions and their general and coding work when bot conversations are off", () => {
    const session = (id: string, botId: string) => {
      const base = makeThread(id);
      return { ...base, source: { ...base.source, botSession: true, botId } };
    };
    const general = makeThread("general");
    const threads = [session("thr_main", "main"), session("thr_member", "member"),
      { ...general, source: { ...general.source, botWorkKind: "general" } },
      makeThread("child", {}, { by: "thr_member", via: "delegate_task" }),
      makeThread("coding", {}, { by: "thr_member", via: "thread_launch" }), makeThread("mine")];
    const hidden = goatBotObservationThreadKeys({ threads });
    expect([...hidden].sort()).toEqual(["environment-1:child", "environment-1:coding", "environment-1:general", "environment-1:thr_main", "environment-1:thr_member"]);
    const ids = (keys?: ReadonlySet<string>) => buildThreadListV2Items({ threads, environmentId: null, searchQuery: "", now: NOW, hiddenBotThreadKeys: keys }).items.map((item) => String(item.thread.id)).sort();
    expect(ids(hidden)).toEqual(["mine"]);
    expect(ids()).toContain("thr_main");
    expect(ids()).toContain("thr_member");
    expect(ids()).toContain("general");
    expect(ids()).toContain("child");
  });
  const threads = [
    makeThread("mine"),
    makeThread(SESSION),
    makeThread("observer", {}, { by: SESSION, via: "delegate_task" }),
    makeThread("coding", {}, { by: SESSION, via: "thread_launch" }),
    makeThread("channel-worker:work"),
  ];
  const hiddenBotThreadKeys = goatBotObservationThreadKeys({ threads });
  const listed = (searchQuery: string, keys?: ReadonlySet<string>) =>
    buildThreadListV2Items({
      threads,
      environmentId: null,
      searchQuery,
      now: NOW,
      ...(keys ? { hiddenBotThreadKeys: keys } : {}),
    })
      .items.map((item) => String(item.thread.id))
      .toSorted();

  it("gives bot observation threads, task workers and the bot's coding work no row", () => {
    expect(listed("", hiddenBotThreadKeys)).toEqual(["mine"]);
  });

  it("still finds hidden bot threads in search", () => {
    expect(listed("observer", hiddenBotThreadKeys)).toEqual(["observer"]);
  });

  it("hides a bot's general and coding work while bot threads are off, and lists it when shown", () => {
    const withKind = (thread: EnvironmentThreadShell, botWorkKind: string): EnvironmentThreadShell => ({
      ...thread,
      source: { ...thread.source, botWorkKind },
    });
    const withKinds = [
      ...threads,
      withKind(
        makeThread("general-kind", { worktreePath: "/wt/general" }, { by: SESSION, via: "thread_launch" }),
        "general",
      ),
      withKind(
        makeThread("coding-kind", { worktreePath: "/wt/coding" }, { by: SESSION, via: "thread_launch" }),
        "coding",
      ),
    ];
    const ids = (hidden?: ReadonlySet<string>, searchQuery = "") =>
      buildThreadListV2Items({
        threads: withKinds,
        environmentId: null,
        searchQuery,
        now: NOW,
        ...(hidden ? { hiddenBotThreadKeys: hidden } : {}),
      })
        .items.map((item) => String(item.thread.id))
        .toSorted();
    // Show GOAT Bot threads off: the list reads the observation keys.
    const off = goatBotObservationThreadKeys({ threads: withKinds });
    expect(ids(off)).toEqual(["mine"]);
    expect(ids(off, "general-kind")).toEqual(["general-kind"]);
    expect(ids(off, "coding-kind")).toEqual(["coding-kind"]);
    // Show GOAT Bot threads on: nothing is held back; launched work folds under its launcher's
    // row as today's coding launch does, general work included.
    expect(ids()).toEqual(["channel-worker:work", SESSION, "mine", "observer"]);
    const withoutKinds = buildThreadListV2Items({ threads, environmentId: null, searchQuery: "", now: NOW })
      .items.map((item) => String(item.thread.id))
      .toSorted();
    expect(ids()).toEqual(withoutKinds);
  });

  it("regression GB-M-01: hides member bots and listed chores, lists them when shown, and finds them in search", () => {
    const withBot = [
      ...threads,
      makeThread("channel-member-bot:member"),
      makeThread(
        "channel-child-work:chore",
        {},
        { by: SESSION, via: "thread_launch", workKind: "chore" },
      ),
    ];
    const keys = goatBotObservationThreadKeys({
      threads: withBot,
      listedWork: goatBotListedWork([
        {
          kind: "coding",
          taskId: "channel-task:a" as never,
          environmentId,
          threadId: ThreadId.make("channel-child-work:chore"),
          state: "bound",
          lastActivityAt: NOW,
          workKind: "chore",
        },
      ]),
    });
    const ids = (searchQuery: string, hidden?: ReadonlySet<string>) =>
      buildThreadListV2Items({
        threads: withBot,
        environmentId: null,
        searchQuery,
        now: NOW,
        ...(hidden ? { hiddenBotThreadKeys: hidden } : {}),
      })
        .items.map((item) => String(item.thread.id))
        .toSorted();
    expect(ids("", keys)).toEqual(["mine"]);
    expect(ids("")).toEqual(expect.arrayContaining(["channel-member-bot:member"]));
    expect(ids("chore", keys)).toEqual(["channel-child-work:chore"]);
    expect(ids("member", keys)).toEqual(["channel-member-bot:member"]);
  });

  it("hides a chore on another machine only there, by its own record, and search still finds it", () => {
    const box = EnvironmentId.make("environment-box");
    const worker = ThreadId.make("channel-worker:task-a");
    const base = makeThreadShellFixture({
      environmentId: box,
      id: ThreadId.make("restart-3774"),
      title: "restart-3774",
    });
    const remoteChore: EnvironmentThreadShell = {
      ...base,
      source: {
        ...base.source,
        launchedBy: {
          kind: "launch",
          threadId: worker,
          environmentId,
          environmentLabel: "studio",
          threadTitle: null,
          via: "ssh_thread_launch",
          workKind: "chore",
        },
      },
    };
    const twin = makeThread("restart-3774");
    const all = [...threads, remoteChore, twin];
    const ids = (searchQuery: string, hidden?: ReadonlySet<string>) =>
      buildThreadListV2Items({
        threads: all,
        environmentId: null,
        searchQuery,
        now: NOW,
        ...(hidden ? { hiddenBotThreadKeys: hidden } : {}),
      })
        .items.map((item) => item.thread.environmentId + ":" + item.thread.id)
        .toSorted();
    // No bot row lists it, and the phone may not reach box: its own launcher record is enough.
    const keys = goatBotObservationThreadKeys({ threads: all });
    expect(ids("", keys)).not.toContain(box + ":restart-3774");
    expect(ids("", keys)).toContain(environmentId + ":restart-3774");
    expect(ids("")).toContain(box + ":restart-3774");
    expect(ids("restart", keys)).toContain(box + ":restart-3774");
  });

  it("lists every thread when no bot visibility is passed, the bot's work folded under its session", () => {
    expect(listed("")).toEqual([
      "channel-worker:work",
      "goat-bot-session:conversation",
      "mine",
      "observer",
    ]);
    const layout = buildThreadListV2Items({
      threads,
      environmentId: null,
      searchQuery: "",
      now: NOW,
    });
    expect(layout.launchMarkers?.map((marker) => marker.entry.parentKey)).toEqual([
      `${environmentId}:${SESSION}`,
    ]);
  });

  it("orders a section without hidden bot threads, so a move crosses the next shown row", () => {
    const rows = [
      makeThread("a", pinned("a")),
      makeThread(SESSION, pinned("b")),
      makeThread("b", pinned("c")),
    ];
    const keys = goatBotObservationThreadKeys({ threads: rows });
    const ordered = getThreadListV2OrderedSection({
      threads: rows,
      section: "pinned",
      now: NOW,
      hiddenBotThreadKeys: keys,
    });
    const shown = buildThreadListV2Items({
      threads: rows,
      environmentId: null,
      searchQuery: "",
      now: NOW,
      hiddenBotThreadKeys: keys,
    });
    expect(ordered.map((thread) => String(thread.id))).toEqual(["a", "b"]);
    expect(shown.items.map((item) => String(item.thread.id))).toEqual(["a", "b"]);
  });
});

// Web #4739's leak on the phone: a bot's coding thread whose run ended left the fold and was listed with its children.
describe("threadListV2 with a bot's finished coding work", () => {
  const session = (() => {
    const base = makeThread("thr_main");
    return { ...base, source: { ...base.source, botSession: true, botId: "main" } };
  })();
  const coding = (() => {
    const base = makeThread("fix-login", { status: "idle", activeRunId: null, worktreePath: "/wt/fix-login" }, { by: "thr_main", via: "thread_launch" });
    return { ...base, source: { ...base.source, botWorkKind: "coding" } };
  })();
  const remote = (() => {
    const base = makeThreadShellFixture({ environmentId: EnvironmentId.make("environment-box"), id: ThreadId.make("remote-fix"), title: "remote-fix", status: "idle", activeRunId: null });
    return { ...base, source: { ...base.source, botWorkKind: "coding", launchedBy: { kind: "launch" as const, threadId: ThreadId.make("thr_main"), environmentId, environmentLabel: null, threadTitle: null, via: "ssh_thread_launch" as const } } };
  })();
  const threads = [
    session,
    coding,
    makeThread("fix-login-task", {}, { by: "fix-login", via: "delegate_task" }),
    makeThread("fix-login-launch", {}, { by: "fix-login", via: "thread_launch" }),
    remote,
    makeThread("mine"),
  ];
  const ids = (searchQuery: string, hidden?: ReadonlySet<string>) =>
    buildThreadListV2Items({ threads, environmentId: null, searchQuery, now: NOW, ...(hidden ? { hiddenBotThreadKeys: hidden } : {}) })
      .items.map((item) => String(item.thread.id))
      .toSorted();

  it("keeps it and everything under it out of the list while GOAT Bot threads are hidden", () => {
    expect(ids("", goatBotObservationThreadKeys({ threads }))).toEqual(["mine"]);
  });

  it("still finds it in search, and lists it when GOAT Bot threads are shown", () => {
    const hidden = goatBotObservationThreadKeys({ threads });
    expect(ids("fix-login", hidden)).toEqual(expect.arrayContaining(["fix-login"]));
    expect(ids("remote-fix", hidden)).toEqual(["remote-fix"]);
    // Shown: the bot's row is listed and the coding it launched folds under that row, as any launch does.
    expect(ids("")).toEqual(expect.arrayContaining(["thr_main", "mine"]));
    const shown = buildThreadListV2Items({ threads, environmentId: null, searchQuery: "", now: NOW });
    expect(shown.launchMarkers?.map((marker) => marker.entry.parentKey)).toContain(`${environmentId}:thr_main`);
  });
});
