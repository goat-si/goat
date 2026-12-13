export type TrayThreadStatus = 'needs_you' | 'running' | 'idle';
export interface TrayThread {
  threadId: string;
  title: string;
  project: string | null;
  status?: TrayThreadStatus;
  machine?: string;
}
export interface TrayComputerUse {
  threadCount: number;
  appCount?: number;
  statusText?: string;
}
export interface TrayBot {
  botId: string;
  threadId: string;
  name: string;
  role: 'main' | 'member';
  pinned?: boolean;
  /** The machine the bot runs on when it is not this one (the Pool's main bot on another desktop). */
  machine?: string;
}
export interface TrayMenuPayload {
  needsYou: number;
  running: number;
  recentThreads: TrayThread[];
  computerUse?: TrayComputerUse | null;
  bots?: TrayBot[];
  /** The Pool's failover line, already worded by the renderer (W2-Pool Step 3). */
  poolNotice?: string;
}
export type TrayAction =
  | { kind: 'inbox' | 'new-thread' | 'stop-all-computer-use' }
  | { kind: 'open-thread'; threadId: string; tabId?: string }
  | { kind: 'open-bot'; botId: string; threadId: string };

const MAX_SAFE_COUNT = 2_147_483_647;
const MAX_TRAY_ITEMS = 20;
const MAX_TRAY_BOTS = 5;
const CONTROL_AND_BIDI = /[\u0000-\u001f\u007f\u202a-\u202e\u2066-\u2069]/gu;

const sanitizeControlText = (value: string): string => value.replace(CONTROL_AND_BIDI, ' ');

const isSafeCount = (n: unknown): n is number =>
  Number.isSafeInteger(n) && (n as number) >= 0 && (n as number) <= MAX_SAFE_COUNT;

const isNonEmptyId = (s: unknown): s is string =>
  typeof s === 'string' && s.length > 0 && s.length <= 200;

const isTrayThreadStatus = (s: unknown): s is TrayThreadStatus =>
  s === 'needs_you' || s === 'running' || s === 'idle';

/** Validate data crossing the untrusted renderer boundary. */
export function parseTrayMenuPayload(value: unknown): TrayMenuPayload | null {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return null;
  const v = value as Record<string, unknown>;
  if (!isSafeCount(v.needsYou) || !isSafeCount(v.running) || !Array.isArray(v.recentThreads) || v.recentThreads.length > MAX_TRAY_ITEMS) return null;
  const threads: TrayThread[] = [];
  for (const item of v.recentThreads) {
    if (!item || typeof item !== 'object' || Array.isArray(item)) return null;
    const t = item as Record<string, unknown>;
    if (!isNonEmptyId(t.threadId) ||
        typeof t.title !== 'string' || t.title.length > 1000 ||
        !(t.project === null || (typeof t.project === 'string' && t.project.length <= 1000)) ||
        (t.status !== undefined && !isTrayThreadStatus(t.status)) ||
        (t.machine !== undefined && (typeof t.machine !== 'string' || t.machine.length > 200))) return null;
    const machine = typeof t.machine === 'string' ? sanitizeControlText(t.machine).trim() : '';
    threads.push({
      threadId: t.threadId,
      title: sanitizeControlText(t.title),
      project: t.project === null ? null : sanitizeControlText(t.project),
      ...(t.status !== undefined ? { status: t.status } : {}),
      ...(machine ? { machine } : {}),
    });
  }

  let computerUse: TrayComputerUse | null | undefined;
  if (v.computerUse !== undefined) {
    if (v.computerUse === null) {
      computerUse = null;
    } else if (typeof v.computerUse === 'object' && !Array.isArray(v.computerUse)) {
      const cu = v.computerUse as Record<string, unknown>;
      if (!isSafeCount(cu.threadCount)) return null;
      if (cu.appCount !== undefined && !isSafeCount(cu.appCount)) return null;
      if (cu.statusText !== undefined && (typeof cu.statusText !== 'string' || cu.statusText.length > 200)) return null;
      const statusText = typeof cu.statusText === 'string' ? sanitizeControlText(cu.statusText).trim() : undefined;
      computerUse = {
        threadCount: cu.threadCount,
        ...(cu.appCount !== undefined ? { appCount: cu.appCount } : {}),
        ...(statusText ? { statusText } : {}),
      };
    } else {
      return null;
    }
  }

  let bots: TrayBot[] | undefined;
  if (v.bots !== undefined) {
    if (!Array.isArray(v.bots)) return null;
    bots = [];
    for (const item of v.bots.slice(0, MAX_TRAY_BOTS)) {
      if (!item || typeof item !== 'object' || Array.isArray(item)) return null;
      const b = item as Record<string, unknown>;
      if (!isNonEmptyId(b.botId) || !isNonEmptyId(b.threadId) ||
          typeof b.name !== 'string' || b.name.length > 1000 ||
          (b.role !== 'main' && b.role !== 'member') ||
          (b.pinned !== undefined && typeof b.pinned !== 'boolean') ||
          (b.machine !== undefined && (typeof b.machine !== 'string' || b.machine.length > 200))) {
        return null;
      }
      const machine = typeof b.machine === 'string' ? sanitizeControlText(b.machine).trim() : '';
      bots.push({
        botId: b.botId,
        threadId: b.threadId,
        name: sanitizeControlText(b.name),
        role: b.role,
        ...(b.pinned !== undefined ? { pinned: b.pinned } : {}),
        ...(machine ? { machine } : {}),
      });
    }
  }

  let poolNotice: string | undefined;
  if (v.poolNotice !== undefined) {
    if (typeof v.poolNotice !== 'string' || v.poolNotice.length > 200) return null;
    poolNotice = sanitizeControlText(v.poolNotice).trim() || undefined;
  }

  return {
    needsYou: v.needsYou,
    running: v.running,
    recentThreads: threads,
    ...(computerUse !== undefined ? { computerUse } : {}),
    ...(bots !== undefined ? { bots } : {}),
    ...(poolNotice !== undefined ? { poolNotice } : {}),
  };
}
