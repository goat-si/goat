// The page of an app is served at an address of the host that only GOAT's window may know, inside a page of GOAT itself. What
// reads the page for an agent sees one address in place of both. It can never exist on the web (RFC 6761), and its one origin
// makes the page, for the rules about frames, one site.

export const appAddress = (appId: string): string => "https://" + appId + ".goat-app.invalid/";

export type AddressMask = (text: string) => string;

/** Replaces every address that starts like one of the real ones, also in the middle of a text. */
export const addressMask = (real: ReadonlyArray<string>, shown: string): AddressMask => (text) =>
  real.reduce((left, start) => left.split(start).map((part, n) => (n === 0 ? part : shown + part.replace(/^[^\s"'<>]*/u, ""))).join(""), text);

function masked(value: unknown, mask: AddressMask): unknown {
  if (typeof value === "string") return mask(value);
  if (typeof value !== "object" || value === null) return value;
  const holder = value as Record<string, unknown>;
  for (const key of Object.keys(holder)) {
    const held = holder[key];
    if (typeof held === "string" || typeof held === "object") holder[key] = masked(held, mask);
  }
  return value;
}

/** The same debugger, whose answers and events have the addresses replaced. */
export function maskDebugger(real: Electron.Debugger, mask: AddressMask): Electron.Debugger {
  const heard = new WeakMap<object, (...args: unknown[]) => void>();
  const ours = (event: string | symbol, listener: (...args: unknown[]) => void) => {
    if (event !== "message") return listener;
    const known = heard.get(listener);
    if (known) return known;
    const own = (...[at, method, params, ...rest]: unknown[]) => listener(at, method, masked(structuredClone(params), mask), ...rest);
    heard.set(listener, own);
    return own;
  };
  const replaced: Record<string, unknown> = {
    sendCommand: async (...args: Parameters<Electron.Debugger["sendCommand"]>) => masked(await real.sendCommand(...args), mask),
    isAttached: () => real.isAttached(),
    attach: (version?: string) => real.attach(version),
    detach: () => real.detach(),
  };
  for (const name of ["on", "once", "off", "addListener", "removeListener", "prependListener"] as const) {
    replaced[name] = (event: string, listener: (...args: unknown[]) => void) => {
      (real as unknown as NodeJS.EventEmitter)[name](event, ours(event, listener));
      return replaced;
    };
  }
  return replaced as unknown as Electron.Debugger;
}
