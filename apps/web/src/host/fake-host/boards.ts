import type { BoardChannel, BoardChannelInput, BoardDeliveryReceipt, BoardErrorBody, BoardEvent, BoardMembership, BoardPlan, BoardStallStatus, BoardStatusMember, BoardSubscription, BoardSummary, BoardUpdate, BoardWsAction, BoardWsActionResult, CommandError } from "@goat2/contracts-rs";

export const FAKE_BOARD_OWNER_THREAD_ID = "t-copy";
const BOARD_ID = `brd_${FAKE_BOARD_OWNER_THREAD_ID}`;
const EPOCH = "e1";
type Answer<T> = { value: T; updates: BoardUpdate[] } | { error: CommandError };

/** An in-memory board belonging to this fake host connection. */
export class FakeBoards {
  private subscribed = new Set<string>();
  private v2 = false;
  private channelsRevision = 2;
  private channels: BoardChannel[] = [
    { name: "release", subscribers: ["mem_1", "mem_2", "mem_4"], archived: false, createdAt: "2026-01-01T00:00:00Z" },
    { name: "bugs", subscribers: ["mem_1", "mem_3"], archived: false, createdAt: "2026-01-01T00:00:01Z" },
  ];
  private members: BoardMembership[] = [FAKE_BOARD_OWNER_THREAD_ID, "t-review-7712", "t-fix-empty", "t-review-7709"].map((threadKey, i) => ({
    alias: i === 0 ? "lead" : i === 1 ? "release-bot" : i === 2 ? "bug-triage" : "qa-done",
    hostName: i % 2 ? "linux-build" : "mac-studio",
    channels: this.channels.filter(c => c.subscribers.includes(`mem_${i + 1}`)).map(c => c.name),
    status: i === 3 ? "done" : i === 1 ? "working" : "waiting", muted: i === 3,
    memberId: `mem_${i + 1}`, threadKey, origin: i === 0 ? "owner" : i === 3 ? "explicit_join" : "implicit_child",
    membershipGeneration: 1, joinedAtSeq: 1, active: true, lastReadSeq: i === 0 ? 9 : 0, trustPartition: "personal",
  }));
  private plan: BoardPlan = { boardId: BOARD_ID, revision: 1, goal: { title: "Ship the board view", line: "Owners can see goal, outcomes and what needs them in one place." }, outcomes: [
    { id: "out_1", channel: "release", members: ["@release-bot"], text: "Show the goal and outcomes." }, { id: "out_2", channel: "bugs", members: ["@bug-triage"], text: "Surface unanswered questions." },
    { id: "out_3", text: "Keep live updates in order." }, { id: "out_4", members: ["@qa-done"], text: "Verify the board in the demo." },
  ] };
  private events: BoardEvent[];
  private posts = new Map<string, { input: string; event: BoardEvent }>();
  /** The person's resolutions (host store: the owner membership's resolved receipt per event). */
  private resolved = new Map<string, BoardDeliveryReceipt>();
  private wakeSeq = 0;
  private readonly now: () => string;
  constructor(now: () => string) {
    this.now = now;
    const texts = ["Please implement the board timeline.", "The timeline renders the initial events.", "Which empty state should we use?", "Use the existing quiet empty state.", "The read window is ready.", "Can we confirm the mobile layout?", "Blocked on the subscription contract.", "Please prioritize the reconnect path.", "Timeline implementation is complete.", "The reconnect path now resumes from the cursor.", "Outcomes #3 and #1 are ready for review.", "CI output: <img src=x onerror=alert(1)>", "A worker joined the board.", "The board is ready for a final pass."];
    const kinds: BoardEvent["kind"][] = ["instruction", "progress", "ask", "answer", "progress", "ask", "blocked", "instruction", "done", "progress", "progress", "progress", "system", "progress"];
    const base = Date.parse(now());
    this.events = texts.map((text, i) => {
      const seq = i + 1;
      const replyTo = seq === 4 ? "evt_3" : seq === 9 ? "evt_1" : undefined;
      return { boardId: BOARD_ID, epoch: EPOCH, seq, eventId: `evt_${seq}`, author: seq === 13 ? { kind: "system" } : [1, 4, 8].includes(seq) ? { kind: "person" } : { kind: "member", memberId: `mem_${seq === 9 ? 4 : 2 + (i % 2)}` }, kind: kinds[i] ?? "progress", text,
        ...([2, 5, 9, 10, 14].includes(seq) ? { channel: "release" } : [3, 4, 6, 7].includes(seq) ? { channel: "bugs" } : {}),
        ...(seq === 9 ? { outcomeId: "out_4" } : seq === 11 ? { outcomeId: "out_3" } : {}),
        to: seq === 1 || seq === 8 ? ["mem_2"] : [], ...(replyTo ? { replyTo } : {}), rootEventId: replyTo ?? `evt_${seq}`, hop: replyTo ? 1 : 0, membershipGeneration: 1,
        urgent: seq === 8, attachmentIds: [], provenance: seq === 12 ? { kind: "untrusted_data", source: "ci-log" } : { kind: "trusted" }, createdAt: new Date(base - (14 - seq) * 180_000).toISOString(),
        ...(seq === 13 && this.members[3] ? { system: { type: "member_joined", membership: this.members[3] } as const } : {}) };
    });
  }
  private summary(): BoardSummary {
    return { boardId: BOARD_ID, ownerThreadId: FAKE_BOARD_OWNER_THREAD_ID, channelsRevision: this.channelsRevision, epoch: EPOCH, highWater: this.events.length, retainedFromSeq: 1, activeMemberCount: this.members.filter((m) => m.active).length, planRevision: this.plan.revision, ...(this.events.length > 0 ? { lastEventAt: this.events.at(-1)?.createdAt ?? "" } : {}), tombstoned: false, readOnly: false };
  }
  private fail(code: BoardErrorBody["code"], extra: Partial<BoardErrorBody> = {}): { error: CommandError } {
    const details: BoardErrorBody = { code, message: code, ...extra };
    return { error: { code: "unavailable", reason: code, message: code, retryable: false, details } };
  }
  private cursor(afterSeq?: number, epoch?: string): { error: CommandError } | null {
    if ((epoch !== undefined || afterSeq !== undefined) && epoch !== EPOCH) return this.fail("epoch_mismatch", { currentEpoch: EPOCH });
    if (afterSeq !== undefined && afterSeq < 0) return this.fail("cursor_expired", { retainedFromSeq: 1 });
    return null;
  }
  subscribe(boardId: string, afterSeq?: number, epoch?: string, v2 = false): Answer<BoardSubscription> {
    if (boardId === BOARD_ID) this.v2 = v2;
    if (boardId !== BOARD_ID) { this.subscribed.add(boardId); return { value: { boardId, afterSeq: afterSeq ?? 0 }, updates: [] }; }
    const error = this.cursor(afterSeq, epoch); if (error) return error;
    this.subscribed.add(boardId);
    return { value: { boardId, summary: this.summary(), afterSeq: afterSeq ?? this.events.length }, updates: afterSeq === undefined ? [] : this.events.filter((e) => e.seq > afterSeq).map((event) => ({ type: "event", event })) };
  }
  unsubscribe(boardId: string) { this.subscribed.delete(boardId); }
  /** The person resolves an item that needs them, as the host store does (crates/goat2-board ops_admin.rs person_resolve). */
  private resolve(eventId: string, state: BoardDeliveryReceipt["state"]): Answer<BoardWsActionResult> {
    const event = this.events.find(e => e.eventId === eventId);
    const asks = event && (event.kind === "ask" || event.kind === "blocked" || event.kind === "emergency" || event.urgent);
    if (state !== "resolved" || !event || !asks || event.author.kind === "person") return this.fail("invalid_input");
    const prior = this.resolved.get(eventId);
    const receipt: BoardDeliveryReceipt = prior ?? { eventId, memberId: "mem_1", state: "resolved", updatedAt: this.now() };
    this.resolved.set(eventId, receipt);
    return { value: { action: "ack", result: { receipt } }, updates: prior ? [] : [{ type: "receipt", boardId: BOARD_ID, receipt }] };
  }
  watching(boardId: string) { return this.subscribed.has(boardId); }
  private recipient(raw: string) {
    return this.members.find(m => m.active && (raw === m.memberId || raw === "@" + m.alias || (raw === "@owner" && m.origin === "owner")));
  }
  private statusResult(boardId: string): Answer<BoardWsActionResult> {
    const summary = this.summary();
    const lastPostByMember = new Map<string, number>();
    for (const event of this.events) {
      if (event.author.kind === "member") lastPostByMember.set(event.author.memberId, event.seq);
    }
    const roster: BoardStatusMember[] = this.members
      .filter((m) => m.active)
      .map((m) => {
        const lastPostSeq = lastPostByMember.get(m.memberId) ?? m.lastPostSeq;
        const visibleFloor = Math.max(0, m.joinedAtSeq - 1);
        const unreadCount = Math.max(0, summary.highWater - Math.max(m.lastReadSeq, visibleFloor));
        return {
          memberId: m.memberId,
          threadKey: m.threadKey,
          isOwner: m.origin === "owner",
          ...(m.alias ? { alias: m.alias } : {}),
          ...(m.hostName ? { hostName: m.hostName } : {}),
          state: m.status ?? "waiting",
          muted: Boolean(m.muted),
          readSeq: m.lastReadSeq,
          ...(lastPostSeq !== undefined ? { lastPostSeq } : {}),
          unreadCount,
          active: m.active,
        };
      })
      .sort((a, b) => (a.isOwner === b.isOwner ? a.memberId.localeCompare(b.memberId) : a.isOwner ? -1 : 1));

    const stall = this.diagnoseStall(roster);
    return { value: { action: "status", result: { boardId, summary, roster, stall } }, updates: [] };
  }
  private diagnoseStall(roster: BoardStatusMember[]): BoardStallStatus {
    if (roster.some((m) => m.active && m.state === "working")) {
      return { stalled: false, alertsSent: 0, dormant: false };
    }
    const owner = roster.find((m) => m.isOwner && m.active);
    if (owner && !owner.muted) {
      for (let i = this.events.length - 1; i >= 0; i--) {
        const ev = this.events[i];
        if (!ev || ev.seq <= owner.readSeq) break;
        if (ev.system || (ev.author.kind === "member" && ev.author.memberId === owner.memberId)) continue;
        const direct = ev.to.includes(owner.memberId);
        const actionable = ev.kind === "emergency" || ev.kind === "blocked" || ev.urgent || (direct && (ev.kind === "ask" || ev.kind === "done" || ev.kind === "instruction"));
        if (actionable) {
          return { stalled: true, class: "owner_unread_actionable", targetMemberId: owner.memberId, ...(owner.alias ? { targetAlias: owner.alias } : {}), eventSeq: ev.seq, eventId: ev.eventId, reason: `owner idle with unread actionable ${ev.kind} #${ev.seq} (read_seq ${owner.readSeq})`, alertsSent: 0, dormant: false };
        }
        if (ev.to.length === 0 && !ev.broadcast && (ev.kind === "done" || ev.kind === "blocked" || ev.kind === "ask")) {
          return { stalled: true, class: "unaddressed_result", targetMemberId: owner.memberId, ...(owner.alias ? { targetAlias: owner.alias } : {}), eventSeq: ev.seq, eventId: ev.eventId, reason: `unaddressed ${ev.kind} #${ev.seq} posted after owner read_seq ${owner.readSeq}`, alertsSent: 0, dormant: false };
        }
      }
    }
    for (let i = this.events.length - 1; i >= 0; i--) {
      const ev = this.events[i];
      if (!ev || ev.system || (ev.kind !== "instruction" && ev.kind !== "ask")) continue;
      for (const targetId of [...new Set(ev.to)].sort()) {
        if (ev.author.kind === "member" && ev.author.memberId === targetId) continue;
        const target = roster.find((m) => m.memberId === targetId && m.active && !m.muted && m.state !== "done");
        if (!target) continue;
        const lastPost = target.lastPostSeq ?? 0;
        if (lastPost < ev.seq) {
          const label = target.alias ? `@${target.alias}` : target.memberId;
          return { stalled: true, class: "unanswered_addressed", targetMemberId: target.memberId, ...(target.alias ? { targetAlias: target.alias } : {}), eventSeq: ev.seq, eventId: ev.eventId, reason: `${label} idle with unanswered ${ev.kind} #${ev.seq} (last_post_seq ${lastPost})`, alertsSent: 0, dormant: false };
        }
      }
    }
    return { stalled: false, alertsSent: 0, dormant: false };
  }
  private wakeMember(boardId: string, memberRef?: string, urgent = false): Answer<BoardWsActionResult> {
    const trimmed = memberRef?.trim() ?? "";
    const target = trimmed
      ? this.recipient(trimmed) ?? this.members.find((m) => m.active && (m.threadKey === trimmed || m.alias?.toLowerCase() === trimmed.toLowerCase()))
      : this.members.find((m) => m.active && m.origin === "owner");
    if (!target) return this.fail("invalid_input");
    this.wakeSeq += 1;
    const requestId = `board-wake:${boardId}:op:fake-${this.wakeSeq}:${target.memberId}`;
    return {
      value: {
        action: "wake",
        result: {
          boardId,
          memberId: target.memberId,
          threadKey: target.threadKey,
          urgent,
          delivered: true,
          requestId,
          inputId: `inp_fake_wake_${this.wakeSeq}`,
        },
      },
      updates: [],
    };
  }
  private channel(input: BoardChannelInput): Answer<BoardWsActionResult> {
    const { op, boardId } = input;
    const name = input.channel?.replace(/^#/, "").toLowerCase() ?? "";
    let channel = this.channels.find(c => c.name === name);
    const updates: BoardUpdate[] = [];
    if (op !== "list") {
      if (!/^[a-z][a-z0-9_-]{0,31}$/.test(name) || name === "main" || channel?.archived ||
          (op === "create" && channel) || (!channel && op !== "create" && op !== "subscribe")) return this.fail("invalid_input");
      const member = this.recipient(input.memberId ?? "");
      if ((op === "subscribe" || op === "unsubscribe") && !member) return this.fail("invalid_input");
      channel ??= { name, archived: false, subscribers: [], createdAt: this.now(), ...(input.topic ? { topic: input.topic } : {}) };
      if (op === "archive") channel = { ...channel, archived: true, subscribers: [] };
      if (member && (op === "subscribe" || op === "unsubscribe")) {
        const subscribers = new Set(channel.subscribers);
        if (op === "subscribe") subscribers.add(member.memberId);
        else subscribers.delete(member.memberId);
        channel = { ...channel, subscribers: [...subscribers] };
      }
      const next = channel;
      this.channels = this.channels.some(c => c.name === name) ? this.channels.map(c => c.name === name ? next : c) : [...this.channels, next];
      this.members = this.members.map(m => ({ ...m, channels: this.channels.filter(c => c.subscribers.includes(m.memberId)).map(c => c.name) }));
      this.channelsRevision++;
      if (this.v2) updates.push({ type: "channels", boardId, revision: this.channelsRevision, channels: this.channels });
      updates.push({ type: "summary", summary: this.summary() });
    }
    return { value: { action: "channel", result: { boardId, channelsRevision: this.channelsRevision, channels: this.channels.filter(c => input.includeArchived || !c.archived), ...(channel ? { channel } : {}) } }, updates };
  }
  action(action: BoardWsAction): Answer<BoardWsActionResult> {
    if (action.action === "join" || action.action === "leave") return this.fail("forbidden");
    if (action.action === "ack") return this.resolve(action.input.eventId, action.input.state);
    if (action.action === "list_for_thread") {
      const member = this.members.find((m) => m.threadKey === action.threadId && m.active);
      return { value: { action: "list_for_thread", result: { threadId: action.threadId, boards: member ? [{ summary: this.summary(), membership: member }] : [] } }, updates: [] };
    }
    // Two of the demo's bots follow the demo board. A world without them has no shared conversation to show.
    if (action.action === "list_bot_rooms") return { value: { action: "list_bot_rooms", result: { rooms: [{ boardId: BOARD_ID, ownerThreadId: FAKE_BOARD_OWNER_THREAD_ID, botIds: ["reviewer", "ci"], lastEventAt: this.events.at(-1)?.createdAt ?? this.now() }] } }, updates: [] };
    const boardId = "input" in action ? action.input.boardId : action.boardId;
    if (action.action === "summary") return { value: { action: "summary", boardId, ...(boardId === BOARD_ID ? { summary: this.summary() } : {}) }, updates: [] };
    if (boardId !== BOARD_ID) return this.fail("not_found");
    switch (action.action) {
      case "channel": return this.channel(action.input);
      case "read": {
        const { afterSeq, epoch, query, tail, seqs, channel, compact } = action.input; const error = this.cursor(afterSeq, epoch); if (error) return error;
        if ([afterSeq, tail, seqs?.length || undefined].filter(v => v !== undefined).length > 1) return this.fail("invalid_input");
        if (seqs && (seqs.length > 200 || seqs.some(seq => !Number.isSafeInteger(seq) || seq < 0))) return this.fail("invalid_input");
        const limit = Math.max(1, Math.min(tail ?? action.input.limit ?? 200, 200));
        const filtered = this.events.filter((e) => (!seqs?.length || seqs.includes(e.seq)) &&
          (!channel || channel === "*" || (e.channel ?? "main") === channel.replace(/^@?#/, "").toLowerCase()) && (afterSeq === undefined || e.seq > afterSeq) && (!query || e.text.toLowerCase().includes(query.toLowerCase())));
        const events = seqs?.length ? filtered : afterSeq === undefined ? filtered.slice(-limit) : filtered.slice(0, limit);
        const unavailableSeqs = [...new Set(seqs)].filter(seq => !events.some(event => event.seq === seq)).sort((a, b) => a - b);
        const originalCount = events.length;
        if (compact) {
          const encoder = new TextEncoder();
          let room = 6 * 1024 - 200 - encoder.encode(JSON.stringify(unavailableSeqs)).length;
          for (const [i, event] of events.entries()) {
            const bytes = encoder.encode(JSON.stringify(event)).length + 1;
            if (bytes <= room) { room -= bytes; continue; }
            if (i === 0) {
              const text = Array.from(event.text);
              while (text.length && encoder.encode(JSON.stringify({ ...event, text: text.join("") + "…" })).length > room) text.splice(Math.floor(text.length / 2));
              events[0] = { ...event, text: text.join("") + "…" };
            }
            events.length = Math.max(1, i);
            break;
          }
        }
        const last = events.at(-1)?.seq ?? this.events.length;
        const clipped = originalCount !== events.length;
        const nextAfterSeq = afterSeq !== undefined || clipped ? last : this.events.length;
        const resolvedReceipts = compact ? [] : events.flatMap(event => this.resolved.get(event.eventId) ?? []);
        return { value: { action: "read", result: { boardId, epoch: EPOCH, events, ...(unavailableSeqs.length ? { unavailableSeqs } : {}), ...(resolvedReceipts.length ? { resolvedReceipts } : {}), highWater: this.events.length, retainedFromSeq: 1, nextAfterSeq, more: clipped || nextAfterSeq < this.events.length } }, updates: [] };
      }
      case "members": return { value: { action: "members", result: { boardId, channels: this.channels.filter(c => !c.archived),
        roster: this.members.map(m => ({ ...m, channels: m.channels ?? [], status: m.status ?? "waiting", muted: !!m.muted })),
        members: this.members.filter((m) => action.input.includeInactive || m.active) } }, updates: [] };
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
        const to = new Set<string>();
        let channel = input.channel?.replace(/^#/, "").toLowerCase();
        for (const raw of input.to ?? []) {
          if (/^@?#/.test(raw)) {
            const name = raw.replace(/^@?#/, "").toLowerCase();
            if (name === "main" || (channel && channel !== name)) return this.fail("invalid_input");
            channel = name;
          } else {
            const recipient = this.recipient(raw);
            if (!recipient) return this.fail("invalid_input");
            to.add(recipient.memberId);
          }
        }
        if (channel && channel !== "main" && !this.channels.some(c => !c.archived && c.name === channel)) return this.fail("invalid_input");
        this.members = this.members.map(m => to.has(m.memberId) && m.muted ? { ...m, status: "waiting", muted: false } : m);
        const event: BoardEvent = { boardId, epoch: EPOCH, seq, eventId: `evt_${seq}`, author: { kind: "person" }, kind: input.kind, text: input.text, to: [...to], ...(channel ? { channel } : {}), ...(input.outcomeId ? { outcomeId: input.outcomeId } : {}), ...(input.broadcast ? { broadcast: true } : {}), ...(input.replyTo ? { replyTo: input.replyTo } : {}), rootEventId: parent?.rootEventId ?? `evt_${seq}`, hop: 0, membershipGeneration: 1, urgent: input.urgent ?? false, attachmentIds: input.attachmentIds ?? [], provenance: { kind: "trusted" }, createdAt: this.now(), clientRequestId: input.clientRequestId };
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
      case "status": return this.statusResult(boardId);
      case "wake": return this.wakeMember(boardId, action.input.member, Boolean(action.input.urgent));
    }
  }
}
