import type { ThreadRunSummary } from "@goat2/client/runtime/state/models";
export type TimelineLatestRun = Pick<
  ThreadRunSummary,
  | "runId"
  | "status"
  | "startedAt"
  | "completedAt"
  | "turnEnded"
  | "survivingRestartNotice"
  | "providerStartingLabel"
>;
