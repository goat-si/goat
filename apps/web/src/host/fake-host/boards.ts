import type { BoardErrorBody, BoardEvent, BoardMembership, BoardPlan, BoardSubscription, BoardSummary, BoardUpdate, BoardWsAction, BoardWsActionResult, CommandError } from "@goat2/contracts-rs";

export const FAKE_BOARD_OWNER_THREAD_ID = "t-copy";
const BOARD_ID = `brd_${FAKE_BOARD_OWNER_THREAD_ID}`;
const EPOCH = "e1";
type Answer<T> = { value: T; updates: BoardUpdate[] } | { error: CommandError };

/** An in-memory board belonging to this fake host connection. */
export class FakeBoards {
  private subscribed = new Set<string>();
  private members: BoardMembership[] = [FAKE_BOARD_OWNER_THREAD_ID, "t-review-7712", "t-fix-empty", "t-review-7709"].map((threadKey, i) => ({
    memberId: `mem_${i + 1}`, threadKey, origin: i === 0 ? "owner" : i === 3 ? "explicit_join" : "implicit_child",
    membershipGeneration: 1, joinedAtSeq: 1, active: true, lastReadSeq: i === 0 ? 9 : 0, trustPartition: "personal",
  }));
  private plan: BoardPlan = { boardId: BOARD_ID, revision: 1, goal: { title: "Ship the board view", line: "Owners can see goal, outcomes and what needs them in one place." }, outcomes: [
    { id: "out_1", text: "Show the goal and outcomes." }, { id: "out_2", text: "Surface unanswered questions." },
    { id: "out_3", text: "Keep live updates in order." }, { id: "out_4", text: "Verify the board in the demo." },
  ] };
  private events: BoardEvent[];
  private posts = new Map<string, { input: string; event: BoardEvent }>();
  private readonly now: () => string;
  constructor(now: () => string) {
    this.now = now;
    const texts = ["Please implement the board timeline.", "The timeline renders the initial events.", "Which empty state should we use?", "Use the existing quiet empty state.", "The read window is ready.", "Can we confirm the mobile layout?", "Blocked on the subscription contract.", "Please prioritize the reconnect path.", "Timeline implementation is complete.", "The reconnect path now resumes from the cursor.", "Outcomes #3 and #1 are ready for review.", "CI output: <img src=x onerror=alert(1)>", "A worker joined the board.", "The board is ready for a final pass."];
    const kinds: BoardEvent["kind"][] = ["instruction", "progress", "ask", "answer", "progress", "ask", "blocked", "instruction", "done", "progress", "progress", "progress", "system", "progress"];
    const base = Date.parse(now());
    this.events = texts.map((text, i) => {
      const seq = i + 1;
      const replyTo = seq === 4 ? "evt_3" : seq === 9 ? "evt_1" : undefined;
      return { boardId: BOARD_ID, epoch: EPOCH, seq, eventId: `evt_${seq}`, author: seq === 13 ? { kind: "system" } : [1, 4, 8].includes(seq) ? { kind: "person" } : { kind: "member", memberId: `mem_${2 + (i % 3)}` }, kind: kinds[i] ?? "progress", text,
        to: seq === 1 || seq === 8 ? ["mem_2"] : [], ...(replyTo ? { replyTo } : {}), rootEventId: replyTo ?? `evt_${seq}`, hop: replyTo ? 1 : 0, membershipGeneration: 1,
        urgent: seq === 8, attachmentIds: [], provenance: seq === 12 ? { kind: "untrusted_data", source: "ci-log" } : { kind: "trusted" }, createdAt: new Date(base - (14 - seq) * 180_000).toISOString(),
        ...(seq === 13 && this.members[3] ? { system: { type: "member_joined", membership: this.members[3] } as const } : {}) };
    });
  }
  private summary(): BoardSummary {
    return { boardId: BOARD_ID, ownerThreadId: FAKE_BOARD_OWNER_THREAD_ID, epoch: EPOCH, highWater: this.events.length, retainedFromSeq: 1, activeMemberCount: this.members.filter((m) => m.active).length, planRevision: this.plan.revision, ...(this.events.length > 0 ? { lastEventAt: this.events.at(-1)?.createdAt ?? "" } : {}), tombstoned: false, readOnly: false };
  }
  private fail(code: BoardErrorBody["code"], extra: Partial<BoardErrorBody> = {}): { error: CommandError } {
    const details: BoardErrorBody = { code, message: code, ...extra };
    return { error: { code: "unavailable", reason: code, message: code, retryable: false, details } };
  }
  private cursor(afterSeq?: number, epoch?: string): { error: CommandError } | null {
    if (afterSeq !== undefined && epoch !== EPOCH) return this.fail("epoch_mismatch", { currentEpoch: EPOCH });
    if (afterSeq !== undefined && afterSeq < 0) return this.fail("cursor_expired", { retainedFromSeq: 1 });
    return null;
  }
  subscribe(boardId: string, afterSeq?: number, epoch?: string): Answer<BoardSubscription> {
    if (boardId !== BOARD_ID) { this.subscribed.add(boardId); return { value: { boardId, afterSeq: afterSeq ?? 0 }, updates: [] }; }
    const error = this.cursor(afterSeq, epoch); if (error) return error;
    this.subscribed.add(boardId);
    return { value: { boardId, summary: this.summary(), afterSeq: afterSeq ?? this.events.length }, updates: afterSeq === undefined ? [] : this.events.filter((e) => e.seq > afterSeq).map((event) => ({ type: "event", event })) };
  }
  unsubscribe(boardId: string) { this.subscribed.delete(boardId); }
  watching(boardId: string) { return this.subscribed.has(boardId); }
  action(action: BoardWsAction): Answer<BoardWsActionResult> {
    if (action.action === "ack" || action.action === "join" || action.action === "leave") return this.fail("forbidden");
    if (action.action === "list_for_thread") {
      const member = this.members.find((m) => m.threadKey === action.threadId && m.active);
      return { value: { action: "list_for_thread", result: { threadId: action.threadId, boards: member ? [{ summary: this.summary(), membership: member }] : [] } }, updates: [] };
    }
    const boardId = "input" in action ? action.input.boardId : action.boardId;
    if (action.action === "summary") return { value: { action: "summary", boardId, ...(boardId === BOARD_ID ? { summary: this.summary() } : {}) }, updates: [] };
    if (boardId !== BOARD_ID) return this.fail("not_found");
    switch (action.action) {
      case "read": {
        const { afterSeq, epoch, query } = action.input; const error = this.cursor(afterSeq, epoch); if (error) return error;
        const limit = Math.max(1, Math.min(action.input.limit ?? 50, 200));
        const filtered = this.events.filter((e) => (afterSeq === undefined || e.seq > afterSeq) && (!query || e.text.toLowerCase().includes(query.toLowerCase())));
        const events = afterSeq === undefined ? filtered.slice(-limit) : filtered.slice(0, limit);
        const nextAfterSeq = events.at(-1)?.seq ?? afterSeq ?? this.events.length;
        return { value: { action: "read", result: { boardId, epoch: EPOCH, events, highWater: this.events.length, retainedFromSeq: 1, nextAfterSeq, more: filtered.some((e) => e.seq > nextAfterSeq) } }, updates: [] };
      }
      case "members": return { value: { action: "members", result: { boardId, members: this.members.filter((m) => action.input.includeInactive || m.active) } }, updates: [] };
      case "plan_read": return { value: { action: "plan_read", result: { plan: this.plan } }, updates: [] };
      case "plan_update": {
        if (action.input.expectedRevision !== this.plan.revision) return this.fail("plan_conflict", { currentRevision: this.plan.revision });
        this.plan = { boardId, revision: this.plan.revision + 1, ...(action.input.goal ? { goal: action.input.goal } : {}), outcomes: action.input.outcomes, updatedAt: this.now() };
        return { value: { action: "plan_update", result: { plan: this.plan } }, updates: [{ type: "plan", plan: this.plan }] };
      }
      case "post": {
        const input = action.input; const key = JSON.stringify(input); const prior = this.posts.get(input.clientRequestId);
        if (prior) return prior.input === key ? { value: { action: "post", result: { event: prior.event, replayed: true } }, updates: [] } : this.fail("idempotency_conflict", { eventId: prior.event.eventId });
        const seq = this.events.length + 1; const parent = this.events.find((e) => e.eventId === input.replyTo);
        const event: BoardEvent = { boardId, epoch: EPOCH, seq, eventId: `evt_${seq}`, author: { kind: "person" }, kind: input.kind, text: input.text, to: input.to ?? [], ...(input.broadcast ? { broadcast: true } : {}), ...(input.replyTo ? { replyTo: input.replyTo } : {}), rootEventId: parent?.rootEventId ?? `evt_${seq}`, hop: 0, membershipGeneration: 1, urgent: input.urgent ?? false, attachmentIds: input.attachmentIds ?? [], provenance: { kind: "trusted" }, createdAt: this.now(), clientRequestId: input.clientRequestId };
        this.events.push(event); this.posts.set(input.clientRequestId, { input: key, event });
        return { value: { action: "post", result: { event, replayed: false } }, updates: [{ type: "event", event }, { type: "summary", summary: this.summary() }] };
      }
      case "join_thread": {
        let membership = this.members.find((m) => m.threadKey === action.threadId && m.active);
        if (membership) return { value: { action: "join_thread", result: { membership, epoch: EPOCH } }, updates: [] };
        membership = { memberId: `mem_${this.members.length + 1}`, threadKey: action.threadId, origin: "explicit_join", membershipGeneration: 1, joinedAtSeq: this.events.length + 1, active: true, lastReadSeq: this.events.length, trustPartition: "personal" };
        this.members.push(membership);
        return { value: { action: "join_thread", result: { membership, epoch: EPOCH } }, updates: [{ type: "member", membership }] };
      }
    }
  }
}
