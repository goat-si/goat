// Whether an update may install now. Open TCC guides, preview prompts and a crashed renderer
// block restart-when-idle and non-force installs. Listener registration on an app window is not
// a signal: those contents stay mounted for the life of the window.

export type UpdateReadinessReason =
  | "tcc-permission-guide-open"
  | "prompt-modal-open"
  | "renderer-unresponsive";

export interface UpdateReadiness {
  readonly ready: boolean;
  readonly reason?: UpdateReadinessReason;
}

export function evaluateUpdateReadiness(input: {
  readonly permissionGuideOpen: boolean;
  readonly promptPending: boolean;
  readonly rendererBlocked: boolean;
}): UpdateReadiness {
  if (input.permissionGuideOpen) return { ready: false, reason: "tcc-permission-guide-open" };
  if (input.promptPending) return { ready: false, reason: "prompt-modal-open" };
  if (input.rendererBlocked) return { ready: false, reason: "renderer-unresponsive" };
  return { ready: true };
}

export interface UpdateReadinessSources {
  readonly permissionGuideOpen?: () => boolean;
  readonly promptPendingCount?: () => number;
  readonly rendererBlocked?: () => boolean;
}

let sources: UpdateReadinessSources = {};

export function registerUpdateReadinessSources(next: UpdateReadinessSources): void {
  sources = next;
}

export function readUpdateReadiness(): UpdateReadiness {
  return evaluateUpdateReadiness({
    permissionGuideOpen: sources.permissionGuideOpen?.() === true,
    promptPending: (sources.promptPendingCount?.() ?? 0) > 0,
    rendererBlocked: sources.rendererBlocked?.() === true,
  });
}
