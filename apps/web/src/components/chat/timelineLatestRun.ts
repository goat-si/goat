import type { ThreadRunSummary } from "~/runtime-overrides/client-runtime/state/shell.ts";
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
