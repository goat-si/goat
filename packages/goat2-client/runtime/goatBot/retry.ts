import type { ChannelTaskStatus } from "@goat2/contracts";

/** "Attempt 2" once a person has retried a task; nothing for the first attempt. */
export function taskAttemptLabel(generation: number | undefined): string | null {
  return generation === undefined || generation <= 1 ? null : `Attempt ${generation}`;
}

/** Failed and stopped work can run again; the server still decides whether it may. */
export function isRetryableTaskStatus(status: ChannelTaskStatus): boolean {
  return status === "failed" || status === "cancelled";
}
