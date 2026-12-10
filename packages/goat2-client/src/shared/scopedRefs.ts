// Scoped refs name a project or a thread together with the environment (machine) that owns it, and scoped keys write
// one as `<environmentId>:<localId>`. The ids stay generic so branded id types pass through unchanged; a parser takes
// the functions that make each id, so a caller that brands its ids gets branded refs back.

export interface ScopedProjectRefOf<E extends string = string, P extends string = string> {
  readonly environmentId: E;
  readonly projectId: P;
}

export interface ScopedThreadRefOf<E extends string = string, T extends string = string> {
  readonly environmentId: E;
  readonly threadId: T;
}

/** Turns a raw id into the caller's id type (a brand's `make`, or `String`). */
export type ScopedIdMaker<I extends string> = (raw: string) => I;

export function scopeProjectRef<E extends string, P extends string>(environmentId: E, projectId: P): ScopedProjectRefOf<E, P> {
  return { environmentId, projectId };
}

export function scopeThreadRef<E extends string, T extends string>(environmentId: E, threadId: T): ScopedThreadRefOf<E, T> {
  return { environmentId, threadId };
}

// One key rule for both ref kinds, as v1 had it: an object that carries both ids (a thread ref widened with its
// project) keys by its project id.
function scopedRefKey(ref: ScopedProjectRefOf | ScopedThreadRefOf): string {
  const localId = "projectId" in ref ? ref.projectId : ref.threadId;
  return `${ref.environmentId}:${localId}`;
}

export function scopedProjectKey(ref: ScopedProjectRefOf): string {
  return scopedRefKey(ref);
}

export function scopedThreadKey(ref: ScopedThreadRefOf): string {
  return scopedRefKey(ref);
}

/** Splits a scoped key at its first `:`; null when either side is empty. */
export function splitScopedKey(key: string): { readonly environmentId: string; readonly localId: string } | null {
  const separatorIndex = key.indexOf(":");
  if (separatorIndex <= 0 || separatorIndex >= key.length - 1) return null;
  return { environmentId: key.slice(0, separatorIndex), localId: key.slice(separatorIndex + 1) };
}

export function parseScopedProjectKey<E extends string, P extends string>(
  key: string,
  make: { readonly environmentId: ScopedIdMaker<E>; readonly projectId: ScopedIdMaker<P> },
): ScopedProjectRefOf<E, P> | null {
  const parsed = splitScopedKey(key);
  if (!parsed) return null;
  return { environmentId: make.environmentId(parsed.environmentId), projectId: make.projectId(parsed.localId) };
}

export function parseScopedThreadKey<E extends string, T extends string>(
  key: string,
  make: { readonly environmentId: ScopedIdMaker<E>; readonly threadId: ScopedIdMaker<T> },
): ScopedThreadRefOf<E, T> | null {
  const parsed = splitScopedKey(key);
  if (!parsed) return null;
  return { environmentId: make.environmentId(parsed.environmentId), threadId: make.threadId(parsed.localId) };
}
