// A lost create response must survive screen unmounts, including navigation between Pulls and Issues.
type Repository = { host: string; repository: string };
type CreateAttempt = { state: "pending" | "unknown"; title: string | null; startedAt: number | null; accountId: string | null };
const attempts = new Map<string, CreateAttempt>();
const listeners = new Set<() => void>();
/** One repository, however its letters are written. */
export const issueRepositoryName = (repository: Repository) => `${repository.host.toLowerCase()}/${repository.repository.toLowerCase()}`;
/** One repository in one folder. Its title does not count. */
export const issueRepositoryKey = (repository: Repository & { cwd: string }) => JSON.stringify([repository.cwd, issueRepositoryName(repository)]);
const storageKey = (repository: Repository) => `goat2.issue-create.${encodeURIComponent(issueRepositoryName(repository))}`;
const notify = () => { for (const listener of listeners) listener(); };
const stored = (repository: Repository): string | false | null => {
  try {
    if (typeof localStorage === "undefined") return typeof window === "undefined" ? false : null;
    return localStorage.getItem(storageKey(repository)) ?? false;
  } catch { return null; }
};
const persist = (repository: Repository, attempt: CreateAttempt | null): boolean => {
  try {
    if (typeof localStorage === "undefined") return typeof window === "undefined";
    if (attempt) localStorage.setItem(storageKey(repository), JSON.stringify({ version: 1, title: attempt.title, startedAt: attempt.startedAt, accountId: attempt.accountId }));
    else localStorage.removeItem(storageKey(repository));
    return true;
  } catch { return false; }
};
const lookup = (repository: Repository): CreateAttempt | null => {
  const id = issueRepositoryName(repository);
  const existing = attempts.get(id);
  if (existing) return existing;
  const value = stored(repository);
  if (typeof value !== "string") return null;
  let title: string | null = null, startedAt: number | null = null, accountId: string | null = null;
  try {
    const record: unknown = JSON.parse(value);
    if (record && typeof record === "object" && "version" in record && record.version === 1 && "title" in record && typeof record.title === "string" && record.title.trim().length > 0 && record.title.length <= 1024 && "startedAt" in record && typeof record.startedAt === "number" && Number.isSafeInteger(record.startedAt) && record.startedAt >= 120_000 && record.startedAt <= 8_640_000_000_000_000 && "accountId" in record && typeof record.accountId === "string" && record.accountId.length > 0 && record.accountId.length <= 512) {
      title = record.title; startedAt = record.startedAt; accountId = record.accountId;
    }
  } catch { /* A legacy or corrupt lock is retained until it can be verified safely. */ }
  const attempt: CreateAttempt = { state: "unknown", title, startedAt, accountId };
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
export function beginIssueCreate(repository: Repository, title: string, accountId: string): CreateAttempt | null {
  const id = issueRepositoryName(repository);
  const attempt: CreateAttempt = { state: "pending", title, startedAt: Date.now(), accountId };
  if (!title.trim() || title.length > 1024 || !accountId || accountId.length > 512 || lookup(repository) || stored(repository) === null || !persist(repository, attempt)) return null;
  attempts.set(id, attempt); notify();
  return attempt;
}
export function finishIssueCreate(repository: Repository, attempt: CreateAttempt, unknown: boolean) {
  if (attempts.get(issueRepositoryName(repository)) !== attempt) return;
  if (unknown) attempt.state = "unknown";
  else if (persist(repository, null)) attempts.delete(issueRepositoryName(repository));
  else attempt.state = "unknown";
  notify();
}
// Capture before dispatch so a refresh started before a later unknown result cannot clear it.
export function captureUnknownIssueCreate(repository: Repository): CreateAttempt | null {
  const attempt = lookup(repository);
  return attempt?.state === "unknown" ? attempt : null;
}
export function clearRefreshedIssueCreate(repository: Repository, attempt: CreateAttempt | null) {
  if (attempt && attempt.state === "unknown" && attempts.get(issueRepositoryName(repository)) === attempt && persist(repository, null)) {
    attempts.delete(issueRepositoryName(repository)); notify();
  }
}
