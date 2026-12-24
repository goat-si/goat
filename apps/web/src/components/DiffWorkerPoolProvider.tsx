import { WorkerPoolContext, useWorkerPool } from "@pierre/diffs/react";
import { WorkerPoolManager } from "@pierre/diffs/worker";
import DiffsWorker from "@pierre/diffs/worker/worker.js?worker";
import * as Schema from "effect/Schema";
import { useEffect, useState, useSyncExternalStore, type ReactNode } from "react";
import { getRenderedAppearance, subscribeRenderedAppearance } from "../hooks/useTheme";
import { resolveDiffThemeName } from "../lib/diffRendering";
import { registerIdleReclaimer } from "../lib/idleMemoryReclaim";
import { PREFERRED_HIGHLIGHTER } from "../lib/syntaxHighlighting";
import "../i18n/groups/fileView.ts";
import { useWebT } from "../i18n/index.ts";

export class DiffWorkerError extends Schema.TaggedError<DiffWorkerError>()("DiffWorkerError", {
  operation: Schema.Literals(["create-worker", "get-render-options", "set-render-options"]),
  themeName: Schema.Literals(["pierre-light", "goat-dark", "goat-light"]),
  cause: Schema.Defect(),
}) {
  override get message(): string {
    return `Diff worker operation ${this.operation} failed for theme ${this.themeName}.`;
  }
}

const DIFF_WORKER_IDLE_TTL_MS = 30_000;
/** An idle reclaim pass ends a pool no view used for this long (a view that comes back soon keeps its workers). */
const DIFF_WORKER_RECLAIM_MIN_IDLE_MS = 10_000;
const DIFF_WORKER_MAX_POOL_SIZE = 3;
const DIFF_WORKER_AST_LRU_CACHE_SIZE = 120;

export function resolveDiffWorkerPoolSize(hardwareConcurrency?: number): number {
  const cores =
    hardwareConcurrency !== undefined
      ? Math.max(1, hardwareConcurrency)
      : typeof navigator === "undefined"
        ? 4
        : Math.max(1, navigator.hardwareConcurrency || 4);
  return Math.max(2, Math.min(DIFF_WORKER_MAX_POOL_SIZE, Math.floor(cores / 2)));
}
let sharedWorkerPool:
  | {
      readonly pool: WorkerPoolManager;
      readonly unsubscribeTheme: () => void;
      consumers: number;
      idleTimer: ReturnType<typeof setTimeout> | undefined;
      /** Date.now() when the last view let go of it. */
      idleSince: number;
    }
  | undefined;
let poolCreatedThisTick = false;

function applyDiffWorkerTheme(pool: WorkerPoolManager) {
  const themeName = resolveDiffThemeName(getRenderedAppearance());
  let operation: DiffWorkerError["operation"] = "get-render-options";
  void (async () => {
    try {
      const current = pool.getDiffRenderOptions();
      if (current.theme === themeName) return;
      operation = "set-render-options";
      await pool.setRenderOptions({ ...current, theme: themeName });
    } catch (cause) {
      console.error(new DiffWorkerError({ operation, themeName, cause }));
    }
  })();
}

// The pool follows the rendered appearance for as long as it lives, so it never depends on a
// mounted provider to carry a theme change across.
function createDiffWorkerPool(poolSize: number) {
  const themeName = resolveDiffThemeName(getRenderedAppearance());
  const pool = new WorkerPoolManager(
    {
      workerFactory: () => {
        try {
          return new DiffsWorker();
        } catch (cause) {
          throw new DiffWorkerError({ operation: "create-worker", themeName, cause });
        }
      },
      poolSize,
      totalASTLRUCacheSize: DIFF_WORKER_AST_LRU_CACHE_SIZE,
    },
    {
      theme: themeName,
      preferredHighlighter: PREFERRED_HIGHLIGHTER,
      tokenizeMaxLineLength: 1_000,
      useTokenTransformer: true,
    },
  );
  return {
    pool,
    unsubscribeTheme: subscribeRenderedAppearance(() => applyDiffWorkerTheme(pool)),
    consumers: 0,
    idleTimer: undefined,
    idleSince: 0,
  };
}

function acquireDiffWorkerPool(poolSize: number) {
  const created = sharedWorkerPool === undefined;
  const entry = (sharedWorkerPool ??= createDiffWorkerPool(poolSize));
  if (created) {
    poolCreatedThisTick = true;
    queueMicrotask(() => {
      poolCreatedThisTick = false;
    });
  }
  clearTimeout(entry.idleTimer);
  entry.idleTimer = undefined;
  entry.consumers += 1;
  return { entry, created };
}

function terminateDiffWorkerPool(entry: NonNullable<typeof sharedWorkerPool>) {
  clearTimeout(entry.idleTimer);
  entry.idleTimer = undefined;
  entry.unsubscribeTheme();
  entry.pool.terminate();
  if (sharedWorkerPool === entry) sharedWorkerPool = undefined;
}

// P14-6: an idle reclaim pass (lib/idleMemoryReclaim.ts) ends a pool no view used for DIFF_WORKER_RECLAIM_MIN_IDLE_MS
// instead of waiting out its TTL; the next diff view creates a new one.
registerIdleReclaimer(({ now }) => {
  const entry = sharedWorkerPool;
  if (entry === undefined || entry.consumers !== 0 || entry.idleTimer === undefined) return;
  if (now - entry.idleSince >= DIFF_WORKER_RECLAIM_MIN_IDLE_MS) terminateDiffWorkerPool(entry);
});

// Plain-text views do not queue a highlight task that could retry a blank first render.
function DiffWorkerReady({ children }: { children?: ReactNode }) {
  const t = useWebT();
  const workerPool = useWorkerPool();
  const [readyPool, setReadyPool] = useState<WorkerPoolManager>();
  const ready = workerPool
    ? readyPool === workerPool || workerPool.isInitialized() || !workerPool.isWorkingPool()
    : typeof window === "undefined";

  useEffect(() => {
    if (ready || !workerPool) return;

    let mounted = true;
    const finish = () => {
      if (mounted) setReadyPool(workerPool);
    };
    void workerPool.initialize().then(finish, finish);
    return () => {
      mounted = false;
    };
  }, [ready, workerPool]);

  return ready ? (
    children
  ) : (
    <div
      role="status"
      className="flex min-h-0 flex-1 items-center justify-center p-4 text-xs text-muted-foreground"
    >
      {t("fileView.diff.loadingCode")}
    </div>
  );
}

// Module-level so the subscribe identity is stable: a new one would release and reacquire
// the shared pool on every render.
function subscribeSharedWorkerPool(onStoreChange: () => void) {
  if (typeof window === "undefined") return () => {};
  const { entry, created } = acquireDiffWorkerPool(resolveDiffWorkerPoolSize());
  // Only notify when the pool was newly created during this commit (including sibling mounts that
  // rendered while sharedWorkerPool was still undefined); subsequent mounts already received entry.pool.
  if (created || poolCreatedThisTick) onStoreChange();
  return () => {
    entry.consumers -= 1;
    if (entry.consumers !== 0) return;
    entry.idleSince = Date.now();
    entry.idleTimer = setTimeout(() => terminateDiffWorkerPool(entry), DIFF_WORKER_IDLE_TTL_MS);
  };
}

export function useDiffWorkerPool() {
  return useSyncExternalStore(
    subscribeSharedWorkerPool,
    () => sharedWorkerPool?.pool,
    () => undefined,
  );
}

export function DiffWorkerPoolProvider({ children }: { children?: ReactNode }) {
  const workerPool = useDiffWorkerPool();

  return (
    <WorkerPoolContext value={workerPool}>
      <DiffWorkerReady>{children}</DiffWorkerReady>
    </WorkerPoolContext>
  );
}
