// The desktop app's answer to window.goat2Desktop.getChromiumSandboxStatus (apps/desktop/src/app/linuxSandboxProbe.ts), and a
// store that reads it again when the window is used, so a fix made in a terminal shows.
const HELPERS = ["ready", "not_set_up", "blocked", "missing"] as const;

export interface ChromiumSandboxStatus {
  readonly sandboxed: boolean;
  readonly helper: (typeof HELPERS)[number];
  readonly lostInUpdate: boolean;
  readonly fixCommand: string | null;
}

export function parseChromiumSandboxStatus(raw: unknown): ChromiumSandboxStatus | null {
  if (typeof raw !== "object" || raw === null) return null;
  const { sandboxed, helper: rawHelper, lostInUpdate, fixCommand } = raw as Record<string, unknown>;
  const helper = HELPERS.find((known) => known === rawHelper);
  if (typeof sandboxed !== "boolean" || typeof lostInUpdate !== "boolean" || helper === undefined) return null;
  if (fixCommand !== null && typeof fixCommand !== "string") return null;
  return { sandboxed, helper, lostInUpdate, fixCommand };
}

type Read = NonNullable<NonNullable<Window["goat2Desktop"]>["getChromiumSandboxStatus"]>;

let status: ChromiumSandboxStatus | null = null;
let source: Read | undefined;
let asked = 0;
const listeners = new Set<() => void>();

function refresh(): void {
  const read = window.goat2Desktop?.getChromiumSandboxStatus;
  if (read !== source) {
    source = read;
    status = null;
  }
  if (!read) return;
  const request = ++asked;
  read().then(
    (raw) => {
      if (request !== asked) return;
      status = parseChromiumSandboxStatus(raw);
      for (const listener of listeners) listener();
    },
    (error: unknown) => console.error("GOAT could not read the browser sandbox status", error),
  );
}

export function subscribeChromiumSandboxStatus(listener: () => void): () => void {
  listeners.add(listener);
  if (listeners.size === 1) {
    window.addEventListener("focus", refresh);
    refresh();
  }
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0) window.removeEventListener("focus", refresh);
  };
}

export const chromiumSandboxStatusSnapshot = (): ChromiumSandboxStatus | null => status;
