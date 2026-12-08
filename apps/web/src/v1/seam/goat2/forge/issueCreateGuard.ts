// A lost create response must survive screen unmounts, including navigation between Pulls and Issues.
type Repository = { host: string; repository: string };
type CreateAttempt = { state: "pending" | "unknown" };
const attempts = new Map<string, CreateAttempt>();
const listeners = new Set<() => void>();
const key = (repository: Repository) => `${repository.host.toLowerCase()}/${repository.repository.toLowerCase()}`;
const storageKey = (repository: Repository) => `goat2.issue-create.${encodeURIComponent(key(repository))}`;
const notify = () => { for (const listener of listeners) listener(); };
const stored = (repository: Repository): boolean | null => {
  try {
    if (typeof localStorage === "undefined") return typeof window === "undefined" ? false : null;
    return localStorage.getItem(storageKey(repository)) !== null;
  } catch { return null; }
};
const persist = (repository: Repository, locked: boolean): boolean => {
  try {
    if (typeof localStorage === "undefined") return typeof window === "undefined";
    if (locked) localStorage.setItem(storageKey(repository), "1");
    else localStorage.removeItem(storageKey(repository));
    return true;
  } catch { return false; }
};
const lookup = (repository: Repository): CreateAttempt | null => {
  const id = key(repository);
  const existing = attempts.get(id);
  if (existing) return existing;
  if (stored(repository) !== true) return null;
  const attempt: CreateAttempt = { state: "unknown" };
  attempts.set(id, attempt);
  return attempt;
};

export function subscribeIssueCreates(listener: () => void) {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}
export function issueCreateState(repository: Repository | undefined): "pending" | "unknown" | null {
  if (!repository) return null;
  return lookup(repository)?.state ?? (stored(repository) === null ? "unknown" : null);
}
export function beginIssueCreate(repository: Repository): CreateAttempt | null {
  const id = key(repository);
  if (lookup(repository) || stored(repository) === null || !persist(repository, true)) return null;
  const attempt: CreateAttempt = { state: "pending" };
  attempts.set(id, attempt); notify();
  return attempt;
}
export function finishIssueCreate(repository: Repository, attempt: CreateAttempt, unknown: boolean) {
  if (attempts.get(key(repository)) !== attempt) return;
  if (unknown) attempt.state = "unknown";
  else if (persist(repository, false)) attempts.delete(key(repository));
  else attempt.state = "unknown";
  notify();
}
// Capture before dispatch so a refresh started before a later unknown result cannot clear it.
export function captureUnknownIssueCreate(repository: Repository): CreateAttempt | null {
  const attempt = lookup(repository);
  return attempt?.state === "unknown" ? attempt : null;
}
export function clearRefreshedIssueCreate(repository: Repository, attempt: CreateAttempt | null) {
  if (attempt && attempt.state === "unknown" && attempts.get(key(repository)) === attempt && persist(repository, false)) {
    attempts.delete(key(repository)); notify();
  }
}
