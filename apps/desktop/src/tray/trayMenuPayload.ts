// Adapted from apps/desktop/src/tray/trayMenuPayload.ts:1-48 @ 916b5ccc1b2.
export interface TrayThread { threadId: string; title: string; project: string | null }
export interface TrayMenuPayload { needsYou: number; running: number; recentThreads: TrayThread[] }
export type TrayAction = { kind: 'inbox' | 'new-thread' } | { kind: 'open-thread'; threadId: string };

/** Validate data crossing the untrusted renderer boundary. */
export function parseTrayMenuPayload(value: unknown): TrayMenuPayload | null {
  if (!value || typeof value !== 'object') return null;
  const v = value as Record<string, unknown>;
  const count = (n: unknown): n is number => Number.isSafeInteger(n) && (n as number) >= 0 && (n as number) <= 2_147_483_647;
  if (!count(v.needsYou) || !count(v.running) || !Array.isArray(v.recentThreads) || v.recentThreads.length > 20) return null;
  const threads: TrayThread[] = [];
  for (const item of v.recentThreads) {
    if (!item || typeof item !== 'object') return null;
    const t = item as Record<string, unknown>;
    if (typeof t.threadId !== 'string' || !t.threadId.length || t.threadId.length > 200 ||
        typeof t.title !== 'string' || t.title.length > 1000 ||
        !(t.project === null || (typeof t.project === 'string' && t.project.length <= 1000))) return null;
    threads.push({ threadId: t.threadId, title: t.title, project: t.project });
  }
  return { needsYou: v.needsYou, running: v.running, recentThreads: threads };
}
