import { describe, expect, it, vi } from "vitest";
import { CLIENT_FRAME_ID_MAX_UTF16 } from "@goat2/contracts-rs";
import { FakeHost } from "./fakeHost.ts";
import { CLOSED_THREADS_KEPT, HostClient, TOOL_OUTPUT_BATCH_MS, type CacheStorage } from "./client.ts";
import { memoryStorage } from "./outbox.ts";
import { demoWorld, withQueue } from "./demoWorld.ts";
import { botRows, deriveThread, workerThreads } from "./store.ts";
import { deriveThreadCached } from "./HostProvider.tsx";
import type { ClientFrame, CommandBody, HostFrame } from "./wire.ts";
import type { ConnectionState, Transport } from "./transport.ts";

const tick = (ms = 0) => new Promise((r) => setTimeout(r, ms));
const setup = (connect: "open" | "never" = "open", world = demoWorld()) => {
  const fake = new FakeHost(world, { connect, runStepMs: 5 });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  return { fake, client };
};

describe("client + fake host", () => {
  it("starts a thread in a new worktree, on a recorded branch or in an existing worktree, as P5-W's host does", async () => {
    const { client, fake } = setup();
    await tick(5);
    const start = async (workspaceStrategy: Record<string, unknown>) => {
      const r = await client.command({ type: "start_thread", kind: "user", cwd: "/Users/you/api-server", modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" }, workspaceStrategy } as CommandBody);
      expect(r.ok).toBe(true);
      return fake.world.threads[(r as { value: { threadId: string } }).value.threadId]!.card;
    };
    const wt = await start({ type: "worktree", baseRef: "HEAD", startFromOrigin: true });
    expect(wt.workspace).toMatchObject({ mode: "worktree", root: "/Users/you/api-server", baseRef: "HEAD", managed: true, preparation: "ready" });
    expect(wt.workspace!.branch).toMatch(/^goat[/][0-9a-f]{8}$/);
    expect(wt.engine.cwd).toBe(wt.workspace!.worktreePath);
    expect(await start({ type: "worktree", baseRef: "main", branch: "feature/x" })).toMatchObject({ workspace: { branch: "feature/x", baseRef: "main" } });
    const root = await start({ type: "root", branch: "release" });
    expect(root.workspace).toMatchObject({ mode: "local", worktreePath: null, branch: "release", managed: false });
    expect(root.engine.cwd).toBe("/Users/you/api-server");
    const existing = await start({ type: "existing_worktree", worktreePath: "/Users/you/wt/a", branch: "a" });
    expect(existing.workspace).toMatchObject({ mode: "worktree", worktreePath: "/Users/you/wt/a", managed: false, preparation: "ready" });
    expect(existing.engine.cwd).toBe("/Users/you/wt/a");
    // Without a cwd the host's default folder takes the strategy (commands.rs), as here.
    const noCwd = await client.command({ type: "start_thread", kind: "user", modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" }, workspaceStrategy: { type: "root", branch: "main" } } as CommandBody);
    expect(noCwd.ok).toBe(true);
    expect(fake.world.threads[(noCwd as { value: { threadId: string } }).value.threadId]!.card.workspace).toMatchObject({ mode: "local", branch: "main" });
  });
  it("a thread's first message chooses its workspace; a later one with a strategy is refused (P5-W ef82434)", async () => {
    const { client, fake } = setup();
    await tick(5);
    const started = await client.command({ type: "start_thread", kind: "user", cwd: "/Users/you/api-server", modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" } } as CommandBody);
    const threadId = (started as { value: { threadId: string } }).value.threadId;
    const first = await client.command({ type: "send_input", threadId, text: "go", mode: "followup", workspaceStrategy: { type: "worktree", baseRef: "HEAD" } } as CommandBody);
    expect(first.ok).toBe(true);
    const card = fake.world.threads[threadId]!.card;
    expect(card.workspace).toMatchObject({ mode: "worktree", managed: true, preparation: "ready" });
    expect(card.engine.cwd).toBe(card.workspace!.worktreePath);
    expect(await client.command({ type: "send_input", threadId, text: "again", mode: "followup", workspaceStrategy: { type: "root" } } as CommandBody))
      .toMatchObject({ ok: false, error: { reason: "not_allowed", message: "The workspace is chosen with a thread's first message; this thread already has one." } });
    // A thread whose first message chose none: refused too, and the workspace stays unset.
    expect((await client.command({ type: "send_input", threadId: "t-main", text: "plain first", mode: "followup" } as CommandBody)).ok).toBe(true);
    expect(await client.command({ type: "send_input", threadId: "t-main", text: "x", mode: "followup", workspaceStrategy: { type: "root" } } as CommandBody)).toMatchObject({ ok: false, error: { reason: "not_allowed" } });
    expect(fake.world.threads["t-main"]!.card.workspace ?? null).toBeNull();
  });
  it("refuses unavailable workspace commands without changing the world", async () => {
    const { client, fake } = setup();
    await tick(5);
    const before = JSON.stringify(fake.world);
    const requests = [
      { type: "retry_thread", threadId: "t-main" },
      { type: "change_thread_workspace", threadId: "t-main", workspaceStrategy: { type: "root" } },
      { type: "handoff_worktree", threadId: "t-main", branch: "feature" },
    ] satisfies CommandBody[];
    for (const request of requests) {
      expect(await client.command(request)).toMatchObject({ ok: false, error: { code: "unavailable", reason: "not_available" } });
    }
    expect(JSON.stringify(fake.world)).toBe(before);
  });
  it("ignores cursor and future frames and continues processing", async () => {
    const { client, fake } = setup();
    await tick(5);
    const emit = (frame: unknown) => (fake as unknown as { emit: (f: unknown) => void }).emit(frame);
    const before = client.getSnapshot().state;
    emit({ type: "agent_cursor", subId: "s", threadId: "t", snapshot: { identity: { environmentId: "e", runId: "r", turnId: "u", targetId: "tab", generation: 1, sequence: 1 }, phase: "hidden" } });
    emit({ type: "future_frame" });
    await tick();
    expect(client.getSnapshot().state).toBe(before);
    emit({ type: "ping", at: "now" });
    await tick();
    expect(fake.received).toContainEqual({ type: "pong", at: "now" });
    expect(client.getSnapshot().connection).toBe("open");
  });
  it("subscribes to cards and bots, then replays a thread", async () => {
    const { client } = setup();
    await tick(5);
    const s = client.getSnapshot();
    expect(s.connection).toBe("open");
    expect(s.state.cardsCaughtUp).toBe(true);
    const rows = botRows(s.state);
    expect(rows.find((r) => r.botId === "reviewer")).toMatchObject({ name: "Reviewer", state: "needs-you", line: "Your call on #7712" });
    expect(workerThreads(s.state, "t-reviewer").map((c) => c.title)).toEqual(["Fix empty list fallback", "Review #7712", "Review #7709"]);
    const stop = client.watchThread("t-reviewer");
    await tick(5);
    const d = deriveThread(client.getSnapshot().state.threads["t-reviewer"]);
    expect(d.openRequests[0]!.kind).toBe("decision");
    expect(d.entries.map((e) => e.kind)).toEqual(["user", "bot", "child", "ask"]);
    stop();
  });
  it("keeps the transcripts of the 5 most recently closed threads only (perf budget)", async () => {
    const { client } = setup();
    await tick(5);
    const ids = ["t-main", "t-reviewer", "t-auth", "t-csv", "t-cron", "t-copy", "t-billing"];
    for (const id of ids) {
      const stop = client.watchThread(id);
      await tick(5);
      expect(client.getSnapshot().state.threads[id]).toBeDefined();
      stop();
    }
    const kept = Object.keys(client.getSnapshot().state.threads);
    expect(CLOSED_THREADS_KEPT).toBe(5);
    expect(kept.sort()).toEqual(ids.slice(-5).sort());
    // Reopening a kept thread takes it off the closed list; it is not evicted while shown.
    const stop = client.watchThread("t-auth");
    for (const id of ["t-main", "t-reviewer", "t-ci", "t-release", "t-standup"]) { const s = client.watchThread(id); await tick(5); s(); }
    expect(client.getSnapshot().state.threads["t-auth"]).toBeDefined();
    stop();
  });
  it("a cold start from the cache leaves cache mode once the host's cards are caught up (no cards_reset from a cursorless subscribe)", async () => {
    const world = demoWorld();
    const cards = Object.fromEntries(Object.values(world.threads).map((t) => [t.card.id, t.card]));
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: { load: () => ({ cards, bots: {}, lines: {} }), save: () => {} }, demo: "test" });
    expect(client.getSnapshot().fromCache).toBe(true);
    await tick(5);
    expect(client.getSnapshot().state.cardsCaughtUp).toBe(true);
    expect(client.getSnapshot().fromCache).toBe(false);
  });
  it("streamed answer text reaches the derived transcript on every delta while the line fold is reused", async () => {
    const { client, fake } = setup();
    await tick(5);
    const stop = client.watchThread("t-reviewer");
    await tick(5);
    const subId = [...(fake as unknown as { threadSubs: Map<string, string> }).threadSubs].find(([, id]) => id === "t-reviewer")![0];
    const emit = (offset: number, text: string) => (fake as unknown as { emit: (f: unknown) => void }).emit({ type: "text_append", subId, threadId: "t-reviewer", itemId: "it-live", offset, text });
    const view = () => client.getSnapshot().state.threads["t-reviewer"]!;
    const before = deriveThreadCached(view());
    emit(0, "Hel");
    await tick(1);
    const first = deriveThreadCached(view());
    expect(first.entries.at(-1)).toMatchObject({ kind: "bot", text: "Hel", streaming: true });
    emit(3, "lo");
    await tick(1);
    const second = deriveThreadCached(view());
    expect(view().lines).toBe(view().lines);
    expect(second.entries.at(-1)).toMatchObject({ kind: "bot", text: "Hello", streaming: true });
    // Same lines: the finished entries are the same objects (no refold), only the live entry is new.
    expect(second.entries.slice(0, -1)).toEqual(before.entries);
    expect(second.entries[0]).toBe(before.entries[0]);
    stop();
  });
  it("an idle card clears an open thread's live text only once it has applied that run's start (lane E's G12 review P1-2, client card path)", async () => {
    const { client, fake } = setup();
    await tick(5);
    const stop = client.watchThread("t-reviewer");
    await tick(5);
    const f = fake as unknown as { threadSubs: Map<string, string>; cardSubs: Set<string>; emit: (f: unknown) => void };
    const subId = [...f.threadSubs].find(([, id]) => id === "t-reviewer")![0];
    f.emit({ type: "thread_event", subId, threadId: "t-reviewer", line: { v: 1, seq: 1_000_000, at: "2026-11-30T00:00:00Z", type: "run.started", runId: "r-live", inputIds: [], generation: 1, engineRef: null } });
    f.emit({ type: "text_append", subId, threadId: "t-reviewer", itemId: "it-live", offset: 0, text: "1 … 87" });
    await tick(1);
    const view = () => client.getSnapshot().state.threads["t-reviewer"]!;
    expect(view().streaming).toEqual({ "it-live": "1 … 87" });
    const idle = (cardSeq: number, appliedSeq: number) => {
      const card = { ...client.getSnapshot().state.cards["t-reviewer"]!, status: "idle", cardSeq, appliedSeq };
      for (const id of f.cardSubs) f.emit({ type: "card_changed", subId: id, card });
    };
    // A running card first, so the idle ones below are an end (running -> idle).
    const running = { ...client.getSnapshot().state.cards["t-reviewer"]!, status: "running", cardSeq: 899_999 };
    for (const id of f.cardSubs) f.emit({ type: "card_changed", subId: id, card: running });
    await tick(1);
    // An idle card from before the run started (cards and lines travel apart) leaves the text live.
    idle(900_000, 999_999);
    await tick(1);
    expect(view().streaming).toEqual({ "it-live": "1 … 87" });
    // Running again, then the idle card that has applied the run's start ends it.
    for (const id of f.cardSubs) f.emit({ type: "card_changed", subId: id, card: { ...running, cardSeq: 900_001 } });
    await tick(1);
    idle(900_002, 1_000_000);
    await tick(1);
    expect(view().streaming).toEqual({});
    stop();
  });
  it("prunes transcripts restored from the cache to the 5 newest closed threads", () => {
    const world = demoWorld();
    const ids = Object.keys(world.threads).slice(0, 7);
    const cards = Object.fromEntries(ids.map((id, i) => [id, { ...world.threads[id]!.card, updatedAt: "2026-11-29T00:0" + i + ":00Z" }]));
    const lines = Object.fromEntries(ids.map((id) => [id, world.threads[id]!.lines]));
    const fake = new FakeHost(world, { connect: "never" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: { load: () => ({ cards, bots: {}, lines }), save: () => {} }, demo: "test" });
    expect(Object.keys(client.getSnapshot().state.threads).sort()).toEqual(ids.slice(-CLOSED_THREADS_KEPT).sort());
  });
  it("send-first: holds the message while offline", async () => {
    const { client, fake } = setup("never");
    client.sendMessage({ botId: "main" }, "hello", "followup");
    await tick(5);
    expect(client.getSnapshot().outbox[0]!.status).toBe("queued");
    expect(fake.received).toHaveLength(0);
  });
  it("sends once connected; the log line replaces the outbox entry; dedupes a resend", async () => {
    const { client, fake } = setup();
    await tick(5);
    const stop = client.watchThread("t-main");
    client.sendMessage({ botId: "main" }, "hello", "followup");
    await tick(30);
    const snap = client.getSnapshot();
    expect(snap.outbox).toHaveLength(0);
    const d = deriveThread(snap.state.threads["t-main"]);
    expect(d.entries.filter((e) => e.kind === "user").map((e) => (e as { text: string }).text)).toEqual(["hello"]);
    const sent = fake.received.find((f) => f.type === "send_input")!;
    fake.send({ ...sent, reqId: "again" } as typeof sent);
    await tick(5);
    expect(fake.world.threads["t-main"]!.lines.filter((l) => l.type === "input.accepted")).toHaveLength(1);
    stop();
  });
  it("lost reply then explicit Resend settles via the deduplicated result", async () => {
    const { client, fake } = setup();
    await tick(5);
    client.sendMessage({ threadId: "t-main" }, "x", "followup");
    fake.drop();
    await tick(5);
    expect(client.getSnapshot().outbox[0]!.status).toBe("unconfirmed");
    fake.reconnect();
    await tick(5);
    expect(client.getSnapshot().outbox[0]!.status).toBe("unconfirmed");
    client.resend(client.getSnapshot().outbox[0]!.clientRequestId);
    await tick(10);
    const e = client.getSnapshot().outbox[0];
    expect(e === undefined || e.status === "confirmed").toBe(true);
    expect(fake.world.threads["t-main"]!.lines.filter((l) => l.type === "input.accepted")).toHaveLength(1);
  });
  it("resolve_request with an option clears needs-you; queue commands emit input.changed", async () => {
    const { client, fake } = setup("open", withQueue(demoWorld()));
    await tick(5);
    const r = await client.command({ type: "resolve_request", threadId: "t-reviewer", requestId: "req-merge", outcome: "answered", optionId: "fix" });
    expect(r.ok).toBe(true);
    await tick(5);
    expect(client.getSnapshot().state.cards["t-reviewer"]!.status).not.toBe("needs_you");
    const stop = client.watchThread("t-billing");
    await tick(5);
    client.sendMessage({ threadId: "t-billing" }, "second", "followup");
    await tick(10);
    const q = deriveThread(client.getSnapshot().state.threads["t-billing"]).queued;
    expect(q.map((x) => x.text)).toEqual(["Also add a regression test for the sidebar key change", "second"]);
    await client.command({ type: "reorder_queued", threadId: "t-billing", inputIds: [q[1]!.inputId, q[0]!.inputId] });
    await client.command({ type: "edit_queued", threadId: "t-billing", inputId: "in-q1", text: "edited" });
    await tick(5);
    expect(deriveThread(client.getSnapshot().state.threads["t-billing"]).queued.map((x) => x.text)).toEqual(["second", "edited"]);
    const bad = await client.command({ type: "cancel_queued", threadId: "t-billing", inputId: "nope" });
    expect(bad.error?.reason).toBe("not_queued");
    expect(fake.received.some((f) => f.type === "edit_queued")).toBe(true);
    stop();
  });
  it("same clientRequestId with different args is refused", async () => {
    const { client } = setup();
    await tick(5);
    await client.command({ type: "rename_thread", threadId: "t-main", title: "A" }, "fixed-id");
    const r = await client.command({ type: "rename_thread", threadId: "t-main", title: "B" }, "fixed-id");
    expect(r.error?.reason).toBe("idempotency_conflict");
  });
  it("an auth response is refused and its secrets never reach the received log", async () => {
    const { client, fake } = setup();
    await tick(5);
    const secret = "SECRET_SENTINEL_web";
    const cred = await client.command({ type: "provider_auth_respond", instanceId: "codex", flowId: "f", interactionId: "i", response: { type: "credentials", values: { apiKey: secret } } });
    expect(cred.ok).toBe(false);
    expect(cred.error?.reason).toBe("not_available");
    const term = await client.command({ type: "provider_auth_respond", instanceId: "codex", flowId: "f", interactionId: "i", response: { type: "terminal", data: secret } });
    expect(term.ok).toBe(false);
    const recorded = fake.received.filter((f) => f.type === "provider_auth_respond");
    expect(recorded).toHaveLength(2);
    expect(JSON.stringify(fake.received)).not.toContain(secret);
    expect(JSON.stringify(recorded[0])).toContain("apiKey");
  });
  it("a secret answer is refused and its value never reaches the received log or the dedupe cache", async () => {
    const { client, fake } = setup();
    await tick(5);
    const secret = "SECRET_SENTINEL_answer";
    const body = { type: "answer_secret_request", threadId: "t-main", requestId: "rq-1", answer: { type: "save_login", username: secret, password: secret } } satisfies CommandBody<"answer_secret_request">;
    const r = await client.command(body, "fixed-secret-id");
    expect(r.ok).toBe(false);
    expect(r.error?.reason).toBe("not_available");
    // The same request id again still gets the refusal: nothing was cached under it.
    const again = await client.command({ ...body, answer: { type: "decline" } }, "fixed-secret-id");
    expect(again.error?.reason).toBe("not_available");
    const cache = JSON.stringify([...(fake as unknown as { results: Map<string, unknown> }).results]);
    for (const kept of [JSON.stringify(fake.received), cache]) {
      expect(kept).not.toContain("SECRET_SENTINEL");
    }
    expect(JSON.stringify(fake.received)).toContain("save_login");
  });
  it("provider environment values and config paths never reach the received log or the dedupe cache", async () => {
    const { client, fake } = setup();
    await tick(5);
    const secret = "SECRET_SENTINEL_env";
    const path = "/Users/SECRET_SENTINEL_path/.codex";
    const body = { type: "set_provider_instance", instanceId: "codex", driver: "codex", enabled: true, config: { homePath: path, binaryPath: null }, environment: [{ name: "OPENAI_API_KEY", value: secret, sensitive: true }, { name: "OLD", value: null }] } satisfies CommandBody<"set_provider_instance">;
    const r = await client.command(body, "fixed-provider-id");
    expect(r.ok).toBe(false);
    expect(r.error?.reason).toBe("not_available");
    // The same request id again still gets the refusal, not an idempotency conflict.
    const again = await client.command({ ...body, enabled: false }, "fixed-provider-id");
    expect(again.error?.reason).toBe("not_available");
    const cache = JSON.stringify([...(fake as unknown as { results: Map<string, unknown> }).results]);
    for (const kept of [JSON.stringify(fake.received), cache]) {
      expect(kept).not.toContain("SECRET_SENTINEL");
    }
    expect(JSON.stringify(fake.received)).toContain("OPENAI_API_KEY");
    expect(JSON.stringify(fake.received)).toContain("homePath");
  });
  it("pins, reorders and unpins a thread with v1 semantics", async () => {
    const { client, fake } = setup();
    await tick(5);
    const card = () => fake.world.threads["t-main"]!.card;
    expect((await client.command({ type: "pin_thread", threadId: "t-main", orderKey: "a0" })).ok).toBe(true);
    const pinnedAt = card().pinnedAt;
    expect(pinnedAt).toBeTruthy();
    expect(card().pinOrderKey).toBe("a0");
    // Pinning again changes nothing (v1 keeps the time and key).
    await client.command({ type: "pin_thread", threadId: "t-main", orderKey: "a9" });
    expect(card().pinOrderKey).toBe("a0");
    expect(card().pinnedAt).toBe(pinnedAt);
    await client.command({ type: "reorder_pinned_thread", threadId: "t-main", orderKey: "a1" });
    expect(card().pinOrderKey).toBe("a1");
    await client.command({ type: "unpin_thread", threadId: "t-main" });
    expect("pinnedAt" in card()).toBe(false);
    expect("pinOrderKey" in card()).toBe(false);
    const missing = await client.command({ type: "unpin_thread", threadId: "nope" });
    expect(missing.error?.reason).toBe("thread_not_found");
  });
});

describe("cold start from the cache against the real host", () => {
  // The real host answers subscribe_cards without a cursor with every current card and no cards_reset; after a host
  // crash its index starts a new epoch whose cardSeqs begin low again (gap G3: a needs_you thread stayed "Working").
  class ScriptedTransport implements Transport {
    state: ConnectionState = "connecting";
    sent: ClientFrame[] = [];
    private frameCbs = new Set<(f: HostFrame) => void>();
    private stateCbs = new Set<(s: ConnectionState) => void>();
    send(frame: ClientFrame) { this.sent.push(frame); }
    onFrame(cb: (f: HostFrame) => void) { this.frameCbs.add(cb); return () => { this.frameCbs.delete(cb); }; }
    onState(cb: (s: ConnectionState) => void) { this.stateCbs.add(cb); return () => { this.stateCbs.delete(cb); }; }
    open() { this.state = "open"; for (const cb of this.stateCbs) cb("open"); }
    emit(frame: HostFrame) { for (const cb of this.frameCbs) cb(frame); }
    close() { this.state = "closed"; for (const cb of this.stateCbs) cb("closed"); }
  }

  // G28 (owner 2026-12-01): lines a cache kept under an older host replay rule, or a finished thread's cached tail with
  // no question in it, must not be trusted; the thread starts again from the host's replay start.
  const finishedCard = () => {
    const card = { ...demoWorld().threads["t-main"]!.card, latestRunOutcome: "completed" as const };
    delete (card as { activeRunId?: unknown }).activeRunId;
    return card;
  };
  const question = (seq: number) => ({ v: 1, seq, at: "2026-11-30T00:00:00Z", type: "input.accepted" as const, inputId: `i${seq}`, from: { kind: "user" as const }, mode: "followup" as const, text: "q", clientRequestId: `c${seq}` });
  const done = (seq: number) => ({ v: 1, seq, at: "2026-11-30T00:00:00Z", type: "run.finished" as const, runId: `r${seq}`, outcome: "completed" as const });
  const subscribes = (t: ScriptedTransport) => t.sent.filter((f): f is Extract<ClientFrame, { type: "subscribe_thread" }> => f.type === "subscribe_thread");

  it("keeps same-id cards and subscriptions on different machines separate", () => {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
    transport.open();
    const cardsSub = transport.sent.find(f => f.type === "subscribe_cards")!;
    if (cardsSub.type !== "subscribe_cards") throw new Error("missing cards subscription");
    const card = demoWorld().threads["t-main"]!.card;
    const machine = { nodeId: "peer-a", name: "Peer A" };
    transport.emit({ type: "card_changed", subId: cardsSub.subId, card });
    transport.emit({ type: "card_changed", subId: cardsSub.subId, card: { ...card, machine, title: "Remote" } });
    const key = `:remote:${JSON.stringify([machine.nodeId, card.id])}`;
    expect(client.getSnapshot().state.cards[card.id]?.title).toBe(card.title);
    expect(client.getSnapshot().state.cards[key]?.title).toBe("Remote");
    const unwatchLocal = client.watchThread(card.id);
    const unwatchRemote = client.watchThread(key);
    const [local, remote] = subscribes(transport).slice(-2);
    expect(local).toMatchObject({ threadId: card.id });
    expect(remote).toMatchObject({ threadId: card.id, machine });
    transport.emit({ type: "thread_caught_up", subId: remote!.subId, threadId: card.id, machine, cursor: { epoch: "e", seq: 1 } });
    expect(client.getSnapshot().state.threads[key]?.caughtUp).toBe(true);
    expect(client.getSnapshot().state.threads[card.id]?.caughtUp).toBe(false);
    transport.emit({ type: "card_removed", subId: cardsSub.subId, threadId: card.id, machine, cardSeq: card.cardSeq + 1 });
    expect(client.getSnapshot().state.cards[key]).toBeUndefined();
    expect(client.getSnapshot().state.cards[card.id]).toBeDefined();
    unwatchLocal(); unwatchRemote();
  });

  it("routes remote history and reports subscription failures until retry", async () => {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
    transport.open();
    const cardsSub = transport.sent.find(f => f.type === "subscribe_cards")!;
    if (cardsSub.type !== "subscribe_cards") throw new Error("missing cards subscription");
    const card = demoWorld().threads["t-main"]!.card;
    const machine = { nodeId: "peer-a", name: "Peer A" };
    const key = `:remote:${JSON.stringify([machine.nodeId, card.id])}`;
    transport.emit({ type: "card_changed", subId: cardsSub.subId, card: { ...card, machine } });
    client.getSnapshot();
    const stop = client.watchThread(key);
    const first = subscribes(transport).at(-1)!;
    transport.emit({ type: "error", subId: first.subId, code: "unavailable", message: "Peer offline" });
    expect(client.getSnapshot().state.threads[key]?.subscriptionError).toBe("Peer offline");
    client.retryThreadView(key);
    const retry = subscribes(transport).at(-1)!;
    expect(retry.subId).not.toBe(first.subId);
    expect(retry).toMatchObject({ threadId: card.id, machine, after: null });
    transport.emit({ type: "thread_caught_up", subId: first.subId, threadId: card.id, machine, cursor: { epoch: "e", seq: 1 } });
    expect(client.getSnapshot().state.threads[key]?.caughtUp).toBe(false);
    const fold = { activeRunId: null, activeRunInputIds: [], activeRunReachedEngine: false, heldInputs: [], runningChildIds: [], lastRunOutcome: null, counters: { inputs: 0, runs: 0, items: 0 }, queuedInputs: [], openRequests: [] };
    transport.emit({ type: "thread_event", subId: retry.subId, threadId: card.id, machine, line: { v: 1, seq: 10, at: "2026-11-30T00:00:00Z", type: "checkpoint", card, fold } });
    client.readOlder(key);
    const older = transport.sent.at(-1)!;
    expect(older).toMatchObject({ type: "read_page", threadId: card.id, machine, before: 10 });
    if (older.type !== "read_page") throw new Error("missing older request");
    transport.emit({ type: "error", reqId: older.reqId, code: "unavailable", message: "History unavailable" });
    expect(client.getSnapshot().state.threads[key]?.pageError).toBe("History unavailable");
    client.readOlder(key);
    const olderRetry = transport.sent.at(-1)!;
    expect(olderRetry).toMatchObject({ type: "read_page", threadId: card.id, machine, before: 10 });
    if (olderRetry.type !== "read_page") throw new Error("missing older retry");
    transport.emit({ type: "page", reqId: olderRetry.reqId, threadId: card.id, machine, lines: [], hasMore: false });
    expect(client.getSnapshot().state.threads[key]).toMatchObject({ pageError: null, hasOlder: false });
    const page = client.readAgentHistoryPage(key, 10);
    const request = transport.sent.at(-1)!;
    expect(request).toMatchObject({ type: "read_page", threadId: card.id, machine, before: 10 });
    if (request.type !== "read_page") throw new Error("missing page request");
    transport.emit({ type: "error", reqId: request.reqId, code: "unavailable", message: "Peer offline" });
    await expect(page.promise).rejects.toThrow("Peer offline");
    transport.emit({ type: "error", subId: retry.subId, code: "unavailable", message: "Peer offline" });
    stop();
    const stopAgain = client.watchThread(key);
    const reopened = subscribes(transport).at(-1)!;
    expect(client.getSnapshot().state.threads[key]?.subscriptionError).toBeNull();
    transport.emit({ type: "thread_caught_up", subId: reopened.subId, threadId: card.id, machine, cursor: { epoch: "e", seq: 10 } });
    expect(client.getSnapshot().state.threads[key]).toMatchObject({ caughtUp: true, subscriptionError: null });
    stopAgain();
  });

  it("drops a cached thread kept under another replay rule and subscribes again without a cursor (G28)", () => {
    const transport = new ScriptedTransport();
    const card = finishedCard();
    let saved: Parameters<CacheStorage["save"]>[0] | null = null;
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: { load: () => ({ cards: { "t-main": card }, bots: {}, lines: { "t-main": [question(9), done(10)] } }), save: (s) => { saved = s; } }, demo: null });
    transport.open();
    const stop = client.watchThread("t-main");
    const resumed = subscribes(transport).at(-1)!;
    expect(resumed.after).toEqual({ epoch: card.epoch, seq: 10 });
    // The host answers under rule 1; the lines were kept before rules were kept (rule 0).
    transport.emit({ type: "thread_caught_up", subId: resumed.subId, threadId: "t-main", cursor: { epoch: card.epoch, seq: 10 }, replayRule: 1 });
    expect(transport.sent.some((f) => f.type === "unsubscribe" && f.subId === resumed.subId)).toBe(true);
    const fresh = subscribes(transport).at(-1)!;
    expect(fresh.subId).not.toBe(resumed.subId);
    expect(fresh.after).toBeNull();
    expect(client.getSnapshot().state.threads["t-main"]!.lines).toEqual([]);
    // The fresh answer is kept with its rule, and the cache saves it.
    transport.emit({ type: "thread_event", subId: fresh.subId, threadId: "t-main", line: question(9) });
    transport.emit({ type: "thread_caught_up", subId: fresh.subId, threadId: "t-main", cursor: { epoch: card.epoch, seq: 9 }, replayRule: 1 });
    expect(subscribes(transport)).toHaveLength(2);
    expect(client.getSnapshot().state.threads["t-main"]).toMatchObject({ caughtUp: true, replayRule: 1 });
    expect(saved!.replayRules).toEqual({ "t-main": 1 });
    stop();
  });

  it("resumes a cached thread kept under the host's current replay rule (G28)", () => {
    const transport = new ScriptedTransport();
    const card = finishedCard();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: { load: () => ({ cards: { "t-main": card }, bots: {}, lines: { "t-main": [question(9), done(10)] }, replayRules: { "t-main": 1 } }), save: () => {} }, demo: null });
    transport.open();
    const stop = client.watchThread("t-main");
    const resumed = subscribes(transport).at(-1)!;
    transport.emit({ type: "thread_caught_up", subId: resumed.subId, threadId: "t-main", cursor: { epoch: card.epoch, seq: 10 }, replayRule: 1 });
    expect(subscribes(transport)).toHaveLength(1);
    expect(client.getSnapshot().state.threads["t-main"]!.lines.map((l) => l.seq)).toEqual([9, 10]);
    stop();
  });

  it("starts a finished thread again when its cached lines hold no question; a running one resumes (G28)", () => {
    const transport = new ScriptedTransport();
    const card = finishedCard();
    const running = { ...card, threadId: "t-run", activeRunId: "r-live" } as typeof card;
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: { load: () => ({ cards: { "t-main": card, "t-run": running }, bots: {}, lines: { "t-main": [done(10)], "t-run": [done(10)] }, replayRules: { "t-main": 1, "t-run": 1 } }), save: () => {} }, demo: null });
    transport.open();
    const stopMain = client.watchThread("t-main");
    expect(subscribes(transport).at(-1)).toMatchObject({ threadId: "t-main", after: null });
    expect(client.getSnapshot().state.threads["t-main"]!.lines).toEqual([]);
    const stopRun = client.watchThread("t-run");
    expect(subscribes(transport).at(-1)).toMatchObject({ threadId: "t-run", after: { epoch: card.epoch, seq: 10 } });
    stopMain(); stopRun();
  });

  it("keeps detached history replies, errors and late cancellations out of the transcript", async () => {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    transport.open();
    const stop = client.watchThread("t");
    const before = client.getSnapshot().state.threads.t;
    let notifications = 0;
    const unsubscribe = client.subscribe(() => { notifications++; });
    const request = client.readAgentHistoryPage("t", 500);
    const frame = transport.sent.at(-1)!;
    if (frame.type !== "read_page") throw new Error("expected read_page");
    transport.emit({ type: "page", reqId: frame.reqId, threadId: "t", lines: [], hasMore: true });
    expect((await request.promise).hasMore).toBe(true);
    expect(client.getSnapshot().state.threads.t).toBe(before);
    expect(notifications).toBe(0);
    const cancelled = client.readAgentHistoryPage("t", 200);
    const late = transport.sent.at(-1)!;
    if (late.type !== "read_page") throw new Error("expected read_page");
    cancelled.cancel();
    await expect(cancelled.promise).rejects.toThrow("cancelled");
    transport.emit({ type: "page", reqId: late.reqId, threadId: "t", lines: [], hasMore: false });
    const failed = client.readAgentHistoryPage("t", 100);
    const errorRequest = transport.sent.at(-1)!;
    if (errorRequest.type !== "read_page") throw new Error("expected read_page");
    transport.emit({ type: "error", reqId: errorRequest.reqId, code: "not_available", message: "unavailable" });
    await expect(failed.promise).rejects.toThrow("unavailable");
    expect(client.getSnapshot().state.threads.t).toBe(before);
    expect(notifications).toBe(0);
    const disconnected = client.readAgentHistoryPage("t", 100);
    transport.close();
    await expect(disconnected.promise).rejects.toThrow("Lost the connection");
    unsubscribe(); stop();
  });

  it("expires cancelled detached requests and ignores late pages", async () => {
    vi.useFakeTimers();
    try {
      const transport = new ScriptedTransport();
      const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
      client.commandTimeoutMs = 100;
      transport.open();
      const stop = client.watchThread("t");
      const before = client.getSnapshot().state.threads.t;
      let notifications = 0;
      const off = client.subscribe(() => { notifications++; });
      const registry = (client as unknown as { agentPages: Map<string, unknown> }).agentPages;
      const ids: string[] = [];
      for (let i = 0; i < 5; i++) {
        const request = client.readAgentHistoryPage("t", 100);
        const frame = transport.sent.at(-1)!;
        if (frame.type !== "read_page") throw new Error("expected read_page");
        ids.push(frame.reqId);
        request.cancel();
        await expect(request.promise).rejects.toThrow("cancelled");
      }
      expect(new Set(ids).size).toBe(5);
      expect(registry.size).toBe(5);
      transport.emit({ type: "page", reqId: ids[0]!, threadId: "t", lines: [], hasMore: false });
      expect(registry.size).toBe(4);
      vi.advanceTimersByTime(100);
      expect(registry.size).toBe(0);
      transport.emit({ type: "page", reqId: ids[1]!, threadId: "t", lines: [], hasMore: false });
      expect(client.getSnapshot().state.threads.t).toBe(before);
      expect(notifications).toBe(0);
      off(); stop();
    } finally { vi.useRealTimers(); }
  });

  it("merges and notifies ordinary scrollback while a detached request is pending", async () => {
    const transport = new ScriptedTransport();
    const card = demoWorld().threads["t-main"]!.card;
    const line = (seq: number) => ({ v: 1, seq, at: "2026-11-30T00:00:00Z", type: "run.finished" as const, runId: `r${seq}`, outcome: "completed" as const });
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: { load: () => ({ cards: { "t-main": card }, bots: {}, lines: { "t-main": [line(10)] } }), save: () => {} }, demo: null });
    transport.open();
    const stop = client.watchThread("t-main");
    let notifications = 0;
    const off = client.subscribe(() => { notifications++; });
    const detached = client.readAgentHistoryPage("t-main", 10);
    const detachedFrame = transport.sent.at(-1)!;
    if (detachedFrame.type !== "read_page") throw new Error("expected read_page");
    client.readOlder("t-main");
    const ordinary = transport.sent.at(-1)!;
    if (ordinary.type !== "read_page") throw new Error("expected read_page");
    const beforeReply = notifications;
    transport.emit({ type: "page", reqId: detachedFrame.reqId, threadId: "t-main", lines: [line(2)], hasMore: false });
    await detached.promise;
    expect(notifications).toBe(beforeReply);
    expect(client.getSnapshot().state.threads["t-main"]!.lines.map(l => l.seq)).toEqual([10]);
    transport.emit({ type: "page", reqId: ordinary.reqId, threadId: "t-main", lines: [line(5)], hasMore: true });
    expect(client.getSnapshot().state.threads["t-main"]!.lines.map(l => l.seq)).toEqual([5, 10]);
    expect(notifications).toBeGreaterThan(beforeReply);
    off(); stop();
  });

  it("settles a failed scrollback request and allows a successful retry", () => {
    const transport = new ScriptedTransport();
    const card = demoWorld().threads["t-main"]!.card;
    const line = { v: 1, seq: 10, at: "2026-11-30T00:00:00Z", type: "run.finished" as const, runId: "r", outcome: "completed" as const };
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: { load: () => ({ cards: { "t-main": card }, bots: {}, lines: { "t-main": [line] } }), save: () => {} }, demo: null });
    transport.open();
    const stop = client.watchThread("t-main");
    client.readOlder("t-main");
    const first = transport.sent.at(-1)!;
    if (first.type !== "read_page") throw new Error("expected read_page");
    transport.emit({ type: "error", reqId: first.reqId, code: "internal", message: "page failed" });
    expect(client.getSnapshot().state.threads["t-main"]).toMatchObject({ pageReqId: null, pageError: "page failed", hasOlder: true });
    client.readOlder("t-main");
    const retry = transport.sent.at(-1)!;
    if (retry.type !== "read_page") throw new Error("expected retry");
    expect(retry.reqId).not.toBe(first.reqId);
    expect(client.getSnapshot().state.threads["t-main"]!.pageError).toBeNull();
    transport.emit({ type: "page", reqId: retry.reqId, threadId: "t-main", lines: [], hasMore: false });
    expect(client.getSnapshot().state.threads["t-main"]).toMatchObject({ pageReqId: null, pageError: null, hasOlder: false });
    stop();
  });

  it("keeps thread subscription ids within the contract for long thread ids on watch and reconnect", () => {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const threadId = "t".repeat(1000);
    transport.open();
    const stop = client.watchThread(threadId);
    transport.close();
    transport.open();
    const frames = transport.sent.filter((f) => f.type === "subscribe_thread");
    expect(frames).toHaveLength(2);
    expect(frames.map((frame) => frame.subId)).toEqual(["thread-2", "thread-4"]);
    for (const frame of frames) {
      expect(frame).toMatchObject({ type: "subscribe_thread", threadId, after: null });
      expect(frame.subId.length).toBeGreaterThan(0);
      expect(frame.subId.length).toBeLessThanOrEqual(CLIENT_FRAME_ID_MAX_UTF16);
      expect(frame.subId).not.toContain(threadId);
    }
    expect(frames[0]!.subId).not.toBe(frames[1]!.subId);
    stop();
    expect(transport.sent.at(-1)).toEqual({ type: "unsubscribe", subId: frames[1]!.subId });
  });

  it("resumes a terminal with the last opaque cursor and grid and ignores stale output", () => {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const frames: HostFrame[] = [];
    const stop = client.watchTerminal("t1", { cols: 120, rows: 30 }, (frame) => frames.push(frame));
    transport.open();
    const first = transport.sent.findLast((f) => f.type === "subscribe_terminal");
    expect(first).toMatchObject({ terminalId: "t1", cols: 120, rows: 30 });
    const cursor = { epoch: 44, position: 991 };
    const output = { type: "terminal_output" as const, subId: first!.subId, terminalId: "t1", cursor, data: "é" };
    transport.emit(output);
    client.resizeTerminal("t1", { cols: 90, rows: 40 });
    transport.close();
    transport.open();
    const resumed = transport.sent.findLast((f) => f.type === "subscribe_terminal");
    expect(resumed).toMatchObject({ terminalId: "t1", after: cursor, cols: 90, rows: 40 });
    expect(resumed!.subId).not.toBe(first!.subId);
    transport.emit(output);
    transport.emit({ ...output, subId: resumed!.subId, terminalId: "t2" });
    const reset = { ...output, subId: resumed!.subId, cursor: { epoch: 56, position: 3 }, data: "new", reset: true, gap: true };
    transport.emit(reset);
    stop();
    transport.emit(reset);
    expect(frames).toEqual([output, reset]);
    expect(transport.sent.at(-1)).toEqual({ type: "unsubscribe", subId: resumed!.subId });
  });

  it("shows the overflow notice once, replaces only the affected subscription and never replays dropped input", async () => {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const frames: HostFrame[] = [];
    const other: HostFrame[] = [];
    client.watchTerminal("t1", { cols: 120, rows: 30 }, (frame) => frames.push(frame));
    client.watchTerminal("t10", { cols: 80, rows: 24 }, (frame) => other.push(frame));
    transport.open();
    const first = transport.sent.find((f) => f.type === "subscribe_terminal" && f.terminalId === "t1")!;
    if (first.type !== "subscribe_terminal") throw new Error("Expected a terminal subscription");
    const cursor = { epoch: 44, position: 991 };
    const output = { type: "terminal_output" as const, subId: first.subId, terminalId: "t1", cursor, data: "echo" };
    transport.emit(output);
    client.resizeTerminal("t1", { cols: 90, rows: 40 });
    const paste = client.writeTerminal("t1", "a".repeat(300_000));
    const settled = paste.then(() => "resolved", (error: unknown) => error);
    await Promise.resolve();
    // The host's one notice of the episode (goat2-host terminal/ws.rs INPUT_OVERFLOW).
    const overflow = { type: "error" as const, code: "terminal_error", message: "t1: input dropped: the terminal core is not keeping up; type or paste it again" };
    transport.emit(overflow);
    const subs = transport.sent.filter((f) => f.type === "subscribe_terminal");
    expect(subs.map((f) => f.terminalId)).toEqual(["t1", "t10", "t1"]);
    const resumed = subs[2]!;
    expect(resumed).toMatchObject({ after: cursor, cols: 90, rows: 40 });
    expect(resumed.subId).not.toBe(first.subId);
    expect(transport.sent).toContainEqual({ type: "unsubscribe", subId: first.subId });
    transport.emit(output);
    // The view shows the notice (the drawer prints it once); the cut paste adds no second message.
    expect(frames).toEqual([output, overflow]);
    expect(other).toEqual([]);
    expect(await settled).toBe("resolved");
    expect(transport.sent.filter((f) => f.type === "terminal_input").map((f) => f.data.length)).toEqual(Array(8).fill(32768));
    await client.writeTerminal("t1", "new input");
    expect(transport.sent.at(-1)).toEqual({ type: "terminal_input", terminalId: "t1", data: "new input" });
  });

  it("routes unscoped terminal errors to every active view of the named terminal", () => {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const grid = { cols: 80, rows: 24 };
    const first: HostFrame[] = [];
    const second: HostFrame[] = [];
    const other: HostFrame[] = [];
    const stop = client.watchTerminal("t1", grid, (frame) => first.push(frame));
    client.watchTerminal("t1", grid, (frame) => second.push(frame));
    client.watchTerminal("t10", grid, (frame) => other.push(frame));
    transport.open();

    const error = { type: "error" as const, code: "terminal_error", message: "t1: terminal t1 is not attached" };
    transport.emit(error);
    expect(first).toEqual([error]);
    expect(second).toEqual([error]);
    expect(other).toEqual([]);

    stop();
    const writeError = { ...error, message: "t1: core write failed: connection closed" };
    transport.emit(writeError);
    transport.emit({ ...error, code: "invalid_request" });
    transport.emit({ ...error, message: "unscoped failure" });
    expect(first).toEqual([error]);
    expect(second).toEqual([error, writeError]);
    expect(other).toEqual([]);
  });

  it("the host's current cards replace cached ones with a higher cardSeq, and cards it no longer has are dropped", () => {
    const world = demoWorld();
    const live = world.threads["t-main"]!.card;
    const gone = world.threads["t-reviewer"]!.card;
    const cache: CacheStorage = {
      load: () => ({
        cards: {
          [live.id]: { ...live, status: "running", cardSeq: 900 },
          [gone.id]: { ...gone, cardSeq: 901 },
        },
        bots: {},
      }),
      save: () => {},
    };
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache, demo: null });
    expect(client.getSnapshot().state.cards[live.id]!.status).toBe("running");
    transport.open();
    const sub = transport.sent.find((f) => f.type === "subscribe_cards") as Extract<ClientFrame, { type: "subscribe_cards" }>;
    expect(sub.after).toBeNull();
    // New epoch after a crash: the card is needs_you now and its cardSeq starts low again.
    transport.emit({ type: "card_changed", subId: sub.subId, card: { ...live, status: "needs_you", cardSeq: 4 } });
    transport.emit({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "new-epoch", cardSeq: 4 } });
    const cards = client.getSnapshot().state.cards;
    expect(cards[live.id]!.status).toBe("needs_you");
    expect(cards[gone.id]).toBeUndefined();
  });
});

describe("tool output batching (P3-R)", () => {
  it("wakes listeners once per 100ms for tool output, never replacing the thread view; other changes flush it at once", async () => {
    const { client, fake } = setup();
    await tick(5);
    const stop = client.watchThread("t-reviewer");
    await tick(5);
    const subId = [...(fake as unknown as { threadSubs: Map<string, string> }).threadSubs].find(([, id]) => id === "t-reviewer")![0];
    const emit = (f: Record<string, unknown>) => (fake as unknown as { emit: (f: unknown) => void }).emit({ subId, threadId: "t-reviewer", ...f });
    const view = client.getSnapshot().state.threads["t-reviewer"]!;
    let wakes = 0;
    const off = client.subscribe(() => { wakes++; });
    let text = "";
    for (let i = 0; i < 30; i++) {
      emit({ type: "text_append", itemId: "cmd", offset: text.length, text: "line " + i + "\n", streamKind: "command_output" });
      text += "line " + i + "\n";
    }
    await tick(10);
    // The snapshot already holds every delta; listeners have not been woken yet.
    expect(client.getSnapshot().state.toolOutput["t-reviewer"]!.cmd!.text).toBe(text);
    expect(wakes).toBe(0);
    await tick(TOOL_OUTPUT_BATCH_MS + 20);
    expect(wakes).toBe(1);
    expect(client.getSnapshot().state.threads["t-reviewer"]).toBe(view);
    // Answer text is not batched, and it delivers a pending tool-output batch with it.
    emit({ type: "text_append", itemId: "cmd", offset: text.length, text: "more", streamKind: "command_output" });
    emit({ type: "text_append", itemId: "answer", offset: 0, text: "Hi" });
    await tick(5);
    expect(wakes).toBe(2);
    await tick(TOOL_OUTPUT_BATCH_MS + 20);
    expect(wakes).toBe(2);
    off();
    stop();
    // A closed thread keeps its lines but not its live tool output.
    expect(client.getSnapshot().state.toolOutput["t-reviewer"]).toBeUndefined();
  });
});

describe("projects feed (subscribe_projects)", () => {
  const at = "2026-11-29T00:00:00Z";
  const project = (id: string) => ({ id, title: id, workspaceRoot: "/p/" + id, defaultModelSelection: null, scripts: [], createdAt: at, updatedAt: at, deletedAt: null });
  it("delivers the host's list, replays it to a later watcher, drops a stale subscription's list and reports a refusal", async () => {
    const { client, fake } = setup();
    await tick(5);
    const seen: unknown[] = [];
    const stop = client.watchProjects((f) => seen.push(f));
    await tick(5);
    const subs = (fake as unknown as { projectSubs: Set<string>; emit: (f: unknown) => void });
    const [subId] = [...subs.projectSubs];
    expect(seen.at(-1)).toEqual({ projects: [], unavailable: null });
    subs.emit({ type: "projects", subId, projects: [project("a")] });
    await tick(5);
    expect(seen.at(-1)).toEqual({ projects: [project("a")], unavailable: null });
    subs.emit({ type: "projects", subId: "projects-stale", projects: [project("x")] });
    await tick(5);
    expect(seen).toHaveLength(2);
    const late: unknown[] = [];
    const stopLate = client.watchProjects((f) => late.push(f));
    expect(late).toEqual([{ projects: [project("a")], unavailable: null }]);
    // A host whose projects module has not landed refuses the subscription: the feed is empty and says why.
    subs.emit({ type: "error", subId, code: "not_available", message: "projects are not available on this host" });
    await tick(5);
    expect(seen.at(-1)).toEqual({ projects: [], unavailable: "projects are not available on this host" });
    stopLate();
    stop();
  });
});

describe("fleet feed (subscribe_fleet, lane R-E)", () => {
  const machine = (name: string) => ({ status: { machine: { nodeId: "dev-1", name }, state: "online" as const } });
  it("holds one subscription for many watchers, keeps the last snapshot while disconnected and renews only on reconnect", async () => {
    const { client, fake } = setup();
    await tick(5);
    const subscribes = () => fake.received.filter((f) => (f as { type: string }).type === "subscribe_fleet").length;
    const seen: unknown[] = [];
    const stop = client.watchFleet((f) => seen.push(f));
    const other: unknown[] = [];
    const stopOther = client.watchFleet((f) => other.push(f));
    await tick(5);
    expect(subscribes()).toBe(1);
    const hidden = fake as unknown as { fleetSubs: Set<string>; emit: (f: unknown) => void };
    const [subId] = [...hidden.fleetSubs];
    hidden.emit({ type: "fleet", subId, snapshot: { machines: [machine("Box")] } });
    await tick(5);
    expect(seen.at(-1)).toEqual({ snapshot: { machines: [machine("Box")] }, unavailable: null });
    expect(other.at(-1)).toEqual(seen.at(-1));
    // A frame for an older subscription is ignored.
    hidden.emit({ type: "fleet", subId: "fleet-stale", snapshot: { machines: [] } });
    await tick(5);
    expect((seen.at(-1) as { snapshot: { machines: unknown[] } }).snapshot.machines).toHaveLength(1);
    // Disconnected: nothing clears the shown snapshot; reconnect renews the one subscription.
    const before = seen.length;
    fake.drop();
    await tick(5);
    expect(seen.length).toBe(before);
    fake.reconnect();
    await tick(5);
    expect(subscribes()).toBe(2);
    // A later watcher gets the last snapshot at once, without a new subscription.
    const late: unknown[] = [];
    const stopLate = client.watchFleet((f) => late.push(f));
    expect((late[0] as { snapshot: { machines: unknown[] } }).snapshot.machines.length).toBeGreaterThan(0);
    expect(subscribes()).toBe(2);
    // A refusal keeps the last snapshot and says why.
    const [renewed] = [...hidden.fleetSubs];
    hidden.emit({ type: "error", subId: renewed, code: "not_available", message: "no fleet here" });
    await tick(5);
    expect(seen.at(-1)).toMatchObject({ unavailable: "no fleet here" });
    expect((seen.at(-1) as { snapshot: unknown }).snapshot).not.toBeNull();
    stopLate(); stopOther(); stop();
    expect(fake.received.at(-1)).toEqual({ type: "unsubscribe", subId: renewed });
  });
});
describe("providers feed state (P3-A usage ring)", () => {
  class Scripted implements Transport {
    state: ConnectionState = "connecting";
    sent: ClientFrame[] = [];
    private frameCbs = new Set<(f: HostFrame) => void>();
    private stateCbs = new Set<(s: ConnectionState) => void>();
    send(frame: ClientFrame) { this.sent.push(frame); }
    onFrame(cb: (f: HostFrame) => void) { this.frameCbs.add(cb); return () => { this.frameCbs.delete(cb); }; }
    onState(cb: (s: ConnectionState) => void) { this.stateCbs.add(cb); return () => { this.stateCbs.delete(cb); }; }
    open() { this.state = "open"; for (const cb of this.stateCbs) cb("open"); }
    close() { this.state = "closed"; for (const cb of this.stateCbs) cb("closed"); }
    emit(frame: HostFrame) { for (const cb of this.frameCbs) cb(frame); }
    providersSub() { const f = this.sent.filter((x) => x.type === "subscribe_providers").at(-1); if (!f || f.type !== "subscribe_providers") throw new Error("no subscription"); return f.subId; }
  }
  const list = (n: string) => [{ instanceId: n }] as unknown as Extract<HostFrame, { type: "providers" }>["providers"];
  const make = () => { const t = new Scripted(); const client = new HostClient(t, { outbox: memoryStorage(), cache: null, demo: null }); return { t, client }; };

  it("moves through connecting, live, refused, recovery and disconnect with one snapshot per transition", () => {
    const { t, client } = make();
    t.open();
    const seen: string[] = [];
    const stop = client.watchProviderState((s) => seen.push(`${s.status}:${s.providers?.[0]?.instanceId ?? "-"}:${s.refusal ?? "-"}`));
    const first = t.providersSub();
    t.emit({ type: "providers", subId: first, providers: list("a") });
    t.emit({ type: "error", subId: first, code: "not_available", message: "no module" });
    t.emit({ type: "providers", subId: first, providers: list("b") });
    t.close();
    expect(seen).toEqual(["connecting:-:-", "live:a:-", "refused:a:no module", "live:b:-", "disconnected:b:-"]);
    stop();
  });

  it("ignores an old subscription's frames after reconnect and keeps the list as history until the new one answers", () => {
    const { t, client } = make();
    t.open();
    const states: { status: string; generation: number; providers: unknown }[] = [];
    const stop = client.watchProviderState((s) => states.push(s));
    const old = t.providersSub();
    t.emit({ type: "providers", subId: old, providers: list("a") });
    t.close();
    t.open();
    const renewed = t.providersSub();
    expect(renewed).not.toBe(old);
    t.emit({ type: "providers", subId: old, providers: list("stale") });
    t.emit({ type: "error", subId: old, code: "not_available", message: "stale refusal" });
    expect(states.at(-1)).toMatchObject({ status: "connecting", providers: list("a"), refusal: null });
    t.emit({ type: "providers", subId: renewed, providers: list("c") });
    expect(states.at(-1)).toMatchObject({ status: "live", providers: list("c") });
    const generations = states.map((s) => s.generation);
    expect(new Set(generations).size).toBeGreaterThan(2);
    stop();
  });

  it("shares one wire subscription with watchProviders, gives a late watcher the current state, and releases once", () => {
    const { t, client } = make();
    t.open();
    const lists: unknown[] = [];
    const stopList = client.watchProviders((l) => lists.push(l));
    const stopFeed = client.watchProviderState(() => {});
    expect(t.sent.filter((f) => f.type === "subscribe_providers")).toHaveLength(1);
    const sub = t.providersSub();
    t.emit({ type: "error", subId: sub, code: "not_available", message: "no module" });
    let late: unknown = null;
    const stopLate = client.watchProviderState((s) => { late = s; });
    expect(late).toMatchObject({ status: "refused", refusal: "no module" });
    t.emit({ type: "providers", subId: sub, providers: list("a") });
    expect(late).toMatchObject({ status: "live", refusal: null });
    expect(lists).toEqual([list("a")]);
    stopFeed(); stopLate();
    expect(t.sent.filter((f) => f.type === "unsubscribe")).toHaveLength(0);
    stopList();
    expect(t.sent.filter((f) => f.type === "unsubscribe")).toEqual([{ type: "unsubscribe", subId: sub }]);
    stopList();
    expect(t.sent.filter((f) => f.type === "unsubscribe")).toHaveLength(1);
  });

  it("reports disconnected to a watcher that starts while offline, then subscribes on open", () => {
    const { t, client } = make();
    const seen: string[] = [];
    const stop = client.watchProviderState((s) => seen.push(s.status));
    expect(seen).toEqual(["disconnected"]);
    t.open();
    expect(seen.at(-1)).toBe("connecting");
    expect(t.sent.some((f) => f.type === "subscribe_providers")).toBe(true);
    stop();
  });
});
describe("providers feed state: reentrancy and ports (review on 766a0529)", () => {
  class Scripted implements Transport {
    state: ConnectionState = "connecting";
    sent: ClientFrame[] = [];
    private frameCbs = new Set<(f: HostFrame) => void>();
    private stateCbs = new Set<(s: ConnectionState) => void>();
    send(frame: ClientFrame) { this.sent.push(frame); }
    onFrame(cb: (f: HostFrame) => void) { this.frameCbs.add(cb); return () => { this.frameCbs.delete(cb); }; }
    onState(cb: (s: ConnectionState) => void) { this.stateCbs.add(cb); return () => { this.stateCbs.delete(cb); }; }
    open() { this.state = "open"; for (const cb of this.stateCbs) cb("open"); }
    close() { this.state = "closed"; for (const cb of this.stateCbs) cb("closed"); }
    emit(frame: HostFrame) { for (const cb of this.frameCbs) cb(frame); }
  }
  it("a transition caused by one watcher reaches every watcher after the one in progress, in order", () => {
    const t = new Scripted();
    const client = new HostClient(t, { outbox: memoryStorage(), cache: null, demo: null });
    t.open();
    const first: string[] = [];
    const second: string[] = [];
    const stopA = client.watchProviderState((s) => { first.push(s.status); if (s.status === "live") t.close(); });
    const stopB = client.watchProviderState((s) => second.push(s.status));
    const sub = t.sent.find((f) => f.type === "subscribe_providers");
    if (!sub || sub.type !== "subscribe_providers") throw new Error("no subscription");
    t.emit({ type: "providers", subId: sub.subId, providers: [] });
    expect(first).toEqual(["connecting", "live", "disconnected"]);
    expect(second).toEqual(["connecting", "live", "disconnected"]);
    stopA(); stopB();
  });
});

describe("buffered cardDraft clear ordering (P2-7)", () => {
  class Scripted implements Transport {
    state: ConnectionState = "connecting";
    sent: ClientFrame[] = [];
    private frameCbs = new Set<(f: HostFrame) => void>();
    private stateCbs = new Set<(s: ConnectionState) => void>();
    send(frame: ClientFrame) { this.sent.push(frame); }
    onFrame(cb: (f: HostFrame) => void) { this.frameCbs.add(cb); return () => { this.frameCbs.delete(cb); }; }
    onState(cb: (s: ConnectionState) => void) { this.stateCbs.add(cb); return () => { this.stateCbs.delete(cb); }; }
    open() { this.state = "open"; for (const cb of this.stateCbs) cb("open"); }
    close() { this.state = "closed"; for (const cb of this.stateCbs) cb("closed"); }
    emit(frame: HostFrame) { for (const cb of this.frameCbs) cb(frame); }
  }
  it("flushes a buffered ended card_changed for the same thread before applying live text_append", () => {
    vi.useFakeTimers();
    try {
      const baseCard = demoWorld().threads["t-main"]!.card;
      const t = new Scripted();
      const client = new HostClient(t, { outbox: memoryStorage(), cache: null, demo: null });
      t.open();
      const cardSub = t.sent.find((f) => f.type === "subscribe_cards");
      if (!cardSub || cardSub.type !== "subscribe_cards") throw new Error("no subscribe_cards");

      const unwatch = client.watchThread(baseCard.id);
      const threadSub = t.sent.find((f) => f.type === "subscribe_thread" && f.threadId === baseCard.id);
      if (!threadSub || threadSub.type !== "subscribe_thread") throw new Error("no subscribe_thread");

      // Initial running card + active streaming text from run 1
      t.emit({
        type: "card_changed",
        subId: cardSub.subId,
        card: { ...baseCard, status: "running", cardSeq: 1 },
      });
      vi.advanceTimersByTime(50);
      t.emit({
        type: "text_append",
        subId: threadSub.subId,
        threadId: baseCard.id,
        itemId: "item-old",
        offset: 0,
        text: "stale run 1 text",
      });
      expect(client.getSnapshot().state.threads[baseCard.id]?.streaming["item-old"]).toBe("stale run 1 text");

      // Host emits card_changed(idle) for run 1 (buffered in cardDraft), then immediately starts
      // streaming run 2 text_append before CARD_PUBLISH_MS fires.
      t.emit({
        type: "card_changed",
        subId: cardSub.subId,
        card: { ...baseCard, status: "idle", cardSeq: 2 },
      });
      t.emit({
        type: "text_append",
        subId: threadSub.subId,
        threadId: baseCard.id,
        itemId: "item-new",
        offset: 0,
        text: "fresh run 2 text",
      });

      // Advance past CARD_PUBLISH_MS so any delayed cardDraft publish would have fired.
      vi.advanceTimersByTime(50);

      const view = client.getSnapshot().state.threads[baseCard.id];
      expect(view?.streaming["item-old"]).toBeUndefined();
      expect(view?.streaming["item-new"]).toBe("fresh run 2 text");
      unwatch();
    } finally {
      vi.useRealTimers();
    }
  });
  it("isolates 60fps agent_cursor frames from HostSnapshot, keeps desktop CUA isolated from browser cursors, and clears on unwatch/reset/disconnect", () => {
    const t = new Scripted(); const client = new HostClient(t, { outbox: memoryStorage(), cache: null, demo: null }); t.open();
    const mk = (subId: string, threadId: string, seq: number, targetId = "desktop:Notes", phase: "moving" | "acting" | "hidden" = "moving"): HostFrame => ({ type: "agent_cursor", subId, threadId, snapshot: { identity: { environmentId: "local", runId: "r1", turnId: "u1", targetId, generation: 1, sequence: seq }, phase, point: { fx: seq / 60, fy: 0.5 }, label: "Scout" } });
    const unwatch = client.watchThread("t-c");
    const sub = t.sent.findLast((f) => f.type === "subscribe_thread" && f.threadId === "t-c");
    if (!sub || sub.type !== "subscribe_thread") throw new Error("missing sub");
    const snapBefore = client.getSnapshot(); const snapSpy = vi.fn(); const threadSpy = vi.fn(); const otherSpy = vi.fn();
    const frames: number[] = []; const resets: Array<string | null> = [];
    const stops = [client.subscribe(snapSpy), client.subscribeAgentCursor((e) => frames.push(e.snapshot.identity.sequence)), client.subscribeAgentCursorReset((id) => resets.push(id)), client.subscribeThreadAgentCursor("t-c", threadSpy), client.subscribeThreadAgentCursor("t-other", otherSpy)];
    for (let s = 1; s <= 60; s++) t.emit(mk(sub.subId, "t-c", s));
    expect(snapSpy).not.toHaveBeenCalled(); expect(client.getSnapshot()).toBe(snapBefore);
    expect(frames).toHaveLength(60); expect(threadSpy).toHaveBeenCalledTimes(60); expect(otherSpy).not.toHaveBeenCalled();
    expect(client.getThreadAgentCursor("t-c")?.identity.sequence).toBe(60);
    t.emit(mk(sub.subId, "t-c", 61, "tab:1", "moving")); t.emit(mk(sub.subId, "t-c", 62, "tab:1", "hidden"));
    expect(client.getThreadDesktopAgentCursor("t-c")?.identity.targetId).toBe("desktop:Notes"); expect(client.getThreadAgentCursor("t-c", "tab:1")).toBeNull();
    unwatch(); expect(client.getThreadAgentCursor("t-c")).toBeNull(); expect(resets).toEqual(["t-c"]);
    const unwatch2 = client.watchThread("t-c");
    const sub2 = t.sent.findLast((f) => f.type === "subscribe_thread" && f.threadId === "t-c");
    if (!sub2 || sub2.type !== "subscribe_thread") throw new Error("missing sub2");
    t.emit(mk(sub2.subId, "t-c", 63)); t.emit({ type: "thread_reset", subId: sub2.subId, threadId: "t-c", reason: "epoch_changed", epoch: "2" }); expect(client.getThreadAgentCursor("t-c")).toBeNull();
    t.emit(mk(sub2.subId, "t-c", 64)); t.close();
    expect(client.getThreadAgentCursor("t-c")).toBeNull(); expect(resets).toEqual(["t-c", "t-c", null]);
    const late: unknown[] = []; client.subscribeAgentCursor((e) => late.push(e))(); expect(late).toHaveLength(0);
    for (const stop of stops) stop(); unwatch2();
  });
});
