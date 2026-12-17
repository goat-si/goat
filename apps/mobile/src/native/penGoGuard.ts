// The Go-blocked diagnostic (mobile Pen L1-E): a build made with EXPO_PUBLIC_GOAT_PEN_GO_BLOCKED=1 never loads the
// Go-linked GoatPen module. loadPenNative (lazyNativeModules.ts) hands back a stand-in whose every function records the
// call and throws, so a device run of that build shows each Go call the app still makes ("[pen-go-blocked]" lines in
// the Xcode console or logcat) while the machine sockets run on Rust. Phase 2 services (pairing, account sign-in and
// rooms, push, HTTP tunnel and media, sleep) still need Go and fail in this build; it is a diagnostic build only, and
// app.config.ts refuses it for production.
// The same file records whether this JS runtime asked for the Go module at all (penNativeRequested): Go keeps relay
// winners, MagicDNS answers, account rooms and tunnel sessions only after JS called it, so housekeeping for that state
// is skipped while it is false.

export interface PenGoBlockedCall {
  readonly method: string;
  readonly atMs: number;
}

export class PenGoBlockedError extends Error {
  constructor(readonly method: string) {
    super("Go Pen call " + method + " refused: this build blocks Go (EXPO_PUBLIC_GOAT_PEN_GO_BLOCKED=1)");
    this.name = "PenGoBlockedError";
  }
}

interface GuardState {
  requested: boolean;
  readonly calls: PenGoBlockedCall[];
  readonly warned: Set<string>;
}

// On globalThis so a Fast Refresh re-evaluation keeps the record of the running process.
const slot = globalThis as typeof globalThis & { __GOAT_PEN_GO_BLOCKED__?: GuardState };
function state(): GuardState {
  return (slot.__GOAT_PEN_GO_BLOCKED__ ??= { requested: false, calls: [], warned: new Set() });
}

/** Whether this bundle was built with the Go-blocked diagnostic (inlined by Expo at bundle time). */
export function isPenGoBlocked(): boolean {
  return process.env.EXPO_PUBLIC_GOAT_PEN_GO_BLOCKED === "1";
}

/** The Go calls refused so far in this process, oldest first. */
export function penGoBlockedCalls(): readonly PenGoBlockedCall[] {
  return [...state().calls];
}

/** Whether anything in this JS runtime asked for the Go-linked GoatPen module (loadPenNative). */
export function penNativeRequested(): boolean {
  return state().requested;
}

/**
 * Both halves of the diagnostic: the Go calls JS refused and the Go entries the native side ran on its own (null when the
 * native record could not be read: unknown, never reported as none).
 */
export function penGoBlockedReport(nativeEntries: readonly string[] | null): {
  readonly js: readonly string[];
  readonly native: readonly string[] | null;
} {
  return { js: state().calls.map((call) => call.method), native: nativeEntries === null ? null : [...nativeEntries] };
}

/** One log line for a device run (Xcode console or logcat), written on every foreground return and network change. */
export function reportPenGoBlocked(nativeEntries: readonly string[] | null): void {
  const report = penGoBlockedReport(nativeEntries);
  const native = report.native === null ? "unknown" : report.native.length + " [" + report.native.join(",") + "]";
  console.warn("[pen-go-blocked] report js=" + report.js.length + " [" + report.js.join(",") + "] native=" + native);
}

function refuse(method: string): never {
  const record = state();
  record.calls.push({ method, atMs: Date.now() });
  if (!record.warned.has(method)) {
    record.warned.add(method);
    console.warn("[pen-go-blocked] " + method + " (" + record.calls.length + " total)");
  }
  throw new PenGoBlockedError(method);
}

const blocked: object = new Proxy(
  {},
  {
    get(_target, key) {
      // Never a thenable: the stand-in resolves the loader's promise like the real module object does.
      if (typeof key !== "string" || key === "then") return undefined;
      return (..._args: unknown[]) => refuse(key);
    },
    has: (_target, key) => typeof key === "string" && key !== "then",
  },
);

/** loadPenNative's body: marks the request, and in the Go-blocked build answers the refusing stand-in. */
export function guardPenNativeLoad<T>(load: () => Promise<T>): Promise<T> {
  state().requested = true;
  return isPenGoBlocked() ? Promise.resolve(blocked as T) : load();
}

export function resetPenGoGuardForTests(): void {
  slot.__GOAT_PEN_GO_BLOCKED__ = undefined;
}
