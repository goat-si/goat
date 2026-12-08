// A lost create response must survive screen unmounts, including navigation between Pulls and Issues.
type Repository = { host: string; repository: string };
type CreateAttempt = { state: "pending" | "unknown" };
const attempts = new Map<string, CreateAttempt>();
const listeners = new Set<() => void>();
const key = (repository: Repository) => `${repository.host.toLowerCase()}/${repository.repository.toLowerCase()}`;
const notify = () => { for (const listener of listeners) listener(); };

export function subscribeIssueCreates(listener: () => void) {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}
export function issueCreateState(repository: Repository | undefined): "pending" | "unknown" | null {
  return repository ? attempts.get(key(repository))?.state ?? null : null;
}
export function beginIssueCreate(repository: Repository): CreateAttempt | null {
  const id = key(repository);
  if (attempts.has(id)) return null;
  const attempt: CreateAttempt = { state: "pending" };
  attempts.set(id, attempt); notify();
  return attempt;
}
export function finishIssueCreate(repository: Repository, attempt: CreateAttempt, unknown: boolean) {
  if (attempts.get(key(repository)) !== attempt) return;
  if (unknown) attempt.state = "unknown";
  else attempts.delete(key(repository));
  notify();
}
// Capture before dispatch so a refresh started before a later unknown result cannot clear it.
export function captureUnknownIssueCreate(repository: Repository): CreateAttempt | null {
  const attempt = attempts.get(key(repository));
  return attempt?.state === "unknown" ? attempt : null;
}
export function clearRefreshedIssueCreate(repository: Repository, attempt: CreateAttempt | null) {
  if (attempt && attempt.state === "unknown" && attempts.get(key(repository)) === attempt) {
    attempts.delete(key(repository)); notify();
  }
}
