import {
  isActiveThreadWork,
  type ActiveThreadWorkInput,
} from "@goat2/client/runtime/state/threadInbox";

export type SidebarProjectScopeInput = ActiveThreadWorkInput & {
  readonly environmentId: string;
  readonly projectId: string;
};

/** Project filters apply only to finished history. Active work stays visible even for unregistered remote projects. */
export function isInSidebarProjectScope(
  thread: SidebarProjectScopeInput,
  scopedProjectKeys: ReadonlySet<string> | null,
  admittedThreadKeys?: ReadonlySet<string> | null,
  threadKey?: string,
): boolean {
  return (
    scopedProjectKeys === null ||
    scopedProjectKeys.has(`${thread.environmentId}:${thread.projectId}`) ||
    (threadKey !== undefined && admittedThreadKeys?.has(threadKey) === true) ||
    isActiveThreadWork(thread)
  );
}
