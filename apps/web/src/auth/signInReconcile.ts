export type SignInReconcileKind = "provider" | "mcpOAuth" | "githubApp" | "channelOAuth";

type Reconciler = {
  kind: SignInReconcileKind;
  reconcile: () => void | Promise<void>;
  isPending: () => boolean;
  running: boolean;
  again: boolean;
  active: boolean;
};

type Environment = {
  window: Pick<Window, "addEventListener" | "removeEventListener">;
  document: Pick<Document, "addEventListener" | "removeEventListener" | "visibilityState">;
  setTimeout: typeof setTimeout;
  clearTimeout: typeof clearTimeout;
};

/** The optional environment makes browser events and the clock deterministic in tests. */
export function createSignInReconcileCoordinator(env: Environment) {
  const entries = new Set<Reconciler>();
  const queued = new Set<Reconciler>();
  let timer: ReturnType<typeof setTimeout> | undefined;

  const run = (entry: Reconciler) => {
    if (!entry.active) return;
    if (entry.running) { entry.again = true; return; }
    entry.running = true;
    void Promise.resolve().then(entry.reconcile).catch(() => {
      console.error("Sign-in reconciliation failed");
    }).finally(() => {
      entry.running = false;
      if (entry.active && entry.again) { entry.again = false; run(entry); }
    });
  };
  const schedule = (force: boolean, kind?: SignInReconcileKind) => {
    for (const entry of entries) {
      if ((!kind || entry.kind === kind) && (force || entry.isPending())) queued.add(entry);
    }
    if (queued.size === 0 || timer !== undefined) return;
    timer = env.setTimeout(() => {
      timer = undefined;
      const ready = [...queued];
      queued.clear();
      for (const entry of ready) run(entry);
    }, 150);
  };
  const focus = () => schedule(false);
  const visible = () => { if (env.document.visibilityState === "visible") schedule(false); };
  return {
    register(kind: SignInReconcileKind, reconcile: () => void | Promise<void>, isPending: () => boolean) {
      if (entries.size === 0) {
        env.window.addEventListener("focus", focus);
        env.document.addEventListener("visibilitychange", visible);
      }
      const entry: Reconciler = { kind, reconcile, isPending, running: false, again: false, active: true };
      entries.add(entry);
      return () => {
        entry.active = false;
        entries.delete(entry);
        queued.delete(entry);
        if (queued.size === 0 && timer !== undefined) { env.clearTimeout(timer); timer = undefined; }
        if (entries.size === 0) {
          env.window.removeEventListener("focus", focus);
          env.document.removeEventListener("visibilitychange", visible);
          if (timer !== undefined) env.clearTimeout(timer);
          timer = undefined;
        }
      };
    },
    request(kind?: SignInReconcileKind) { schedule(true, kind); },
  };
}

let shared: ReturnType<typeof createSignInReconcileCoordinator> | undefined;
function coordinator() {
  if (typeof window === "undefined" || typeof document === "undefined") return undefined;
  return shared ??= createSignInReconcileCoordinator({ window, document, setTimeout, clearTimeout });
}

export function registerSignInReconciler(kind: SignInReconcileKind, reconcile: () => void | Promise<void>, isPending: () => boolean): () => void {
  return coordinator()?.register(kind, reconcile, isPending) ?? (() => {});
}
export function requestSignInReconcile(kind?: SignInReconcileKind): void {
  coordinator()?.request(kind);
}
