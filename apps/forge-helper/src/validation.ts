import { repositoryParts } from "./drivers/github-repository-parent.ts";
import type { PullRequestSummary } from "@goat2/contracts-rs";

import {
  ForgeError, hasOnlyKeys, isObject, type CredentialSnapshot, type ForgeProviderRequest,
  type ForgeProviderStatus, type ForgeRequestContext, type PullRequestActivity, type PullRequestDetail, type PullRequestKey, type PullRequestListKey, type Pause, type QuotaReport, type RefusalReport, type SpendReport,
} from "./protocol.ts";
import { listScopeHash } from "./list-cursor.ts";
import type { FakeOptions } from "./fake.ts";

const nonempty = (value: unknown): value is string => typeof value === "string" && value.length > 0;
const u32 = (value: unknown): value is number =>
  typeof value === "number" && Number.isSafeInteger(value) && value >= 0 && value <= 4_294_967_295;
const positiveU32 = (value: unknown): value is number => u32(value) && value > 0;
const rfc3339 = (value: unknown): value is string => {
  if (typeof value !== "string") return false;
  const match = /^(\d{4})-(\d\d)-(\d\d)T(\d\d):(\d\d):(\d\d)(?:\.\d+)?(?:Z|[+-](\d\d):(\d\d))$/.exec(value);
  if (!match) return false;
  const [, y, m, d, h, min, sec, offsetH, offsetM] = match;
  const year = Number(y), month = Number(m), day = Number(d);
  const leap = year % 4 === 0 && (year % 100 !== 0 || year % 400 === 0);
  const days = [0, 31, leap ? 29 : 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][month] ?? 0;
  return day >= 1 && day <= days && Number(h) <= 23 && Number(min) <= 59 && Number(sec) <= 60 &&
    (offsetH === undefined || (Number(offsetH) <= 23 && Number(offsetM) <= 59));
};
const string = (value: unknown): value is string => typeof value === "string";
const nullableString = (value: unknown): boolean => value === null || string(value);
const boolean = (value: unknown): boolean => typeof value === "boolean";
const optional = (value: Record<string, unknown>, key: string, valid: (item: unknown) => boolean): boolean =>
  !Object.hasOwn(value, key) || valid(value[key]);
const trimmed = (value: unknown): value is string => nonempty(value) && value === value.trim();
const metadata = (value: unknown): value is string => trimmed(value) &&
  Buffer.byteLength(value, "utf8") <= 512 && !/\p{Cc}/u.test(value);
const provider = (value: unknown): value is string => metadata(value) && /^[a-z0-9_-]+$/.test(value);

const isActor = (author: unknown): boolean => isObject(author) &&
  hasOnlyKeys(author, ["login", "name", "avatarUrl", "isBot"]) && string(author.login) &&
  nullableString(author.name) && nullableString(author.avatarUrl) && optional(author, "isBot", boolean);

export function isSummary(value: unknown): value is PullRequestSummary {
  if (!isObject(value) || !hasOnlyKeys(value, [
    "host", "repository", "number", "url", "state", "title", "headBranch", "baseBranch", "isDraft",
    "updatedAt", "syncedAt", "author", "additions", "deletions", "changedFiles", "reviewDecision",
    "checksState", "mergeability", "rebaseRequired", "labels",
  ])) return false;
  return nonempty(value.host) && nonempty(value.repository) && positiveU32(value.number) &&
    string(value.url) && string(value.state) && string(value.title) && string(value.headBranch) &&
    string(value.baseBranch) && boolean(value.isDraft) && nullableString(value.updatedAt) &&
    string(value.syncedAt) && optional(value, "author", isActor) &&
    optional(value, "additions", u32) && optional(value, "deletions", u32) &&
    optional(value, "changedFiles", u32) && optional(value, "reviewDecision", string) &&
    optional(value, "checksState", string) && optional(value, "mergeability", string) &&
    optional(value, "rebaseRequired", boolean) && optional(value, "labels", (labels) =>
      Array.isArray(labels) && labels.length <= 20 && labels.every((label) => isObject(label) &&
        hasOnlyKeys(label, ["name", "color"]) && metadata(label.name) &&
        (label.color === null || (typeof label.color === "string" && /^[a-f\d]{6}$/i.test(label.color)))));
}

export function isMilestone(value: unknown): boolean {
  return isObject(value) && hasOnlyKeys(value, ["number", "title", "description", "dueOn"]) &&
    positiveU32(value.number) && string(value.title) &&
    Object.hasOwn(value, "description") && nullableString(value.description) && Object.hasOwn(value, "dueOn") && nullableString(value.dueOn);
}
export function isDetail(value: unknown): value is PullRequestDetail {
  const isCheck = (check: unknown): boolean => isObject(check) &&
    hasOnlyKeys(check, ["name", "status", "description", "url", "required", "placeholder"]) &&
    trimmed(check.name) && typeof check.status === "string" &&
    ["pending", "action-required", "success", "failure", "skipped", "neutral", "cancelled"].includes(check.status) &&
    nullableString(check.description) && nullableString(check.url) &&
    optional(check, "required", boolean) && optional(check, "placeholder", boolean);
  const isMerge = (merge: unknown): boolean => isObject(merge) &&
    hasOnlyKeys(merge, ["merge", "squash", "rebase", "fast-forward"]) &&
    boolean(merge.merge) && boolean(merge.squash) && boolean(merge.rebase) && optional(merge, "fast-forward", boolean);
  const removal = (item: unknown): boolean => isObject(item) && hasOnlyKeys(item, ["id", "removedAt", "reason"]) &&
    trimmed(item.id) && rfc3339(item.removedAt) && nullableString(item.reason);
  return isObject(value) && hasOnlyKeys(value, ["summary", "body", "headSha", "reviewers", "assignees", "milestone", "checks", "mergeCapabilities", "mergeQueueRemoval", "mergeQueue", "closingIssues", "maintainerCanModify", "canEditMaintainerEdits", "mergeStateStatus", "behindBy", "requiredContexts", "requiredPolicy"]) &&
    optional(value, "requiredPolicy", (v) => isObject(v) && hasOnlyKeys(v, ["state", "contexts", "checkApps"]) && ["complete", "incomplete", "unknown"].includes(v.state as string) && Array.isArray(v.contexts) && v.contexts.length <= 100 && v.contexts.every((entry) => isObject(entry) && hasOnlyKeys(entry, ["name", "appId"]) && trimmed(entry.name) && Buffer.byteLength(entry.name, "utf8") <= 256 && !/\p{Cc}/u.test(entry.name) && (entry.appId === null || positiveU32(entry.appId))) && Array.isArray(v.checkApps) && v.checkApps.length <= 100 && v.checkApps.every((entry) => isObject(entry) && hasOnlyKeys(entry, ["name", "url", "appId"]) && trimmed(entry.name) && Buffer.byteLength(entry.name, "utf8") <= 256 && !/\p{Cc}/u.test(entry.name) && (entry.url === null || typeof entry.url === "string" && entry.url.length > 0 && entry.url.length <= 4096) && positiveU32(entry.appId))) &&
    optional(value, "mergeQueue", (v) => isObject(v) && hasOnlyKeys(v, ["enabled", "autoMergeAllowed", "entryState"]) && boolean(v.enabled) && boolean(v.autoMergeAllowed) && (v.entryState === null || trimmed(v.entryState))) &&
    optional(value, "requiredContexts", (v) => Array.isArray(v) && v.length <= 100 && v.every((item) => trimmed(item) && Buffer.byteLength(item, "utf8") <= 256 && !/\p{Cc}/u.test(item))) &&
    optional(value, "maintainerCanModify", boolean) && optional(value, "canEditMaintainerEdits", boolean) &&
    isSummary(value.summary) && optional(value, "closingIssues", (v) => isObject(v) && hasOnlyKeys(v, ["totalCount", "issues"]) && u32(v.totalCount) && Array.isArray(v.issues) && v.issues.length <= 10 && v.totalCount >= v.issues.length && v.issues.every((i) => isObject(i) && hasOnlyKeys(i, ["number", "title", "state", "url", "repository"]) && positiveU32(i.number) && string(i.title) && (i.state === "open" || i.state === "closed") && trimmed(i.url) && trimmed(i.repository))) && optional(value, "body", string) && optional(value, "headSha", trimmed) &&
    optional(value, "mergeQueueRemoval", removal) &&
    optional(value, "mergeStateStatus", string) && optional(value, "behindBy", u32) &&
    optional(value, "reviewers", (items) => Array.isArray(items) && items.every(isActor)) &&
    optional(value, "assignees", (items) => Array.isArray(items) && items.every(isActor)) &&
    optional(value, "milestone", (item) => isObject(item) && hasOnlyKeys(item, ["current"]) && Object.hasOwn(item, "current") && (item.current === null || isMilestone(item.current))) &&
    optional(value, "checks", (items) => Array.isArray(items) && items.every(isCheck)) &&
    optional(value, "mergeCapabilities", isMerge);
}

export function isActivity(value: unknown): value is PullRequestActivity {
  const comment = (entry: unknown): boolean => isObject(entry) &&
    hasOnlyKeys(entry, ["id", "kind", "author", "body", "createdAt", "editedAt", "url", "path", "reviewState"]) &&
    trimmed(entry.id) && typeof entry.kind === "string" &&
    ["issue-comment", "review-comment", "review"].includes(entry.kind) &&
    (entry.author === null || isActor(entry.author)) && string(entry.body) && trimmed(entry.createdAt) &&
    nullableString(entry.editedAt) && nullableString(entry.url) && nullableString(entry.path) && nullableString(entry.reviewState);
  const checkRun = (entry: unknown): boolean => isObject(entry) &&
    hasOnlyKeys(entry, ["id", "name", "author", "status", "conclusion", "startedAt", "completedAt", "url"]) &&
    trimmed(entry.id) && trimmed(entry.name) && nullableString(entry.author) && trimmed(entry.status) &&
    nullableString(entry.conclusion) && nullableString(entry.startedAt) && nullableString(entry.completedAt) && nullableString(entry.url);
  return isObject(value) && hasOnlyKeys(value, ["comments", "commentsTruncated", "reviewThreadsTruncated", "viewer", "checkRuns"]) &&
    Array.isArray(value.comments) && value.comments.every(comment) && boolean(value.commentsTruncated) &&
    boolean(value.reviewThreadsTruncated) && trimmed(value.viewer) && Array.isArray(value.checkRuns) && value.checkRuns.every(checkRun);
}

export function isProviderStatus(value: unknown): value is ForgeProviderStatus {
  const isAccount = (account: unknown): boolean => isObject(account) &&
    hasOnlyKeys(account, ["host", "account", "active", "authenticated", "error", "environmentVariable"]) &&
    trimmed(account.host) && trimmed(account.account) && boolean(account.active) && boolean(account.authenticated) &&
    optional(account, "error", trimmed) && optional(account, "environmentVariable", trimmed);
  if (!isObject(value) || !hasOnlyKeys(value, ["kind", "label", "executable", "status", "version", "installHint", "detail", "auth", "tokenDiagnostics"]) ||
      !provider(value.kind) || !trimmed(value.label) || !optional(value, "executable", trimmed) ||
      (value.status !== "available" && value.status !== "missing") || !nullableString(value.version) ||
      !trimmed(value.installHint) || !nullableString(value.detail) || !isObject(value.auth) ||
      !optional(value, "tokenDiagnostics", (d) => value.kind === "github" && isObject(value.auth) && value.auth.status === "authenticated" && isObject(d) && hasOnlyKeys(d, ["kind", "missingScopes"]) &&
        typeof d.kind === "string" && ["classic", "fine-grained", "github-app", "unknown"].includes(d.kind) &&
        optional(d, "missingScopes", (scopes) => d.kind === "classic" && Array.isArray(scopes) && scopes.length <= 3 &&
          scopes.every((scope) => ["repo", "read:org", "workflow"].includes(scope)) && new Set(scopes).size === scopes.length))) return false;
  const auth = value.auth;
  return hasOnlyKeys(auth, ["status", "account", "host", "detail", "accounts"]) &&
    (auth.status === "authenticated" || auth.status === "unauthenticated" || auth.status === "unknown") &&
    (auth.account === null || trimmed(auth.account)) && (auth.host === null || trimmed(auth.host)) &&
    nullableString(auth.detail) && optional(auth, "accounts", (accounts) => Array.isArray(accounts) && accounts.every(isAccount)) &&
    (auth.status !== "unknown" || (auth.account === null && (auth.accounts === undefined || (Array.isArray(auth.accounts) && auth.accounts.length === 0))));
}

function normalizedOrigin(value: unknown): value is string {
  if (!string(value)) return false;
  try {
    const url = new URL(value);
    return (url.protocol === "https:" || url.protocol === "http:") && value === url.origin &&
      url.username === "" && url.password === "";
  } catch { return false; }
}

export function parseGitLabCliRequest(value: unknown): { cwd: string; origin: string; account: string | null } {
  if (!isObject(value) || !hasOnlyKeys(value, ["cwd", "origin", "account"]) ||
      !nonempty(value.cwd) || !normalizedOrigin(value.origin) || !value.origin.startsWith("https://") ||
      !(value.account === null || metadata(value.account))) throw new ForgeError("bad_request");
  return { cwd: value.cwd, origin: value.origin, account: value.account };
}

/** Never formats input or embeds it in an error. */
export function parseCredential(value: unknown): CredentialSnapshot {
  if (!isObject(value) || !hasOnlyKeys(value, ["provider", "origin", "account", "sourceFingerprint", "credentialId", "generation", "value", "secretKind", "source"]) ||
      !provider(value.provider) || !normalizedOrigin(value.origin) || !(value.account === null || metadata(value.account)) ||
      !metadata(value.sourceFingerprint) ||
      !optional(value, "credentialId", (id) => typeof id === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(id)) ||
      !optional(value, "generation", (generation) => isSafePositiveInteger(generation)) ||
      Object.hasOwn(value, "credentialId") !== Object.hasOwn(value, "generation") ||
      (value.provider === "bitbucket" ? !(value.secretKind === "accessToken" || value.secretKind === "apiToken") : Object.hasOwn(value, "secretKind")) ||
      (Object.hasOwn(value, "source") ? value.source !== "glab-cli" || value.provider !== "gitlab" ||
        typeof value.account !== "string" || !/^glab-cli:[0-9a-f]{64}$/.test(value.sourceFingerprint as string) ||
        Object.hasOwn(value, "value") || Object.hasOwn(value, "credentialId") : !nonempty(value.value))) {
    throw new ForgeError("bad_request");
  }
  const snapshot = {
    provider: value.provider, origin: value.origin, account: value.account,
    sourceFingerprint: value.sourceFingerprint,
    ...(value.secretKind === undefined ? {} : { secretKind: value.secretKind as "accessToken" | "apiToken" }),
    ...(value.source === undefined ? {} : { source: "glab-cli" as const }),
    ...(value.credentialId === undefined ? {} : { credentialId: value.credentialId as string, generation: value.generation as number }),
  };
  // Avoid exposing the secret through object inspection, spreads or incidental JSON serialization.
  Object.defineProperty(snapshot, "value", { value: value.source === "glab-cli" ? "" : value.value, enumerable: false });
  return Object.freeze(snapshot) as CredentialSnapshot;
}

const isSafePositiveInteger = (value: unknown): boolean =>
  typeof value === "number" && Number.isSafeInteger(value) && value > 0;

export function parsePauses(value: unknown): ReadonlyArray<Pause> {
  if (!Array.isArray(value) || value.length > 10) throw new ForgeError("bad_request");
  const seen = new Set<string>();
  for (const item of value) {
    if (!isObject(item) || !hasOnlyKeys(item, ["mechanism", "until"]) ||
        (typeof item.mechanism !== "string" || !/^(?:primary-quota-reserve|rate-limit-backoff|(?:primary|reserve)-(?:core|graphql|search|code_search))$/u.test(item.mechanism)) ||
        typeof item.until !== "number" || !Number.isSafeInteger(item.until) || item.until <= 0 || seen.has(item.mechanism)) {
      throw new ForgeError("bad_request");
    }
    seen.add(item.mechanism);
  }
  return value as Pause[];
}

export function parseRefusalReport(value: unknown): ReadonlyArray<RefusalReport> {
  if (!Array.isArray(value) || value.length > 32) throw new ForgeError("transport");
  let last = 0;
  return value.map((item) => {
    if (!isObject(item) || !hasOnlyKeys(item, ["sequence", "operation", "status", "resource", "hasRetryAfter", "hasReset", "kind", "attempt", "until"]) ||
      typeof item.sequence !== "number" || !Number.isSafeInteger(item.sequence) || item.sequence <= last ||
      typeof item.operation !== "string" || !/^[A-Za-z][A-Za-z0-9_.]{0,63}$/u.test(item.operation) ||
      typeof item.status !== "number" || !Number.isSafeInteger(item.status) || item.status < 0 || item.status > 599 ||
      (item.resource !== "core" && item.resource !== "graphql" && item.resource !== "search" && item.resource !== "code_search" && item.resource !== "unknown") ||
      typeof item.hasRetryAfter !== "boolean" || typeof item.hasReset !== "boolean" || (item.kind !== "primary" && item.kind !== "secondary") ||
      typeof item.attempt !== "number" || !Number.isSafeInteger(item.attempt) || item.attempt < 1 || item.attempt > 64 ||
      typeof item.until !== "number" || !Number.isSafeInteger(item.until) || item.until <= 0) throw new ForgeError("transport");
    last = item.sequence;
    return item as unknown as RefusalReport;
  });
}

/** At most one entry per GitHub bucket, all plain bounded numbers: nothing else reaches the host. */
export function parseQuotaReport(value: unknown): ReadonlyArray<QuotaReport> {
  if (!Array.isArray(value) || value.length > 4) throw new ForgeError("transport");
  const seen = new Set<string>();
  const bounded = (item: unknown) => typeof item === "number" && Number.isSafeInteger(item) && item >= 0 && item <= 0xffff_ffff_ffff;
  return value.map((item) => {
    if (!isObject(item) || !hasOnlyKeys(item, ["resource", "limit", "remaining", "resetAtMs", "restored"]) ||
        (item.resource !== "core" && item.resource !== "graphql" && item.resource !== "search" && item.resource !== "code_search") || seen.has(item.resource) ||
        !bounded(item.limit) || !bounded(item.remaining) || !bounded(item.resetAtMs) || typeof item.restored !== "boolean") throw new ForgeError("transport");
    seen.add(item.resource);
    return { resource: item.resource, limit: item.limit as number, remaining: item.remaining as number, resetAtMs: item.resetAtMs as number, restored: item.restored };
  });
}

export function parseProviderRequest(value: unknown): ForgeProviderRequest {
  if (!isObject(value) || !hasOnlyKeys(value, ["cwd", "credential", "pauses"]) || !optional(value, "cwd", nonempty) ||
      (Object.hasOwn(value, "pauses") && !Object.hasOwn(value, "credential"))) {
    throw new ForgeError("bad_request");
  }
  if (Object.hasOwn(value, "pauses")) parsePauses(value.pauses);
  return {
    ...(value.cwd === undefined ? {} : { cwd: value.cwd as string }),
    ...(Object.hasOwn(value, "credential") ? { credential: parseCredential(value.credential) } : {}),
  };
}

export function parseRepositoryParentRequest(value: unknown): { key: import("./protocol.ts").RepositoryKey; context: ForgeRequestContext } {
  if (!isObject(value) || !hasOnlyKeys(value, ["cwd", "host", "repository", "credential", "pauses"])) throw new ForgeError("bad_request");
  const parsed = parsePullRequestRequest({ ...value, number: 1 });
  const { number: _number, ...key } = parsed.key;
  if (!repositoryParts(key.repository)) throw new ForgeError("bad_request");
  return { key, context: parsed.context };
}

export function parsePullRequestRequest(value: unknown): { key: PullRequestKey; context: ForgeRequestContext } {
  if (!isObject(value) || !hasOnlyKeys(value, ["cwd", "host", "repository", "number", "credential", "pauses"]) ||
      (Object.hasOwn(value, "pauses") && !Object.hasOwn(value, "credential"))) {
    throw new ForgeError("bad_request");
  }
  if (Object.hasOwn(value, "pauses")) parsePauses(value.pauses);
  const key = parsePullRequestKey({ cwd: value.cwd, host: value.host, repository: value.repository, number: value.number });
  if (!Object.hasOwn(value, "credential")) return { key, context: {} };
  const credential = parseCredential(value.credential);
  // The selected token is valid only for its normalized authority, including any non-default port.
  if (new URL(credential.origin).host !== key.host.toLowerCase()) throw new ForgeError("bad_request");
  return { key, context: { credential } };
}

// owner/name, or an Azure DevOps path up to _git/<name> (v1 Azure repository keys, docs/design/forge-azure-devops.md).
function listRepository(repository: string): boolean {
  const parts = repository.split("/");
  if (parts.some((part) => !part || part === "." || part === "..")) return false;
  return parts.length === 2 || (parts.length >= 3 && parts.length <= 6 && parts.at(-2)?.toLowerCase() === "_git");
}

export function parsePullRequestListRequest(value: unknown): { key: PullRequestListKey; context: ForgeRequestContext } {
  if (!isObject(value) || !hasOnlyKeys(value, ["cwd", "host", "repository", "scopeId", "query", "author", "draft", "review", "checks", "labels", "state", "involvement", "limit", "cursor", "credential", "pauses"]) ||
      !nonempty(value.cwd) || !metadata(value.host) || !metadata(value.repository) || !listRepository(value.repository) || !metadata(value.scopeId) ||
      !optional(value, "query", (q) => typeof q === "string" && q === q.trim() && q.length <= 200) ||
      !optional(value, "author", (a) => typeof a === "string" && /^(?=.{1,39}$)[a-z\d]+(?:-[a-z\d]+)*$/i.test(a)) ||
      !optional(value, "draft", boolean) ||
      !optional(value, "review", (v) => ["approved", "changes-requested", "review-required", "none"].includes(v as string)) ||
      !optional(value, "checks", (v) => ["passing", "failing", "pending"].includes(v as string)) ||
      !optional(value, "labels", (v) => Array.isArray(v) && v.length > 0 && v.length <= 10 && v.every((label) => typeof label === "string" && label.length > 0 && label.length <= 100 && label === label.trim() && !/["\\\x00-\x1f\x7f-\x9f\u2028\u2029]/u.test(label))) ||
      !["all", "open", "closed", "merged"].includes(value.state as string) ||
      !["all", "reviewing", "authored", "assigned", "mentions"].includes(value.involvement as string) ||
      !positiveU32(value.limit) || value.limit > 50 || (Object.hasOwn(value, "pauses") && !Object.hasOwn(value, "credential"))) throw new ForgeError("bad_request");
  if (Object.hasOwn(value, "pauses")) parsePauses(value.pauses);
  const { cwd, host, repository, scopeId, query, author, draft, review, checks, labels, state, involvement, limit, cursor } = value;
  const key = { cwd, host, repository, scopeId, ...(query === undefined ? {} : { query }), state, involvement, limit,
    ...(author === undefined ? {} : { author }), ...(draft === undefined ? {} : { draft }),
    ...(review === undefined ? {} : { review }), ...(checks === undefined ? {} : { checks }), ...(labels === undefined ? {} : { labels }),
    ...(cursor === undefined ? {} : { cursor }) } as PullRequestListKey;
  if (Object.hasOwn(value, "cursor") && (!isObject(cursor) || !hasOnlyKeys(cursor, ["updatedBefore", "delivered", "seenAt", "resumeAfter", "scopeHash"]) ||
      !rfc3339(cursor.updatedBefore) || !u32(cursor.delivered) || !optional(cursor, "seenAt", (v) => Array.isArray(v) && v.length <= 128 && v.every(positiveU32)) ||
      !optional(cursor, "resumeAfter", (v) => nonempty(v) && v.length <= 4096) || cursor.scopeHash !== listScopeHash(key))) throw new ForgeError("bad_request");
  if (!Object.hasOwn(value, "credential")) return { key, context: {} };
  const credential = parseCredential(value.credential);
  if (new URL(credential.origin).host !== key.host.toLowerCase()) throw new ForgeError("bad_request");
  return { key, context: { credential } };
}

export function parseFakeOptions(value: unknown): FakeOptions {
  if (value === undefined) return {};
  if (!isObject(value) || !hasOnlyKeys(value, ["pullRequests", "failures"]) ||
      !optional(value, "pullRequests", (records) => Array.isArray(records) && records.every(isSummary)) ||
      !optional(value, "failures", (failures) => Array.isArray(failures) && failures.every((item: unknown) => item === "transport"))) {
    throw new ForgeError("bad_request");
  }
  return {
    ...(value.pullRequests === undefined ? {} : { pullRequests: value.pullRequests as PullRequestSummary[] }),
    ...(value.failures === undefined ? {} : { failures: value.failures as "transport"[] }),
  };
}

export function parsePullRequestKey(value: unknown): PullRequestKey {
  if (!isObject(value) || !hasOnlyKeys(value, ["cwd", "host", "repository", "number"]) ||
      !nonempty(value.cwd) || !nonempty(value.host) || !nonempty(value.repository) || !positiveU32(value.number)) {
    throw new ForgeError("bad_request");
  }
  return { cwd: value.cwd, host: value.host, repository: value.repository, number: value.number };
}

const SPEND_COUNTS = ["calls", "graphqlCalls", "graphqlPoints", "estimatedCalls", "estimatedPoints", "restCalls", "notModified", "refused", "held", "unanswered"] as const;
const SPEND_ROUTE = /^(?:GET|POST|PUT|PATCH|DELETE|OTHER) \/[A-Za-z0-9_{}/-]{0,200}$|^other$/u;

/** `quota.spend`: at most two hourly windows of bounded, value-free counts per operation and route. */
export function parseSpendReport(value: unknown): SpendReport {
  const count = (item: unknown) => typeof item === "number" && Number.isSafeInteger(item) && item >= 0;
  if (!isObject(value) || !hasOnlyKeys(value, ["windows"]) || !Array.isArray(value.windows) || value.windows.length > 2) throw new ForgeError("transport");
  let lastStart = 0;
  const windows = value.windows.map((window: unknown) => {
    if (!isObject(window) || !hasOnlyKeys(window, ["startMs", "operations"]) || !count(window.startMs) || (window.startMs as number) % 3_600_000 !== 0 ||
        (window.startMs as number) <= lastStart || !Array.isArray(window.operations) || window.operations.length > 65) throw new ForgeError("transport");
    lastStart = window.startMs as number;
    const names = new Set<string>();
    const operations = window.operations.map((operation: unknown) => {
      if (!isObject(operation) || !hasOnlyKeys(operation, ["operation", ...SPEND_COUNTS, "routes"]) || typeof operation.operation !== "string" ||
          !/^[A-Za-z][A-Za-z0-9_.]{0,63}$/u.test(operation.operation) || names.has(operation.operation) ||
          !SPEND_COUNTS.every((key) => count(operation[key])) || !Array.isArray(operation.routes) || operation.routes.length > 17) throw new ForgeError("transport");
      names.add(operation.operation);
      const routes = new Set<string>();
      for (const route of operation.routes as unknown[]) {
        if (!isObject(route) || !hasOnlyKeys(route, ["route", "calls", "notModified"]) || typeof route.route !== "string" || !SPEND_ROUTE.test(route.route) ||
            routes.has(route.route) || !count(route.calls) || !count(route.notModified)) throw new ForgeError("transport");
        routes.add(route.route);
      }
      return operation;
    });
    return { startMs: window.startMs as number, operations };
  });
  return { windows } as unknown as SpendReport;
}
