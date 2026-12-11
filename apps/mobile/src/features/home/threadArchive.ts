import {
  threadRuntimeCanArchive,
  type ThreadRuntimeSummary,
} from "@goat2/client-runtime/state/models";

export function threadCanArchive(runtime: ThreadRuntimeSummary | null | undefined): boolean {
  return threadRuntimeCanArchive(runtime);
}
