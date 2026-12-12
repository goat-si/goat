// Stage Mode's lazy entry points (Part 15 P15-4). The thread canvas renders them while a thread's stage is open; the
// header toggle preloads the chunk on intent. apps/web/entryIsolation.ts keeps StageModeHost.tsx and the feature
// (src/features/stage) out of the entry chunk, so this module is the only stage code the entry carries.
import { deferredSurface } from "../deferredSurface.ts";
import { DeferredLoadFailedNotice } from "../DeferredLoadFailed.tsx";

const loadStageMode = () => import("./StageModeHost.tsx");

export const StageModeRail = deferredSurface(() => loadStageMode().then((m) => m.StageModeRail), { reloadGuard: "stage-mode-rail" });
export const StageModeSurface = deferredSurface(() => loadStageMode().then((m) => m.StageModeSurface), {
  failed: DeferredLoadFailedNotice,
});

/** Fetches the stage chunk ahead of the click; a failed fetch is retried when the stage opens. */
export function preloadStageMode(): void {
  StageModeSurface.preload().catch(() => undefined);
}
