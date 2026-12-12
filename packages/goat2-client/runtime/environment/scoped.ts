// The key format and its parsing live in @goat2/client (Cut 2A); this module keeps v1's branded signatures for v1
// callers and brands parsed ids with the contract makers, as before.
import {
  EnvironmentId,
  ProjectId,
  ThreadId,
  type EnvironmentId as EnvironmentIdType,
  type ProjectId as ProjectIdType,
  type ScopedProjectRef,
  type ScopedThreadRef,
} from "@goat2/contracts";
import * as Scoped from "@goat2/client/scoped-refs";

export function scopeProjectRef(
  environmentId: EnvironmentIdType,
  projectId: ProjectIdType,
): ScopedProjectRef {
  return Scoped.scopeProjectRef(environmentId, projectId);
}

export function scopeThreadRef(
  environmentId: EnvironmentIdType,
  threadId: ThreadId,
): ScopedThreadRef {
  return Scoped.scopeThreadRef(environmentId, threadId);
}

export function scopedProjectKey(ref: ScopedProjectRef): string {
  return Scoped.scopedProjectKey(ref);
}

export function scopedThreadKey(ref: ScopedThreadRef): string {
  return Scoped.scopedThreadKey(ref);
}

export function parseScopedProjectKey(key: string): ScopedProjectRef | null {
  return Scoped.parseScopedProjectKey(key, { environmentId: EnvironmentId.make, projectId: ProjectId.make });
}

export function parseScopedThreadKey(key: string): ScopedThreadRef | null {
  return Scoped.parseScopedThreadKey(key, { environmentId: EnvironmentId.make, threadId: ThreadId.make });
}
