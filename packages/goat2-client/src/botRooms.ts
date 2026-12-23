// Parity-Pair: crates/goat2-client-core/src/domains/bot_session/rooms.rs
// Shared rooms: thread boards that two or more different bots take part in. Hosts have no room of their own. A client
// passes the boards it already reads (BoardSummary and BoardMembership), and a member's thread names its bot. A board
// whose members all belong to one bot is that bot's own work, not a room.
import type { BotActivity } from "./botRoster.ts";

const DEFAULT_FACES = 3;
const MAX_FACES = 8;

export interface BotRoomFaceLook {
  readonly shape: string;
  /** As stored: a palette name or a hex. The face component resolves it. */
  readonly color?: string | null;
  readonly goat?: boolean;
  readonly imageUrl?: string | null;
  readonly imageCrop?: string | null;
}

/** A bot that can take part in a room, with the threads it answers in. */
export interface BotRoomBot {
  readonly environmentId: string;
  readonly botId: string;
  readonly name: string;
  readonly isMain?: boolean;
  readonly isOnline?: boolean;
  readonly face: BotRoomFaceLook;
  readonly threadIds: readonly string[];
}

/** A thread card, for the bot that owns the thread and what the thread is doing. */
export interface BotRoomThread {
  readonly environmentId: string;
  readonly threadId: string;
  readonly botId?: string | null;
  readonly activity?: BotActivity;
  readonly unreadCount?: number;
}

/** The fields of a wire BoardMembership a room needs. */
export interface BotRoomMember {
  readonly threadKey: string;
  readonly origin?: string;
  readonly active?: boolean;
  readonly joinedAtSeq?: number;
  readonly hostName?: string | null;
  /** The member's machine, when the client knows it. Not on the wire. */
  readonly environmentId?: string | null;
}

/** The fields of a wire BoardSummary a room needs, with the board's members and what the client knows about it. */
export interface BotRoomBoard {
  /** The machine that keeps the board. */
  readonly environmentId: string;
  readonly boardId: string;
  readonly title?: string | null;
  readonly ownerThreadId?: string | null;
  readonly highWater?: number;
  /** The last event the person has seen on this device. Without it, a room counts its threads' unread marks. */
  readonly readSeq?: number | null;
  readonly lastEventAt?: string | null;
  readonly tombstoned?: boolean;
  readonly members: readonly BotRoomMember[];
}

export interface BotRoomsInput {
  readonly boards: readonly BotRoomBoard[];
  readonly bots: readonly BotRoomBot[];
  readonly threads?: readonly BotRoomThread[];
  /** Pinned rooms by BotRoom.key, in the person's order. */
  readonly pinnedKeys?: readonly string[];
  readonly maxFaces?: number | null;
}

export interface BotRoomFace {
  readonly environmentId: string;
  readonly botId: string;
  readonly name: string;
  readonly isMain: boolean;
  readonly face: BotRoomFaceLook;
  /** What the bot is doing in this room, not elsewhere. */
  readonly activity: BotActivity;
}

export interface BotRoom {
  /** `<environmentId>::<boardId>`, the id room pins are saved under. */
  readonly key: string;
  readonly environmentId: string;
  readonly boardId: string;
  readonly ownerThreadId: string | null;
  /** The board's title, else the names of the shown bots. */
  readonly title: string;
  /** The faces to overlap, the front one first. */
  readonly faces: readonly BotRoomFace[];
  /** Bots behind the +n after the faces. */
  readonly overflowCount: number;
  /** Every bot by name in face order, for a spoken label. */
  readonly botNames: readonly string[];
  readonly activity: BotActivity;
  readonly unreadCount: number;
  readonly isPinned: boolean;
  readonly lastEventAtMs: number | null;
  /** Online and all machines of the room's bots, for an n/n line. */
  readonly machines: { readonly online: number; readonly total: number };
}

const URGENCY: Readonly<Record<BotActivity, number>> = { offline: 0, idle: 1, working: 2, needs_you: 3 };
const strongest = (a: BotActivity, b: BotActivity): BotActivity => (URGENCY[b] > URGENCY[a] ? b : a);
const compareText = (a: string, b: string): number => (a < b ? -1 : a > b ? 1 : 0);
const scoped = (environmentId: string, id: string): string => JSON.stringify([environmentId, id]);

interface Seat {
  readonly bot: BotRoomBot;
  isOwner: boolean;
  joinedAtSeq: number;
  activity: BotActivity;
}

/** The bot a member speaks for. */
type BotOf = (board: BotRoomBoard, member: BotRoomMember) => BotRoomBot | undefined;

function botDirectory(input: BotRoomsInput): BotOf {
  const byId = new Map<string, BotRoomBot>();
  const owners = new Map<string, Map<string, BotRoomBot>>();
  const own = (threadId: string, bot: BotRoomBot) => {
    const machines = owners.get(threadId) ?? new Map<string, BotRoomBot>();
    if (!machines.has(bot.environmentId)) machines.set(bot.environmentId, bot);
    owners.set(threadId, machines);
  };
  for (const bot of input.bots) {
    const id = scoped(bot.environmentId, bot.botId);
    if (!byId.has(id)) byId.set(id, bot);
    for (const threadId of bot.threadIds) own(threadId, bot);
  }
  for (const card of input.threads ?? []) {
    const bot = card.botId == null ? undefined : byId.get(scoped(card.environmentId, card.botId));
    if (bot) own(card.threadId, bot);
  }
  return (board, member) => {
    const machines = owners.get(member.threadKey);
    if (!machines) return undefined;
    if (member.environmentId) return machines.get(member.environmentId);
    // A member of another machine whose id is unknown counts only when one machine has its thread.
    if (member.hostName) return machines.size === 1 ? machines.values().next().value : undefined;
    return machines.get(board.environmentId);
  };
}

/** Lists the shared rooms: pinned ones first in the person's order, then rooms that need the person, then the newest. */
export function listBotRooms(input: BotRoomsInput): BotRoom[] {
  const botOf = botDirectory(input);
  const cards = new Map<string, BotRoomThread>();
  for (const card of input.threads ?? []) {
    const id = scoped(card.environmentId, card.threadId);
    if (!cards.has(id)) cards.set(id, card);
  }
  const maxFaces = Math.min(MAX_FACES, Math.max(1, input.maxFaces ?? DEFAULT_FACES));
  const pins = new Map((input.pinnedKeys ?? []).map((key, at) => [key, at] as const).reverse());
  const rooms = new Map<string, BotRoom>();
  for (const board of input.boards) {
    const key = board.environmentId + "::" + board.boardId;
    if (board.tombstoned || board.boardId === "" || rooms.has(key)) continue;
    const room = projectRoom(board, key, botOf, cards, maxFaces, pins.has(key));
    if (room) rooms.set(key, room);
  }
  const place = (room: BotRoom) => pins.get(room.key) ?? Number.MAX_SAFE_INTEGER;
  const quiet = (room: BotRoom) => (room.activity === "needs_you" ? 0 : 1);
  return [...rooms.values()].sort((a, b) =>
    place(a) - place(b) || quiet(a) - quiet(b) || compareTimes(b.lastEventAtMs, a.lastEventAtMs) || compareText(a.key, b.key));
}

const compareTimes = (a: number | null, b: number | null): number => (a === b ? 0 : a === null ? -1 : b === null ? 1 : a - b);

function projectRoom(board: BotRoomBoard, key: string, botOf: BotOf, cards: ReadonlyMap<string, BotRoomThread>, maxFaces: number, isPinned: boolean): BotRoom | null {
  const seats = new Map<BotRoomBot, Seat>();
  const counted = new Set<string>();
  let threadUnread = 0;
  for (const member of board.members) {
    const bot = member.active ? botOf(board, member) : undefined;
    if (!bot) continue;
    const thread = scoped(bot.environmentId, member.threadKey);
    const card = cards.get(thread);
    if (!counted.has(thread)) threadUnread += Math.max(0, card?.unreadCount ?? 0);
    counted.add(thread);
    const isOwner = member.origin === "owner" || board.ownerThreadId === member.threadKey;
    const joinedAtSeq = member.joinedAtSeq ?? 0;
    const activity = card?.activity ?? "idle";
    const seat = seats.get(bot);
    if (!seat) {
      seats.set(bot, { bot, isOwner, joinedAtSeq, activity });
      continue;
    }
    seat.isOwner ||= isOwner;
    seat.joinedAtSeq = Math.min(seat.joinedAtSeq, joinedAtSeq);
    seat.activity = strongest(seat.activity, activity);
  }
  if (seats.size < 2) return null;

  const seated = [...seats.values()].sort((a, b) =>
    Number(b.isOwner) - Number(a.isOwner) || a.joinedAtSeq - b.joinedAtSeq ||
    compareText(a.bot.environmentId, b.bot.environmentId) || compareText(a.bot.botId, b.bot.botId));
  const all = seated.map(({ bot, activity }): BotRoomFace => ({
    environmentId: bot.environmentId,
    botId: bot.botId,
    name: bot.name,
    isMain: bot.isMain ?? false,
    face: bot.face,
    activity: bot.isOnline ? activity : "offline",
  }));
  const faces = all.slice(0, maxFaces);
  const online = new Set(seated.filter(({ bot }) => bot.isOnline).map(({ bot }) => bot.environmentId));
  const lastEventAtMs = board.lastEventAt == null ? Number.NaN : Date.parse(board.lastEventAt);
  return {
    key,
    environmentId: board.environmentId,
    boardId: board.boardId,
    ownerThreadId: board.ownerThreadId ?? null,
    title: board.title?.trim() || faces.map((face) => face.name).join(", "),
    faces,
    overflowCount: all.length - faces.length,
    botNames: all.map((face) => face.name),
    activity: all.map((face) => face.activity).reduce(strongest),
    unreadCount: board.readSeq == null ? threadUnread : Math.max(0, (board.highWater ?? 0) - board.readSeq),
    isPinned,
    lastEventAtMs: Number.isNaN(lastEventAtMs) ? null : lastEventAtMs,
    machines: { online: online.size, total: new Set(seated.map(({ bot }) => bot.environmentId)).size },
  };
}
