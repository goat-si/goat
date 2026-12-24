import type { ProjectCloneSnapshot } from "@goat2/contracts";
import type { ProjectCloneFailureReason } from "@goat2/contracts-rs";
import { englishWebText, webT, type WebTranslationKey } from "./i18n/index.ts";

const reasons: Record<ProjectCloneFailureReason, WebTranslationKey> = {
  authentication_failed: "appError.cloneAuth",
  host_key_unverified: "appError.cloneHostKey",
  remote_unreachable: "appError.cloneUnreachable",
  path_already_exists: "appError.cloneNotEmpty",
  destination_not_empty: "appError.cloneNotEmpty",
  destination_not_directory: "appError.cloneNotDirectory",
  destination_outside_allowed_roots: "appError.cloneOutsideRoots",
  invalid_url: "appError.cloneInvalidUrl",
  clone_in_progress: "appError.cloneInProgress",
  project_conflict: "appError.cloneProjectExists",
  git_unavailable: "appError.cloneNoGit",
  timeout: "appError.cloneTimeout",
  cancelled: "settings.projects.add.cloneCancelled",
  clone_failed: "appError.cloneFailed",
};

export function formatCloneFailureMessage(reason?: string | null, detail?: string | null): string {
  const key = reason && Object.hasOwn(reasons, reason) ? reasons[reason as ProjectCloneFailureReason] : "appError.cloneFailed";
  const label = webT(key);
  const trimmed = detail?.trim();
  // The host's detail is English, so a detail that only repeats the reason is recognized by the English label.
  if (!trimmed || trimmed.toLowerCase().replace(/[.!]+$/, "") === englishWebText(key).toLowerCase()) return label;
  return `${label}: ${trimmed}`;
}

const stages: Record<ProjectCloneSnapshot["stage"], WebTranslationKey> = {
  connecting: "authGate.meshJoinStatusConnecting",
  counting: "appError.cloneCounting",
  receiving: "appError.cloneReceiving",
  resolving: "appError.cloneResolving",
  checkout: "appError.cloneCheckout",
};

/** projectCloneProgressSummary (@goat2/contracts) in the interface language. */
export function formatCloneProgress(clone: Pick<ProjectCloneSnapshot, "stage" | "percent" | "detail" | "stalled">): string {
  const parts = [webT(stages[clone.stage])];
  if (clone.percent !== null) parts.push(`${clone.percent}%`);
  if (clone.stalled) parts.push(webT("appError.cloneStalled"));
  else if (clone.detail) parts.push(clone.detail);
  return parts.join(" · ");
}
