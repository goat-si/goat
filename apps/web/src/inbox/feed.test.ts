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
const approval = (requestId: string, at: string) => ({ type: "request.opened", requestId, runId: "r", itemId: null, kind: "approval", summary: "Run it?", at }) as unknown as Goat2InboxSource["threads"][string]["open"][number];
const count = (source: Goat2InboxSource) => goat2InboxFeed(source).items.length;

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
      const item = {
        machine, id: "pending:child:req", source: "pending_request", kind: "approval", counted: true,
        from: { threadId: "child", threadTitle: "Child", parentThreadId: "launcher" },
        title: "Run it?", context: "", options: [], recommended: null, expiresAt: null, status: "open", answer: null,
        answeredBy: null, createdAt: "2026-12-06T02:00:00Z", updatedAt: "2026-12-06T02:00:00Z", humanRequired: true,
        routedTo: "person", pending: { threadId: "child", requestId: "req", questions: [] },
      };
      const source = { ...cardSource("studio"), waiting: [], inbox: { loaded: true, items: [item], unavailable: null } } as unknown as Goat2InboxSource;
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
      threads: { [key]: { open: [approval("req", "2026-11-29T00:00:00Z")], items: {}, caughtUp: true } },
    };
    expect(goat2InboxFeed(source).items[0]).toMatchObject({ from: { threadId: key }, pending: { threadId: key } });
  });
  it("leaves usage limits out of both the count and the rows (structure/71 §1: the needs-you strip only)", () => {
    const limit = { ...approval("lim-1", "2026-11-29T00:02:00Z"), kind: "usage_limit", summary: "Limit reached" } as unknown as Goat2InboxSource["threads"][string]["open"][number];
    const thread = { open: [approval("req-1", "2026-11-29T00:00:00Z"), limit], items: {}, caughtUp: true };
    expect(goat2InboxFeed({ connected: true, waiting: ["a"], cards: { a: card("a") }, threads: { a: thread } }).items.map((i) => i.pending?.requestId)).toEqual(["req-1"]);
    const rows = inboxDockRequests(thread);
    expect([...rows.approvals, ...rows.userInputs].map((r) => r.requestId)).toEqual(["req-1"]);
  });
  it("lists each open request of the waiting threads, so two approvals in one thread count two", () => {
    const source: Goat2InboxSource = {
      connected: true,
      waiting: ["a"],
      cards: { a: card("a") },
      threads: { a: { open: [approval("req-1", "2026-11-29T00:00:00Z"), approval("req-2", "2026-11-29T00:01:00Z")], items: {}, caughtUp: true } },
    };
    const feed = goat2InboxFeed(source);
    expect(feed.items.map((i) => i.pending?.requestId)).toEqual(["req-1", "req-2"]);
    expect(feed.items.every((i) => i.status === "open" && i.routedTo === "person" && i.source === "pending_request")).toBe(true);
  });
  it("keeps the count per request while a thread loads: an unloaded thread counts its card's open asks", () => {
    const loaded = { open: [approval("req-1", "2026-11-29T00:00:00Z"), approval("req-2", "2026-11-29T00:01:00Z")], items: {}, caughtUp: true };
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
    const withLoadedOrigin: Goat2InboxSource = {
      connected: true,
      waiting: ["remote-kid"],
      cards: {
        "remote-kid": card("remote-kid", {
          parent: null,
          launchedBy: {
            kind: "launch",
            threadId: "origin-1",
            environmentId: "peer-a",
            environmentLabel: "Origin Host",
            threadTitle: "Snapshot Title",
            via: "delegate_task",
          },
        } as Partial<Card>),
        "origin-1": card("origin-1", { title: "Live Coordinator Title" } as Partial<Card>),
      },
      threads: { "remote-kid": { open: [approval("req-1", "2026-11-29T00:00:00Z")], items: {}, caughtUp: true } },
    };
    expect(goat2InboxFeed(withLoadedOrigin).items[0]?.from).toMatchObject({
      threadId: "remote-kid",
      parentThreadId: "origin-1",
      parentThreadTitle: "Live Coordinator Title",
    });

    const withoutLoadedOrigin: Goat2InboxSource = {
      connected: true,
      waiting: ["remote-kid"],
      cards: {
        "remote-kid": card("remote-kid", {
          parent: null,
          launchedBy: {
            kind: "launch",
            threadId: "origin-2",
            environmentId: "peer-a",
            environmentLabel: "Origin Host",
            threadTitle: "Origin Snapshot Title",
            via: "thread_launch",
          },
        } as Partial<Card>),
      },
      threads: { "remote-kid": { open: [approval("req-2", "2026-11-29T00:00:00Z")], items: {}, caughtUp: true } },
    };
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
    const permReq = {
      requestId: "cua_perm_1",
      runId: "r-1",
      itemId: "it-perm",
      kind: "approval" as const,
      summary: "Grant Accessibility permission for computer use",
      at: "2026-11-29T01:00:00Z",
    };
    const resumeReq = {
      requestId: "cua_resume_1",
      runId: "r-1",
      itemId: "it-resume",
      kind: "approval" as const,
      summary: "Paused, you used the screen",
      at: "2026-11-29T01:01:00Z",
    };
    const permItem = {
      id: "it-perm",
      threadId: "t-cua",
      runId: "r-1",
      type: "approval_request",
      status: "running",
      requestId: "cua_perm_1",
      requestKind: "permission",
      prompt: "Accessibility permission required",
    } as unknown as Goat2InboxSource["threads"][string]["items"][string];
    const resumeItem = {
      id: "it-resume",
      threadId: "t-cua",
      runId: "r-1",
      type: "approval_request",
      status: "running",
      requestId: "cua_resume_1",
      requestKind: "permission",
      prompt: "Paused, you used the screen",
    } as unknown as Goat2InboxSource["threads"][string]["items"][string];

    const source: Goat2InboxSource = {
      connected: true,
      waiting: ["t-cua"],
      cards: { "t-cua": card("t-cua", { openAsks: 2 } as Partial<Card>) },
      threads: {
        "t-cua": {
          open: [permReq, resumeReq],
          items: { "it-perm": permItem, "it-resume": resumeItem },
          caughtUp: true,
        },
      },
    };
    const feed = goat2InboxFeed(source);
    expect(feed.items).toHaveLength(2);
    expect(feed.items.map((item) => item.pending?.requestId)).toEqual(["cua_perm_1", "cua_resume_1"]);
  });

  it("propagates real host routedTo (parent vs person) and escalation metadata from SubscribeInbox (B-F09)", () => {
    const parentItem = {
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
      expiresAt: null,
      status: "open",
      answer: null,
      answeredBy: null,
      createdAt: "2026-12-06T01:00:00Z",
      updatedAt: "2026-12-06T01:00:00Z",
      humanRequired: false,
      routedTo: "parent",
    };
    const escalatedItem = {
      id: "pending:worker-2:req-e1",
      source: "pending_request",
      kind: "question",
      counted: true,
      dock: { threadId: "worker-2", requestId: "req-e1" },
      from: {
        threadId: "worker-2",
        threadTitle: "Worker Two",
        parentThreadId: "coord-1",
        parentThreadTitle: "Coordinator",
      },
      title: "Production DB password?",
      context: "Needs owner confirmation",
      options: [],
      recommended: null,
      expiresAt: null,
      status: "open",
      answer: null,
      answeredBy: null,
      createdAt: "2026-12-06T01:05:00Z",
      updatedAt: "2026-12-06T01:06:00Z",
      humanRequired: true,
      routedTo: "person",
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

    const source = {
      connected: true,
      waiting: [],
      unwatched: ["local-unwatched-should-be-ignored"],
      cards: {
        "local-unwatched-should-be-ignored": card("local-unwatched-should-be-ignored", { openAsks: 1 } as Partial<Card>),
      },
      threads: {},
      inbox: {
        loaded: true,
        items: [parentItem, escalatedItem, usageLimit],
        unavailable: null,
      },
    } as unknown as Goat2InboxSource;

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
    const remoteItem = {
      machine,
      id: "pending:t-remote:req-r1",
      source: "pending_request",
      kind: "approval",
      counted: true,
      dock: { threadId: "t-remote", requestId: "req-r1" },
      from: { threadId: "t-remote", threadTitle: "Remote Deploy" },
      title: "Run production migration?",
      context: "alembic upgrade head",
      options: [],
      recommended: null,
      expiresAt: null,
      status: "open",
      answer: null,
      answeredBy: null,
      createdAt: "2026-12-06T02:00:00Z",
      updatedAt: "2026-12-06T02:00:00Z",
      humanRequired: true,
      routedTo: "person",
      pending: {
        threadId: "t-remote",
        requestId: "req-r1",
        questions: [],
        approval: { kind: "command", prompt: "alembic upgrade head" },
      },
    };
    const source = {
      connected: true,
      waiting: [],
      unwatched: [remoteKey],
      cards: { [remoteKey]: card("t-remote", { machine, openAsks: 1 } as Partial<Card>) },
      threads: {},
      inbox: { loaded: true, items: [remoteItem], unavailable: null },
    } as unknown as Goat2InboxSource;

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
    const decisionPending = {
      id: "pending:t-arch:req-dec-1",
      source: "pending_request",
      kind: "decision",
      counted: true,
      dock: { threadId: "t-arch", requestId: "req-dec-1" },
      from: { threadId: "t-arch", threadTitle: "Archive Strategy" },
      title: "Select archive storage backend",
      context: "Choose where GOAT 2 server archives are stored.",
      options: [
        { id: "opt-a", label: "Option A", consequence: "Local SQLite with WAL snapshots" },
        { id: "opt-b", label: "Option B", consequence: "Object storage with cold tier" },
      ],
      recommended: "opt-a",
      expiresAt: null,
      status: "open",
      answer: null,
      answeredBy: null,
      createdAt: "2026-12-06T03:00:00Z",
      updatedAt: "2026-12-06T03:00:00Z",
      humanRequired: true,
      routedTo: "person",
      pending: {
        threadId: "t-arch",
        requestId: "req-dec-1",
        questions: [],
      },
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
      id: "pending:t-remote-95:remote-node-095-approval",
      machine,
      source: "pending_request",
      kind: "approval",
      counted: true,
      dock: null,
      from: { threadId: "t-remote-95", threadTitle: "Remote Deploy 95" },
      title: "Approve remote deploy",
      context: "",
      options: [],
      recommended: null,
      expiresAt: null,
      status: "open",
      answer: null,
      answeredBy: null,
      createdAt: "2026-12-18T00:01:00Z",
      updatedAt: "2026-12-18T00:01:00Z",
      humanRequired: true,
      routedTo: "person",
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
      id: "pending:t1:req-1", source: "pending_request", kind, counted: true,
      dock: { threadId: "t1", requestId: "req-1" }, from: { threadId: "t1", threadTitle: "Thread t1" },
      title: "The engine could not start. Retry or drop?", context: "", options: [], recommended: null, expiresAt: null,
      status: "open", answer: null, answeredBy: null, createdAt: "2026-12-06T03:00:00Z", updatedAt: "2026-12-06T03:00:00Z",
      humanRequired: true, routedTo: "person", pending: { threadId: "t1", requestId: "req-1", questions: [] }, ...patch,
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
