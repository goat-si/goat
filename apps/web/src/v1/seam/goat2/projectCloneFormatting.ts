import type { ProjectCloneFailureReason } from "@goat2/contracts-rs";

const reasons: Record<ProjectCloneFailureReason, string> = {
  authentication_failed: "Authentication failed",
  host_key_unverified: "SSH host key verification failed",
  remote_unreachable: "Repository unreachable or not found",
  path_already_exists: "Destination folder already exists and is not empty",
  destination_not_empty: "Destination folder already exists and is not empty",
  destination_not_directory: "Destination path already exists and is not a directory",
  destination_outside_allowed_roots: "Destination folder is outside allowed roots",
  invalid_url: "Invalid repository URL",
  clone_in_progress: "Clone already in progress for this destination",
  project_conflict: "A project is already registered for this folder",
  git_unavailable: "Git is not available on this machine",
  timeout: "Clone timed out",
  cancelled: "Clone cancelled",
  clone_failed: "Clone failed",
};

export function formatCloneFailureMessage(reason?: string | null, detail?: string | null): string {
  const label = reason && Object.hasOwn(reasons, reason) ? reasons[reason as ProjectCloneFailureReason] : "Clone failed";
  const trimmed = detail?.trim();
  if (!trimmed || trimmed.toLowerCase().replace(/[.!]+$/, "") === label.toLowerCase()) return label;
  return `${label}: ${trimmed}`;
}
