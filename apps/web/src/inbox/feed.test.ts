import type { DecisionItem } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import {
  goat2InboxFeed,
  hostInboxItemForDecision,
  hostInboxItemForPending,
  inboxCardRows,
  inboxDockRequests,
  inboxPendingRequestsForThread,
} from "./feed.ts";
import type { Goat2InboxSource } from "./source.ts";
import { threadKey } from "../host/threadIdentity.ts";

type Card = Goat2InboxSource["cards"][string];
const card = (id: string, patch: Partial<Card> = {}) => ({ id, title: "Thread " + id, updatedAt: "2026-11-29T00:00:00Z", parent: null, ...patch }) as unknown as Card;
const approval = (requestId: string, at = "2026-11-29T00:00:00Z") => ({
  type: "request.opened", requestId, runId: "r", itemId: null, kind: "approval", summary: "Run it?", at,
});
const loadedThread = (...open: Goat2InboxSource["threads"][string]["open"]) => ({ open, items: {}, caughtUp: true });
const twoApprovals = () => loadedThread(approval("req-1"), approval("req-2", "2026-11-29T00:01:00Z"));
const count = (source: Goat2InboxSource) => goat2InboxFeed(source).items.length;

function openItem(createdAt: string, updatedAt = createdAt) {
  return {
    source: "pending_request" as const,
    counted: true,
    context: "",
    options: [],
    recommended: null,
    expiresAt: null,
    status: "open" as const,
    answer: null,
    answeredBy: null,
    createdAt,
    updatedAt,
    humanRequired: true,
    routedTo: "person" as const,
  };
}

function hostFeed(items: DecisionItem[], cards: Goat2InboxSource["cards"], unwatched: string[]): Goat2InboxSource {
  return {
    connected: true, waiting: [], unwatched, cards, threads: {},
    inbox: { loaded: true, items, unavailable: null },
  };
}

describe("GOAT 2 inbox feed", () => {
  it("names and links the scoped launcher when its id collides", () => {
    const machine = { nodeId: "peer", name: "Peer" };
    const key = threadKey("launcher", machine);
    const source: Goat2InboxSource = { connected: true, waiting: ["child"], threads: {}, cards: {
      child: card("child", { launchedBy: { threadId: "launcher", environmentId: "peer", kind: "launch" } } as Partial<Card>),
      launcher: card("launcher", { title: "Local" }),
      [key]: card("launcher", { title: "Remote", machine }),
    } };
    expect(goat2InboxFeed(source).items[0]?.from).toMatchObject({ parentThreadId: key, parentThreadTitle: "Remote" });
  });
  it("names and links the remote parent when a local id collides", () => {
    const machine = { nodeId: "peer", name: "Peer" };
    const childKey = threadKey("child", machine);
    const parentKey = threadKey("parent", machine);
    const source: Goat2InboxSource = { connected: true, waiting: [childKey], threads: {}, cards: {
      parent: card("parent", { title: "Local" }),
      [parentKey]: card("parent", { title: "Remote", machine }),
      [childKey]: card("child", { machine, parent: { threadId: "parent", byItemId: "x" } }),
    } };
    expect(goat2InboxFeed(source).items[0]?.from).toMatchObject({ parentThreadId: parentKey, parentThreadTitle: "Remote" });
  });
  // P2 "Launchers fall back to a colliding local card": with this machine's node id known, a remote launcher whose card
  // is missing never names or links the local thread that shares its id; one on this machine's own node still does.
  describe("a remote launcher whose card is missing", () => {
    const machine = { nodeId: "peer", name: "Peer" };
    const childKey = threadKey("child", machine);
    const remoteChild = (environmentId: string) =>
      card("child", { machine, launchedBy: { threadId: "launcher", environmentId, kind: "launch", threadTitle: "Launcher snapshot" } } as Partial<Card>);
    const cardSource = (environmentId: string): Goat2InboxSource => ({
      connected: true, waiting: [childKey], threads: {}, localNodeId: "this-mac",
      cards: { launcher: card("launcher", { title: "Local" }), [childKey]: remoteChild(environmentId) },
    });
    it("never falls back to the same-id local thread", () => {
      const from = goat2InboxFeed(cardSource("studio")).items[0]?.from;
      expect(from?.parentThreadId).not.toBe("launcher");
      expect(from?.parentThreadTitle).toBe("Launcher snapshot");
    });
    it("still links a launcher on this machine's own mesh node to the local thread", () => {
      expect(goat2InboxFeed(cardSource("this-mac")).items[0]?.from).toMatchObject({ parentThreadId: "launcher", parentThreadTitle: "Local" });
    });
    it("never falls back to the same-id local thread from a host inbox item", () => {
      const item: DecisionItem = {
        ...openItem("2026-12-06T02:00:00Z"),
        machine, id: "pending:child:req", kind: "approval",
        from: { threadId: "child", threadTitle: "Child", parentThreadId: "launcher" },
        title: "Run it?",
        pending: { threadId: "child", requestId: "req", questions: [] },
      };
      const source = { ...cardSource("studio"), waiting: [], inbox: { loaded: true, items: [item], unavailable: null } };
      const from = goat2InboxFeed(source).items[0]?.from;
      expect(from?.parentThreadId).not.toBe("launcher");
      expect(from?.parentThreadTitle).not.toBe("Local");
      // The asking thread's card has not arrived either.
      const cardless = { ...source, cards: { launcher: card("launcher", { title: "Local" }) } } as Goat2InboxSource;
      expect(goat2InboxFeed(cardless).items[0]?.from?.parentThreadId).toBe(threadKey("launcher", machine));
    });
  });
  it("opens a remote asking thread with its machine-scoped key", () => {
    const machine = { nodeId: "peer", name: "Peer" };
    const key = threadKey("same", machine);
    const source: Goat2InboxSource = {
      connected: true, waiting: [key], cards: { [key]: card("same", { machine }) },
      threads: { [key]: loadedThread(approval("req")) },
    };
    expect(goat2InboxFeed(source).items[0]).toMatchObject({ from: { threadId: key }, pending: { threadId: key } });
  });
  it("leaves usage limits out of both the count and the rows (structure/71 §1: the needs-you strip only)", () => {
    const limit = { ...approval("lim-1", "2026-11-29T00:02:00Z"), kind: "usage_limit", summary: "Limit reached" };
    const thread = loadedThread(approval("req-1"), limit);
    expect(goat2InboxFeed({ connected: true, waiting: ["a"], cards: { a: card("a") }, threads: { a: thread } }).items.map((i) => i.pending?.requestId)).toEqual(["req-1"]);
    const rows = inboxDockRequests(thread);
    expect([...rows.approvals, ...rows.userInputs].map((r) => r.requestId)).toEqual(["req-1"]);
  });
  it("lists each open request of the waiting threads, so two approvals in one thread count two", () => {
    const source: Goat2InboxSource = {
      connected: true,
      waiting: ["a"],
      cards: { a: card("a") },
      threads: { a: twoApprovals() },
    };
    const feed = goat2InboxFeed(source);
    expect(feed.items.map((i) => i.pending?.requestId)).toEqual(["req-1", "req-2"]);
    expect(feed.items.every((i) => i.status === "open" && i.routedTo === "person" && i.source === "pending_request")).toBe(true);
  });
  it("keeps the count per request while a thread loads: an unloaded thread counts its card's open asks", () => {
    const loaded = twoApprovals();
    const base: Goat2InboxSource = { connected: true, waiting: ["a"], cards: { a: card("a") }, threads: { a: loaded } };
    expect(count(base)).toBe(2);
    // A second thread starts waiting with three asks: 2 + 3 while it loads, never fewer.
    const loading: Goat2InboxSource = { ...base, waiting: ["a", "b"], cards: { ...base.cards, b: card("b", { openAsks: 3 } as Partial<Card>) } };
    expect(count(loading)).toBe(5);
    // A reconnect resets caughtUp: the thread counts its card's asks until it catches up again.
    expect(count({ ...base, cards: { a: card("a", { openAsks: 3 } as Partial<Card>) }, threads: { a: { ...loaded, caughtUp: false } } })).toBe(3);
    // Resend asks are not in openAsks; a loading thread counts its card's open resends too (card.openResends).
    expect(count({ connected: true, waiting: ["r"], cards: { r: card("r", { openAsks: 2, openResends: 1, needsYou: { kind: "question", summary: "?" } } as Partial<Card>) }, threads: {} })).toBe(3);
    // A waiting card without an ask count still counts once.
    expect(count({ connected: true, waiting: ["c"], cards: { c: card("c") }, threads: {} })).toBe(1);
  });
  it("names the launching thread, which v1 shows as Asked by an agent in", () => {
    const source: Goat2InboxSource = {
      connected: true,
      waiting: ["kid"],
      cards: { kid: card("kid", { parent: { threadId: "dad", byItemId: "x" } } as Partial<Card>), dad: card("dad", { title: "Reviewer" } as Partial<Card>) },
      threads: { kid: { open: [approval("req-1", "2026-11-29T00:00:00Z")], items: {}, caughtUp: true } },
    };
    expect(goat2InboxFeed(source).items[0]?.from).toMatchObject({ threadId: "kid", parentThreadId: "dad", parentThreadTitle: "Reviewer" });
  });
  it("falls back to launchedBy threadId and threadTitle when parent is absent", () => {
    function launchedSource(
      requestId: string, threadId: string, threadTitle: string, via: "delegate_task" | "thread_launch",
      origins: Record<string, Card> = {},
    ): Goat2InboxSource {
      const launchedBy = {
        kind: "launch" as const, threadId, threadTitle, environmentId: "peer-a", environmentLabel: "Origin Host", via,
      };
      return {
        connected: true,
        waiting: ["remote-kid"],
        cards: { "remote-kid": card("remote-kid", { launchedBy }), ...origins },
        threads: { "remote-kid": loadedThread(approval(requestId)) },
      };
    }
    const withLoadedOrigin = launchedSource("req-1", "origin-1", "Snapshot Title", "delegate_task", {
      "origin-1": card("origin-1", { title: "Live Coordinator Title" }),
    });
    expect(goat2InboxFeed(withLoadedOrigin).items[0]?.from).toMatchObject({
      threadId: "remote-kid",
      parentThreadId: "origin-1",
      parentThreadTitle: "Live Coordinator Title",
    });

    const withoutLoadedOrigin = launchedSource("req-2", "origin-2", "Origin Snapshot Title", "thread_launch");
    expect(goat2InboxFeed(withoutLoadedOrigin).items[0]?.from).toMatchObject({
      threadId: "remote-kid",
      parentThreadId: threadKey("origin-2", { nodeId: "peer-a" }),
      parentThreadTitle: "Origin Snapshot Title",
    });
  });
  // Fleet of 100 (owner 2026-12-05, docs/lanes/goat2_fleet_scale_100.md W2): unwatched waiting threads count per ask and
  // get one row each, oldest first as the bridge orders them, with the machine named for remote ones.
  it("counts and lists every unwatched waiting thread of a 100-machine fleet", () => {
    const cards: Record<string, Card> = {};
    const unwatched: string[] = [];
    for (let m = 0; m < 100; m++) {
      const machine = { nodeId: "node-" + m, name: "Worker " + m };
      const key = threadKey("remote-" + m, machine);
      cards[key] = card("remote-" + m, { machine, openAsks: m === 0 ? 3 : 1, needsYou: { kind: "approval", summary: "Deploy " + m } } as Partial<Card>);
      unwatched.push(key);
    }
    cards["local-201"] = card("local-201", { openAsks: 1 } as Partial<Card>);
    unwatched.push("local-201");
    const source: Goat2InboxSource = { connected: true, waiting: [], unwatched, threads: {}, cards };
    expect(count(source)).toBe(3 + 99 + 1);
    const rows = inboxCardRows(source);
    expect(rows.map((row) => row.key)).toEqual(unwatched);
    expect(rows[5]).toMatchObject({ title: "Thread remote-5", machineName: "Worker 5", summary: "Deploy 5" });
    expect(rows[100]).toMatchObject({ key: "local-201", machineName: null });
  });

  it("includes computerUsePermissions and computerUseResumes so inbox list matches needs-you badge count", () => {
    function computerUseAsk(requestId: string, itemId: string, summary: string, at: string, prompt: string) {
      const request = { requestId, runId: "r-1", itemId, kind: "approval" as const, summary, at };
      const item = {
        id: itemId, threadId: "t-cua", runId: "r-1",
        type: "approval_request", status: "running", requestId, requestKind: "permission", prompt,
      } as unknown as Goat2InboxSource["threads"][string]["items"][string];
      return { request, item };
    }
    const permission = computerUseAsk(
      "cua_perm_1", "it-perm", "Grant Accessibility permission for computer use",
      "2026-11-29T01:00:00Z", "Accessibility permission required",
    );
    const resume = computerUseAsk(
      "cua_resume_1", "it-resume", "Paused, you used the screen",
      "2026-11-29T01:01:00Z", "Paused, you used the screen",
    );

    const source: Goat2InboxSource = {
      connected: true,
      waiting: ["t-cua"],
      cards: { "t-cua": card("t-cua", { openAsks: 2 } as Partial<Card>) },
      threads: {
        "t-cua": {
          open: [permission.request, resume.request],
          items: { "it-perm": permission.item, "it-resume": resume.item },
          caughtUp: true,
        },
      },
    };
    const feed = goat2InboxFeed(source);
    expect(feed.items).toHaveLength(2);
    expect(feed.items.map((item) => item.pending?.requestId)).toEqual(["cua_perm_1", "cua_resume_1"]);
  });

  it("propagates real host routedTo (parent vs person) and escalation metadata from SubscribeInbox (B-F09)", () => {
    const parentItem: DecisionItem = {
      ...openItem("2026-12-06T01:00:00Z"),
      id: "decision:worker-1:req-p1",
      source: "decision",
      kind: "decision",
      counted: false,
      dock: { threadId: "worker-1", requestId: "req-p1" },
      from: {
        threadId: "worker-1",
        threadTitle: "Worker One",
        parentThreadId: "coord-1",
        parentThreadTitle: "Coordinator",
      },
      title: "Pick serializer",
      context: "JSON vs CBOR",
      options: [{ id: "json", label: "JSON", consequence: "Readable" }],
      recommended: "json",
      humanRequired: false,
      routedTo: "parent",
    };
    const escalatedItem: DecisionItem = {
      ...openItem("2026-12-06T01:05:00Z", "2026-12-06T01:06:00Z"),
      id: "pending:worker-2:req-e1",
      kind: "question",
      dock: { threadId: "worker-2", requestId: "req-e1" },
      from: {
        threadId: "worker-2",
        threadTitle: "Worker Two",
        parentThreadId: "coord-1",
        parentThreadTitle: "Coordinator",
      },
      title: "Production DB password?",
      context: "Needs owner confirmation",
      escalation: {
        by: "Coordinator",
        at: "2026-12-06T01:06:00Z",
        reason: "Requires human authorization",
      },
      pending: {
        threadId: "worker-2",
        requestId: "req-e1",
        questions: [{ id: "q1", header: "Secret", question: "Production DB password?", options: [] }],
      },
    };
    const usageLimit = {
      ...escalatedItem,
      id: "pending:worker-2:req-limit",
      kind: "usage_limit",
      counted: false,
      pending: { threadId: "worker-2", requestId: "req-limit", questions: [] },
    };

    const ignored = "local-unwatched-should-be-ignored";
    const source = hostFeed([parentItem, escalatedItem, usageLimit], { [ignored]: card(ignored, { openAsks: 1 }) }, [ignored]);

    const feed = goat2InboxFeed(source);
    expect(feed.items).toHaveLength(2);
    expect(feed.items[0]).toMatchObject({
      id: "decision:worker-1:req-p1",
      source: "decision",
      routedTo: "parent",
      from: { threadId: "worker-1", threadTitle: "Worker One", parentThreadId: "coord-1", parentThreadTitle: "Coordinator" },
    });
    expect(feed.items[1]).toMatchObject({
      id: "pending:worker-2:req-e1",
      source: "pending_request",
      routedTo: "person",
      escalation: { by: "Coordinator", at: "2026-12-06T01:06:00Z", reason: "Requires human authorization" },
      pending: { threadId: "worker-2", requestId: "req-e1" },
    });
    // Authoritative SubscribeInbox eliminates local unwatched card degradation
    expect(inboxCardRows(source)).toEqual([]);
  });

  it("scopes remote SubscribeInbox items by machine and avoids duplicating them in unwatched card rows", () => {
    const machine = { nodeId: "peer-west", name: "West Studio" };
    const remoteKey = threadKey("t-remote", machine);
    const remoteItem: DecisionItem = {
      ...openItem("2026-12-06T02:00:00Z"),
      machine,
      id: "pending:t-remote:req-r1",
      kind: "approval",
      dock: { threadId: "t-remote", requestId: "req-r1" },
      from: { threadId: "t-remote", threadTitle: "Remote Deploy" },
      title: "Run production migration?",
      context: "alembic upgrade head",
      pending: {
        threadId: "t-remote",
        requestId: "req-r1",
        questions: [],
        approval: { kind: "command", prompt: "alembic upgrade head" },
      },
    };
    const source = hostFeed([remoteItem], { [remoteKey]: card("t-remote", { machine, openAsks: 1 }) }, [remoteKey]);

    const feed = goat2InboxFeed(source);
    expect(feed.items).toHaveLength(1);
    expect(feed.items[0]).toMatchObject({
      from: { threadId: remoteKey, threadTitle: "Remote Deploy" },
      pending: { threadId: remoteKey, requestId: "req-r1" },
      routedTo: "person",
    });
    expect(inboxCardRows(source)).toEqual([]);
  });

  it("preserves decision options, recommended badge, and context when projecting pending decision items from SubscribeInbox", () => {
    const decisionPending: DecisionItem = {
      ...openItem("2026-12-06T03:00:00Z"),
      id: "pending:t-arch:req-dec-1",
      kind: "decision",
      dock: { threadId: "t-arch", requestId: "req-dec-1" },
      from: { threadId: "t-arch", threadTitle: "Archive Strategy" },
      title: "Select archive storage backend",
      context: "Choose where GOAT 2 server archives are stored.",
      options: [
        { id: "opt-a", label: "Option A", consequence: "Local SQLite with WAL snapshots" },
        { id: "opt-b", label: "Option B", consequence: "Object storage with cold tier" },
      ],
      recommended: "opt-a",
      pending: { threadId: "t-arch", requestId: "req-dec-1", questions: [] },
    };
    const durableDecision = {
      ...decisionPending,
      id: "decision:t-dur:req-dur-1",
      source: "decision",
      dock: { threadId: "t-dur", requestId: "req-dur-1" },
      from: { threadId: "t-dur", threadTitle: "Durable Decision" },
      pending: undefined,
    };
    const source = {
      connected: true,
      waiting: [],
      cards: {},
      threads: {},
      inbox: { loaded: true, items: [decisionPending, durableDecision], unavailable: null },
    } as unknown as Goat2InboxSource;

    const pending = inboxPendingRequestsForThread(source, "t-arch");
    expect(pending?.userInputs).toHaveLength(1);
    const q = pending?.userInputs[0]?.questions[0];
    expect(q?.id).toBe("decision");
    expect(q?.allowCustomAnswer).toBe(true);
    expect(q?.question).toContain("Select archive storage backend");
    expect(q?.question).toContain("Choose where GOAT 2 server archives are stored.");
    expect(q?.options.map((o) => o.value)).toEqual(["opt-a", "opt-b"]);
    expect(q?.options[0]?.description).toContain("Recommended");
    expect(q?.options[1]?.description).toBe("Object storage with cold tier");

    expect(hostInboxItemForPending(source, "t-arch", "req-dec-1")?.id).toBe("pending:t-arch:req-dec-1");
    expect(hostInboxItemForDecision(source, "decision:t-dur:req-dur-1")?.dock?.requestId).toBe("req-dur-1");
  });

  it("marks truncated Hub-forwarded remote approvals without authoritative requestId as not_resumable (open-thread-only)", () => {
    const machine = { nodeId: "node-095", name: "Machine 95" };
    const remoteKey = threadKey("t-remote-95", machine);
    const truncatedRemoteApproval = {
      ...openItem("2026-12-18T00:01:00Z"),
      id: "pending:t-remote-95:remote-node-095-approval",
      machine,
      kind: "approval",
      dock: null,
      from: { threadId: "t-remote-95", threadTitle: "Remote Deploy 95" },
      title: "Approve remote deploy",
      pending: undefined,
      truncated: true,
    };
    const source = {
      connected: true,
      waiting: [],
      cards: {},
      threads: {},
      inbox: { loaded: true, items: [truncatedRemoteApproval], unavailable: null },
    } as unknown as Goat2InboxSource;

    const pending = inboxPendingRequestsForThread(source, remoteKey);
    expect(pending?.approvals).toHaveLength(1);
    expect(pending?.approvals[0]?.responseCapability).toBe("not_resumable");
  });

  describe("requests the host lists without their thread loaded", () => {
    const machine = { nodeId: "peer-west", name: "West Studio" };
    const hostItem = (kind: string | undefined, patch: Record<string, unknown> = {}) => ({
      ...openItem("2026-12-06T03:00:00Z"),
      id: "pending:t1:req-1", kind,
      dock: { threadId: "t1", requestId: "req-1" }, from: { threadId: "t1", threadTitle: "Thread t1" },
      title: "The engine could not start. Retry or drop?",
      pending: { threadId: "t1", requestId: "req-1", questions: [] },
      ...patch,
    });
    // What another machine's asks look like: a summary with no request id of its own (host ws/feeds_inbox.rs).
    const remoteSummary = (kind: string) => hostItem(kind, {
      id: "pending:t1:remote-peer-west-" + kind, machine, dock: null, pending: undefined, truncated: true,
    });
    const requestOf = (item: ReturnType<typeof hostItem>, key = "t1") => {
      const source = { connected: true, waiting: [], cards: {}, threads: {}, inbox: { loaded: true, items: [item], unavailable: null } } as unknown as Goat2InboxSource;
      return inboxPendingRequestsForThread(source, key)!.userInputs[0]!;
    };

    it("offers exactly Resend and Drop, with the failure reason, and no Dismiss", () => {
      const request = requestOf(hostItem("resend", { context: "Codex is not signed in." }));
      expect(request).toMatchObject({ requestId: "req-1", responseCapability: "live", dismissible: false });
      expect(request.questions).toHaveLength(1);
      expect(request.questions[0]).toMatchObject({
        id: "resend",
        header: "Message not confirmed",
        question: "The engine could not start. Retry or drop?\n\nCodex is not signed in.",
        allowCustomAnswer: false,
        multiSelect: false,
        options: [
          { label: "Resend", value: "Resend", description: "Send the message again" },
          { label: "Drop", value: "Drop", description: "Leave it unsent" },
        ],
      });
    });

    it("builds the same resend and sign-in question as the thread's dock", () => {
      for (const kind of ["resend", "signin"]) {
        const docked = inboxDockRequests({
          open: [{ type: "request.opened", requestId: "req-1", runId: "r", itemId: null, kind, summary: "Go on?", context: "Because", at: "2026-12-06T03:00:00Z" }],
          items: {}, caughtUp: true,
        } as unknown as Goat2InboxSource["threads"][string]).userInputs[0];
        expect(requestOf(hostItem(kind, { title: "Go on?", context: "Because" }))).toEqual(docked);
      }
    });

    it("never asks for typed words for a sign-in, secret, handoff, unread question or newer kind", () => {
      for (const kind of ["signin", "secret", "handoff", "question", "newer_kind", undefined]) {
        for (const item of [hostItem(kind), ...(kind ? [remoteSummary(kind)] : [])]) {
          const request = requestOf(item, item.id.includes("remote-") ? threadKey("t1", machine) : "t1");
          expect(request.questions.map((q) => q.allowCustomAnswer), String(kind)).toEqual([false]);
        }
      }
      expect(requestOf(hostItem("secret")).questions[0]?.id).toBe("secret");
      expect(requestOf(hostItem("handoff")).questions[0]?.id).toBe("handoff");
      // The host takes only a dismissal for these until their question is read.
      for (const kind of ["question", "newer_kind"]) {
        expect(requestOf(hostItem(kind))).toMatchObject({ responseCapability: "not_resumable", dismissible: true });
      }
    });

    it("cannot answer another machine's summary before its thread names the request", () => {
      for (const kind of ["resend", "signin", "question"]) {
        expect(requestOf(remoteSummary(kind), threadKey("t1", machine)), kind).toMatchObject({ responseCapability: "not_resumable", dismissible: false });
      }
    });
  });
});
