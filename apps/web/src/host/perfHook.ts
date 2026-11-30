// Test-only timing hook (lane F, mesh-30 gate, PRD perf.md #14). A measuring page installs globalThis.__goat2Perf
// before the app loads (apps/web/e2e/mesh-30.spec.ts); the app calls it synchronously at a few points so the page can
// time them against its own clock (a cards_reset reaching the client, the caught-up publish, a notification re-check,
// the commit that renders the cards). Without the hook nothing is called or recorded, and a hook that throws never
// reaches the app.
export type Goat2PerfHook = (name: string, data?: Readonly<Record<string, number>>) => void;

export function goat2PerfHook(): Goat2PerfHook | undefined {
  let hook: unknown;
  try {
    hook = (globalThis as { __goat2Perf?: unknown }).__goat2Perf;
  } catch {
    return undefined;
  }
  if (typeof hook !== "function") return undefined;
  return (name, data) => {
    try {
      (hook as Goat2PerfHook)(name, data);
    } catch {
      // A measuring hook never breaks the app.
    }
  };
}
