import { createHash } from "node:crypto";
import { isIssueResult, isIssueCommentPage, isIssueSearchPage, validIssueCreatedSince, validIssueAccountId } from "./drivers/github-issue.ts";
import { isRepositoryParent } from "./drivers/github-repository-parent.ts";
import {
  errorFrame, ForgeError, HelperCredentialFence, hasOnlyKeys, isId, isObject, MAX_FRAME_LENGTH, MAX_PENDING,
  MAX_WRITER_BYTES, MAX_WRITER_FRAMES, PROTOCOL_VERSION, type ErrorCode, type ForgeDriver,
  type CredentialSnapshot, type PullRequestKey,
  type QuotaReport,
} from "./protocol.ts";
import { isActivity, isDetail, isProviderStatus, isSummary, parseCredential, parsePauses, parseQuotaReport, parseRefusalReport, parseSpendReport, parseFakeOptions, parseGitLabCliRequest, parseProviderRequest, parsePullRequestRequest, parsePullRequestListRequest, parseRepositoryParentRequest } from "./validation.ts";
import { listCursorAt } from "./list-cursor.ts";
import type { PullRequestListResult, PullRequestSearchResult } from "@goat2/contracts-rs";
import { isMutationMethod, isWriteMethod, isWriteResult, parseWriteRequest, WritePreconditionError, PartialRerunUnknown } from "./pr-writes.ts";
import { IssueWritePreconditionError } from "./drivers/github-issue-writes.ts";
import { isContents, isDiff, isTimeline, isCheckLog, isWorkflowRuns, isViewedFiles, isDeployments, parseRead, type DiffKey, type ContentsKey, type CheckLogKey, type WorkflowRunsKey } from "./pr-reads.ts";
import { isCheckoutInfo } from "./checkout-info.ts";
import { isSearchResultFor, parsePullRequestSearchRequest, searchCursorAt } from "./search-request.ts";
import { frameDiff, resumeCursor } from "./diff-frame.ts";
import { boundReviewHunks } from "./review-hunks.ts";

export interface ServerOptions {
  /** Writes a protocol line without LF; done runs after it is flushed or fails. */
  readonly write: (line: string, done: (error?: Error | null) => void) => void;
  readonly diagnostic: (message: string) => void;
  readonly exit: (code: number) => void;
  readonly stopInput?: () => void;
  /** No production driver is implicit. Fixture factories may interpret their own seed data. */
  readonly makeDriver: (name: string, seed: unknown, settings: unknown) => ForgeDriver | undefined;
  readonly shutdownGraceMs?: number;
}

interface Pending {
  readonly id: number;
  readonly method: string;
  readonly abort: AbortController;
  readonly done: Promise<void>;
  readonly operationSettled: Promise<void>;
  readonly finish: (frame: object) => void;
  readonly release: () => void;
  readonly releaseOperation: () => void;
  settled: boolean;
  operationDone: boolean;
  /** A cancel acknowledgement is already waiting on this request. */
  cancelAcked: boolean;
}
interface WriteItem {
  readonly line: string;
  readonly bytes: number;
  readonly done: () => void;
}

function safeCode(cause: unknown): ErrorCode {
  if (cause instanceof ForgeError && ["bad_request", "unavailable", "unauthenticated", "forbidden", "not_found", "transport", "cancelled", "busy", "rate_limited", "payload_too_large", "origin_viewer_unavailable", "checkout_unsupported", "result_unknown", "write_precondition"].includes(cause.code)) return cause.code;
  return "transport";
}

// Run before serialization and before success can leave the helper. Inspect keys too; never redact
// individual fields or stringify the result to look for the secret.
function containsCredential(value: unknown, credential: CredentialSnapshot | undefined): boolean {
  if (credential === undefined || credential.value.length === 0) return false;
  const secret = credential.value;
  const stack: unknown[] = [value];
  const seen = new Set<object>();
  while (stack.length > 0) {
    const current = stack.pop();
    if (typeof current === "string" && current.includes(secret)) return true;
    if (typeof current !== "object" || current === null || seen.has(current)) continue;
    seen.add(current);
    for (const [key, item] of Object.entries(current)) {
      if (key.includes(secret)) return true;
      stack.push(item);
    }
  }
  return false;
}

function sameIdentity(value: { host: string; repository: string; number: number }, key: PullRequestKey): boolean {
  return value.host === key.host && value.repository === key.repository && value.number === key.number;
}

export function createServer(options: ServerOptions) {
  let driver: ForgeDriver | undefined;
  let state: "open" | "closing" | "ended" = "open";
  let closing: Promise<void> | undefined;
  let disposal: Promise<void> | undefined;
  const credentialFence = new HelperCredentialFence();
  // Serialize snapshots per admitted credential. The revision is global to this helper
  // generation, so it remains monotonic for each credential without retaining its secret.
  const snapshotQueues = new Map<string, Promise<void>>();
  let nextSnapshotRevision = 0;
  async function withSnapshot<T>(credential: CredentialSnapshot, capture: () => Promise<T>): Promise<{ value: T; revision: number }> {
    const key = createHash("sha256").update(JSON.stringify([credential.provider, credential.origin, credential.account, credential.sourceFingerprint, credential.credentialId ?? null, credential.generation ?? null, credential.value])).digest("hex");
    const previous = snapshotQueues.get(key);
    let release: () => void = () => {};
    const tail = new Promise<void>((resolve) => { release = resolve; });
    snapshotQueues.set(key, tail);
    try {
      if (previous) await previous;
      const value = await capture();
      if (nextSnapshotRevision >= Number.MAX_SAFE_INTEGER) throw new ForgeError("transport");
      return { value, revision: ++nextSnapshotRevision };
    } finally {
      release();
      if (snapshotQueues.get(key) === tail) snapshotQueues.delete(key);
    }
  }
  const dispose = (): Promise<void> => {
    if (disposal !== undefined) return disposal;
    try { disposal = Promise.resolve(driver?.dispose?.()).then(() => {}, () => {}); }
    catch { disposal = Promise.resolve(); }
    return disposal;
  };
  const pending = new Map<number, Pending>();
  const operations = new Set<Pending>();
  // Cancelled operations remain accounted for until their underlying promise settles.
  const late = new Set<number>();
  const direct = new Map<number, number>();
  const queue: WriteItem[] = [];
  let active: WriteItem | undefined;
  let queuedBytes = 0;
  let idle: (() => void) | undefined;
  const ended = () => state === "ended";

  const terminate = (code: number, diagnostic?: string) => {
    if (state === "ended") return;
    state = "ended";
    void dispose();
    credentialFence.clear();
    if (diagnostic !== undefined) options.diagnostic(diagnostic);
    options.stopInput?.();
    for (const entry of pending.values()) { entry.abort.abort(); entry.release(); }
    pending.clear();
    for (const entry of operations) { entry.abort.abort(); entry.releaseOperation(); }
    operations.clear();
    late.clear();
    direct.clear();
    queue.length = 0;
    queuedBytes = 0;
    idle?.();
    idle = undefined;
    options.exit(code);
  };

  const pump = () => {
    if (active !== undefined || state === "ended") return;
    const item = queue.shift();
    if (item === undefined) { idle?.(); idle = undefined; return; }
    active = item;
    let called = false;
    try {
      options.write(item.line, (error) => {
        if (called) return;
        called = true;
        active = undefined;
        queuedBytes -= item.bytes;
        if (error != null) { terminate(1, "Output stream failed"); return; }
        item.done();
        pump();
      });
    } catch {
      terminate(1, "Output stream failed");
    }
  };

  const sendDirect = (id: number, frame: object): Promise<void> => {
    direct.set(id, (direct.get(id) ?? 0) + 1);
    return send(id, frame, () => {
      const count = direct.get(id);
      if (count === 1) direct.delete(id);
      else if (count !== undefined) direct.set(id, count - 1);
    });
  };
  const flush = (): Promise<void> => active === undefined && queue.length === 0
    ? Promise.resolve()
    : new Promise<void>((resolve) => { idle = resolve; });

  const send = (id: number, frame: object, afterFlush?: () => void): Promise<void> => {
    let line: string;
    try {
      line = JSON.stringify(frame);
      if (typeof line !== "string" || Buffer.byteLength(line, "utf8") > MAX_FRAME_LENGTH) throw new Error();
    } catch {
      line = JSON.stringify({ id, error: errorFrame(isMutationMethod(pending.get(id)?.method ?? "") ? "result_unknown" : "transport") });
    }
    if (state === "ended") { afterFlush?.(); return Promise.resolve(); }
    const bytes = Buffer.byteLength(line, "utf8") + 1;
    if (queue.length + (active === undefined ? 0 : 1) >= MAX_WRITER_FRAMES || queuedBytes + bytes > MAX_WRITER_BYTES) {
      terminate(1, "Output queue full");
      return Promise.resolve();
    }
    return new Promise<void>((resolve) => {
      queue.push({ line, bytes, done: () => { afterFlush?.(); resolve(); } });
      queuedBytes += bytes;
      pump();
    });
  };

  const start = (id: number, method: string, params: unknown, operation: (signal: AbortSignal, hold: (credential: CredentialSnapshot | undefined) => void) => unknown) => {
    const releaseCredentials: Array<() => void> = [];
    let heldCredential: CredentialSnapshot | undefined;
    const hold = (credential: CredentialSnapshot | undefined) => {
      if (credential !== undefined) {
        heldCredential = credential;
        if (credential.source === "glab-cli") releaseCredentials.push(credentialFence.retainCliForRequest(new URL(credential.origin).host));
        releaseCredentials.push(credentialFence.retain(credential.value));
      }
    };
    let resolveDone: () => void = () => {};
    const done = new Promise<void>((resolve) => { resolveDone = resolve; });
    let resolveOperation: () => void = () => {};
    const operationSettled = new Promise<void>((resolve) => { resolveOperation = resolve; });
    const entry: Pending = {
      id, method, abort: new AbortController(), done, operationSettled, settled: false, operationDone: false, cancelAcked: false,
      release: resolveDone, releaseOperation: resolveOperation,
      finish: (frame) => {
        if (entry.settled || state === "ended") return;
        entry.settled = true;
        void send(id, frame).then(() => {
          if (pending.get(id) === entry) pending.delete(id);
          entry.release();
        });
      },
    };
    pending.set(id, entry);
    operations.add(entry);
    const complete = (frame: object) => {
      for (const release of releaseCredentials) release();
      entry.operationDone = true;
      operations.delete(entry);
      entry.releaseOperation();
      late.delete(id);
      entry.finish(entry.abort.signal.aborted ? { id, error: errorFrame(isMutationMethod(method) ? "result_unknown" : "cancelled"), ...(isObject(frame) && Array.isArray(frame.refusals) ? { refusals: frame.refusals } : {}), ...(isObject(frame) && Array.isArray(frame.pauses) ? { pauses: frame.pauses } : {}), ...(isObject(frame) && Array.isArray(frame.quota) ? { quota: frame.quota } : {}), ...(isObject(frame) && typeof frame.snapshotRevision === "number" ? { snapshotRevision: frame.snapshotRevision } : {}) } : frame);
    };
    const respond = async (result: unknown, cause?: unknown) => {
      let pauses: unknown[] = [];
      // Present whenever the driver reports pauses: an empty list tells the host they are lifted.
      let reported = false;
      let quota: ReadonlyArray<QuotaReport> | undefined;
      let refusals: ReturnType<typeof parseRefusalReport> | undefined;
      try {
        let snapshotRevision: number | undefined;
        if (heldCredential !== undefined && (driver?.refusalReport || driver?.quotaReport || driver?.pauseUpdates)) {
          const held = heldCredential;
          const snapshot = await withSnapshot(held, async () => {
            if (driver?.refusalReport) {
              const observed = parseRefusalReport(await driver.refusalReport(held, AbortSignal.timeout(1_000)));
              if (credentialFence.contains(observed)) throw new ForgeError("transport");
              refusals = observed;
            }
            if (driver?.quotaReport) {
              const observed = parseQuotaReport(await driver.quotaReport(held, AbortSignal.timeout(1_000)));
              if (credentialFence.contains(observed)) throw new ForgeError("transport");
              quota = observed;
            }
            if (driver?.pauseUpdates) {
              const updates = parsePauses(await driver.pauseUpdates(held, AbortSignal.timeout(1_000)));
              const identity = { provider: held.provider, origin: held.origin, account: held.account, sourceFingerprint: held.sourceFingerprint, ...(held.credentialId === undefined ? {} : { credentialId: held.credentialId, generation: held.generation }) };
              const observed = updates.map((update) => ({ identity, ...update }));
              if (credentialFence.contains(observed)) throw new ForgeError("transport");
              pauses = observed;
              reported = true;
            }
          });
          snapshotRevision = snapshot.revision;
        }
        const code = safeCode(cause);
        const retryAt = cause instanceof ForgeError ? cause.retryAt : undefined;
        const acceptedRuns = cause instanceof ForgeError ? cause.acceptedRuns : undefined;
        const observed = pauses.map((pause) => (pause as { until: number }).until);
        const retry = retryAt ?? (observed.length ? Math.max(...observed) : undefined);
        const extra = { ...(reported ? { pauses } : {}), ...(quota === undefined ? {} : { quota }), ...(refusals === undefined ? {} : { refusals }), ...(snapshotRevision === undefined ? {} : { snapshotRevision }) };
        if (cause === undefined && method === "pr.list" && result !== undefined && !credentialFence.contains(result)) {
          const key = parsePullRequestListRequest(params).key;
          let page = result as PullRequestListResult;
          const fits = () => Buffer.byteLength(JSON.stringify({ id, result: page, ...extra }), "utf8") <= MAX_FRAME_LENGTH;
          if (!fits()) {
            const items = [...page.items];
            do {
              items.pop();
              if (!items.length) throw new ForgeError("payload_too_large");
              page = { ...page, items: [...items], truncated: true, continues: true, nextCursor: listCursorAt(key, items, items.length) };
            } while (!fits());
          }
          complete({ id, result: page, ...extra });
        } else if (cause === undefined && method === "pr.search" && result !== undefined && !credentialFence.contains(result)) {
          const key = parsePullRequestSearchRequest(params).key;
          let page = result as PullRequestSearchResult;
          const fits = () => Buffer.byteLength(JSON.stringify({ id, result: page, ...extra }), "utf8") <= MAX_FRAME_LENGTH;
          while (!fits()) {
            const items = page.items.slice(0, -1);
            if (!items.length) throw new ForgeError("payload_too_large");
            page = { ...page, items, truncated: true, nextCursor: searchCursorAt(key, items) };
          }
          complete({ id, result: page, ...extra });
        } else if (cause === undefined && method === "pr.diff" && result !== undefined && isDiff(result) && isObject(params) && !credentialFence.contains(result)) {
          const resume = resumeCursor(params);
          if (credentialFence.contains(resume ? resume.source : params.cursor)) throw new ForgeError("transport");
          complete({ id, result: frameDiff(params, result, id, extra), ...extra });
        } else if (cause === undefined && method === "pr.timeline" && result !== undefined && !credentialFence.contains(result) && Buffer.byteLength(JSON.stringify({ id, result, ...extra }), "utf8") > MAX_FRAME_LENGTH) {
          boundReviewHunks(result, 0);
          if (Buffer.byteLength(JSON.stringify({ id, result, ...extra }), "utf8") > MAX_FRAME_LENGTH) complete({ id, error: errorFrame("payload_too_large"), ...extra });
          else complete({ id, result, ...extra });
        } else if (cause === undefined && ["issue.get", "issue.comments", "issue.search", "pr.timeline", "pr.diff", "pr.diff_file_contents", "pr.checkout_info", "pr.check_log", "pr.workflow_runs", "pr.deployments"].includes(method) && result !== undefined && Buffer.byteLength(JSON.stringify({ id, result, ...extra }), "utf8") > MAX_FRAME_LENGTH) {
          complete({ id, error: errorFrame("payload_too_large"), ...extra });
        } else complete(cause !== undefined ? { id, error: errorFrame(code, retry, acceptedRuns), ...extra }
          : result === undefined || credentialFence.contains(result) ? { id, error: errorFrame(isMutationMethod(method) ? "result_unknown" : "transport"), ...extra }
          : { id, result, ...extra });
      } catch (error) { complete({ id, error: errorFrame(isMutationMethod(method) ? "result_unknown" : safeCode(error)), ...(refusals === undefined ? {} : { refusals }) }); }
    };
    try {
      Promise.resolve(credentialFence.run(() => operation(entry.abort.signal, hold), releaseCredentials)).then(
        (result: unknown) => { void respond(result); },
        (cause: unknown) => { void respond(undefined, cause); },
      );
    } catch (cause) { void respond(undefined, cause); }
  };

  const restore = async (params: unknown, credential: CredentialSnapshot | undefined, signal: AbortSignal) => {
    if (!isObject(params) || !Object.hasOwn(params, "pauses")) return;
    const pauses = parsePauses(params.pauses);
    if (!pauses.length) return;
    const restorePauses = driver?.restorePauses;
    if (!credential || !restorePauses) throw new ForgeError("bad_request");
    await restorePauses(credential, pauses, signal);
  };

  const dispatch = (method: string, params: unknown, signal: AbortSignal, hold: (credential: CredentialSnapshot | undefined) => void): unknown => {
    if (isWriteMethod(method)) {
      if (!driver) throw new ForgeError("bad_request");
      const { key, context, input } = parseWriteRequest(method, params);
      if (method.startsWith("issue.") && context.credential?.provider !== "github") throw new ForgeError("unavailable");
      if ((method === "pr.assignee_candidates" || method === "pr.set_assignees" || method === "pr.milestone_candidates" || method === "pr.set_milestone" || method === "pr.watch_fingerprints") && context.credential?.provider !== "github") throw new ForgeError("unavailable");
      hold(context.credential);
      const selected = driver;
      const run = () => {
        const operation = selected.writePullRequest?.(method, key, input, signal, context);
        if (!operation) throw new ForgeError("unavailable");
        return operation;
      };
      return (isObject(params) && Object.hasOwn(params, "pauses") ? restore(params, context.credential, signal).then(run) : run()).then((value) => {
        const result: unknown = structuredClone(value);
        if (!isWriteResult(method, result) || containsCredential(result, context.credential) ||
            (method === "pr.run_action" && isObject(result) && isObject(result.summary) &&
              (!isSummary(result.summary) || !sameIdentity(result.summary, key)))) throw new ForgeError(isMutationMethod(method) ? "result_unknown" : "transport");
        return result;
      }).catch((cause: unknown) => {
        // Provider operations may consist of several requests; any failure after invocation can
        // follow an already-applied first step. Keep the outcome conservative and never retry.
        if (cause instanceof WritePreconditionError || cause instanceof IssueWritePreconditionError) throw new ForgeError("write_precondition");
        if (cause instanceof PartialRerunUnknown && method === "pr.run_action" && input.action === "rerun-all-checks") throw new ForgeError("result_unknown", undefined, cause.acceptedRuns);
        if (isMutationMethod(method)) throw new ForgeError("result_unknown");
        throw cause;
      });
    }
    switch (method) {
      case "initialize": {
        if (driver !== undefined || !isObject(params) || !hasOnlyKeys(params, ["protocol", "driver", "fake", "settings"]) ||
            params.protocol !== PROTOCOL_VERSION || typeof params.driver !== "string" || params.driver.length === 0) {
          throw new ForgeError("bad_request");
        }
        if (params.driver !== "fake" && Object.hasOwn(params, "fake")) throw new ForgeError("bad_request");
        if (params.driver !== "v1" && Object.hasOwn(params, "settings")) throw new ForgeError("bad_request");
        // Seed data is restricted to the fixture-only fake and cannot carry a credential snapshot.
        if (params.driver === "fake") parseFakeOptions(params.fake);
        const selected = options.makeDriver(params.driver, params.fake, params.settings);
        if (selected === undefined) throw new ForgeError("unavailable");
        driver = selected;
        return { protocol: PROTOCOL_VERSION, driver: params.driver };
      }
      case "pr.list": {
        const listDriver = driver;
        if (listDriver === undefined) throw new ForgeError("bad_request");
        const { key, context } = parsePullRequestListRequest(params);
        hold(context.credential);
        const run = () => {
          const operation = listDriver.listPullRequests?.(key, signal, context);
          if (!operation) throw new ForgeError("unavailable");
          return operation;
        };
        return (isObject(params) && Object.hasOwn(params, "pauses") ? restore(params, context.credential, signal).then(run) : run()).then((page) => {
          const result: unknown = structuredClone(page);
          if (!isObject(result) || !hasOnlyKeys(result, ["scopeId", "host", "repository", "items", "truncated", "continues", "nextCursor", "serverFilteredFields"]) ||
              result.scopeId !== key.scopeId || result.host !== key.host || result.repository !== key.repository ||
              !Array.isArray(result.items) || !result.items.every((item) => isSummary(item) && item.host === key.host && item.repository === key.repository) ||
              typeof result.truncated !== "boolean" || typeof result.continues !== "boolean" || containsCredential(result, context.credential)) throw new ForgeError("transport");
          if (Object.hasOwn(result, "serverFilteredFields")) {
            const fields = result.serverFilteredFields;
            if (context.credential?.provider !== "github" || !Array.isArray(fields) || fields.length < 1 || fields.length > 3 || new Set(fields).size !== fields.length ||
                !fields.every((field: unknown) => (field === "review" || field === "checks" || field === "labels") && key[field] !== undefined)) throw new ForgeError("transport");
          }
          if (Object.hasOwn(result, "nextCursor")) {
            try { parsePullRequestListRequest({ ...key, cursor: result.nextCursor }); }
            catch { throw new ForgeError("transport"); }
          }
          return result;
        });
      }
      case "pr.search": {
        const searchDriver = driver;
        if (searchDriver === undefined) throw new ForgeError("bad_request");
        const { key, context } = parsePullRequestSearchRequest(params);
        hold(context.credential);
        const run = () => {
          const operation = searchDriver.searchPullRequests?.(key, signal, context);
          if (!operation) throw new ForgeError("unavailable");
          return operation;
        };
        return (isObject(params) && Object.hasOwn(params, "pauses") ? restore(params, context.credential, signal).then(run) : run()).then((page) => {
          const result: unknown = structuredClone(page);
          if (!isSearchResultFor(key, result) || !(result as PullRequestSearchResult).items.every(isSummary) ||
              containsCredential(result, context.credential)) throw new ForgeError("transport");
          return result;
        });
      }
      case "repository.parent": {
        if (driver === undefined) throw new ForgeError("bad_request");
        const { key, context } = parseRepositoryParentRequest(params);
        hold(context.credential);
        const run = () => {
          const operation = driver?.getRepositoryParent?.(key, signal, context);
          if (!operation) throw new ForgeError("unavailable");
          return operation;
        };
        return (isObject(params) && Object.hasOwn(params, "pauses") ? restore(params, context.credential, signal).then(run) : run()).then((value) => {
          const result: unknown = structuredClone(value);
          if (!isRepositoryParent(result, key.repository) || containsCredential(result, context.credential)) throw new ForgeError("transport");
          return result;
        });
      }
      case "pr.checkout_info": {
        if (driver === undefined) throw new ForgeError("bad_request");
        const checkoutDriver = driver;
        const { key, context } = parsePullRequestRequest(params);
        hold(context.credential);
        const run = () => {
          const operation = checkoutDriver.getCheckoutInfo?.(key, signal, context);
          if (!operation) throw new ForgeError("unavailable");
          return operation;
        };
        return (isObject(params) && Object.hasOwn(params, "pauses") ? restore(params, context.credential, signal).then(run) : run()).then((value) => {
          const result: unknown = structuredClone(value);
          if (!isCheckoutInfo(result) || result.number !== key.number || containsCredential(result, context.credential)) throw new ForgeError("transport");
          return result;
        });
      }
      case "issue.get": {
        if (driver === undefined) throw new ForgeError("bad_request");
        const { key, context } = parsePullRequestRequest(params);
        hold(context.credential);
        const run = () => { const op = driver?.getIssue?.(key, signal, context); if (!op) throw new ForgeError("unavailable"); return op; };
        return (isObject(params) && Object.hasOwn(params, "pauses") ? restore(params, context.credential, signal).then(run) : run()).then((value) => {
          const result: unknown = structuredClone(value);
          if (containsCredential(result, context.credential) || !isIssueResult(result, key)) throw new ForgeError("transport");
          return result;
        });
      }
      case "issue.comments":
      case "issue.search": {
        if (driver === undefined || !isObject(params)) throw new ForgeError("bad_request");
        const extras = method === "issue.comments" ? ["page"] : ["page", "offset", "state", "query", "labels", "assignedToMe", "createdSince", "expectedAccountId"];
        if (!hasOnlyKeys(params, ["cwd", "host", "repository", "number", "credential", "pauses", ...extras]) || !Number.isSafeInteger(params.page) || (params.page as number) < (method === "issue.comments" ? 0 : 1) || (params.page as number) > (method === "issue.comments" ? 15000 : 34)) throw new ForgeError("bad_request");
        const base: Record<string, unknown> = {};
        for (const key of ["cwd", "host", "repository", "number", "credential", "pauses"]) if (Object.hasOwn(params, key)) base[key] = params[key];
        const { key, context } = parsePullRequestRequest(base);
        const page = params.page as number;
        hold(context.credential);
        const run = (): Promise<unknown> => {
          if (method === "issue.comments") {
            const input = { ...key, page };
            const op = driver?.getIssueComments?.(input, signal, context);
            if (!op) throw new ForgeError("unavailable");
            return op.then((result) => { if (containsCredential(result, context.credential) || !isIssueCommentPage(result, input)) throw new ForgeError("transport"); return result; });
          }
          if ((params.state !== "open" && params.state !== "closed") || typeof params.query !== "string" || params.query.length > 256 || /\p{Cc}/u.test(params.query) || params.offset !== undefined && (!Number.isSafeInteger(params.offset) || (params.offset as number) < 0 || (params.offset as number) > 29) || typeof params.assignedToMe !== "boolean" || !Array.isArray(params.labels) || params.labels.length > 10 || !params.labels.every((label) => typeof label === "string" && label.length > 0 && label.length <= 100 && !/\p{Cc}/u.test(label))) throw new ForgeError("bad_request");
          if (params.createdSince !== undefined ? (!validIssueCreatedSince(params.createdSince) || !validIssueAccountId(params.expectedAccountId) || params.state !== "open" || page !== 1 || params.offset !== undefined || params.query !== "" || params.labels.length !== 0 || params.assignedToMe) : params.expectedAccountId !== undefined) throw new ForgeError("bad_request");
          const input: import("./drivers/github-issue.ts").IssueSearchKey = { ...key, page, ...(params.offset === undefined ? {} : { offset: params.offset as number }), ...(typeof params.createdSince === "string" && typeof params.expectedAccountId === "string" ? { createdSince: params.createdSince, expectedAccountId: params.expectedAccountId } : {}), state: params.state, query: params.query, labels: params.labels as string[], assignedToMe: params.assignedToMe };
          const op = driver?.searchIssues?.(input, signal, context);
          if (!op) throw new ForgeError("unavailable");
          return op.then((result) => { if (containsCredential(result, context.credential) || !isIssueSearchPage(result, input)) throw new ForgeError("transport"); return result; });
        };
        return Object.hasOwn(params, "pauses") ? restore(params, context.credential, signal).then(run) : run();
      }
      case "pr.get":
      case "pr.detail":
      case "pr.activity": {
        if (driver === undefined) throw new ForgeError("bad_request");
        const bound = driver;
        const { key, context } = parsePullRequestRequest(params);
        hold(context.credential);
        const run = (): Promise<unknown> => {
          const operation = method === "pr.get"
            ? bound.getPullRequest(key, signal, context)
            : method === "pr.detail" ? bound.getPullRequestDetail?.(key, signal, context)
              : bound.getPullRequestActivity?.(key, signal, context);
          if (operation === undefined) throw new ForgeError("unavailable");
          return operation;
        };
        return (isObject(params) && Object.hasOwn(params, "pauses") ? restore(params, context.credential, signal).then(run) : run()).then((value) => {
          const result: unknown = structuredClone(value);
          if (containsCredential(result, context.credential) ||
              (method === "pr.get" ? !isSummary(result) || !sameIdentity(result, key)
                : method === "pr.detail" ? !isDetail(result) || !sameIdentity(result.summary, key)
                  : !isActivity(result))) {
            throw new ForgeError("transport");
          }
          return result;
        });
      }
      case "pr.deployments":
      case "pr.workflow_runs":
      case "pr.check_log":
      case "pr.viewed_files":
      case "pr.timeline":
      case "pr.diff":
      case "pr.diff_file_contents": {
        if (driver === undefined) throw new ForgeError("bad_request");
        const readDriver = driver;
        const { key, context } = parseRead(params, method);
        hold(context.credential);
        const run = (): Promise<unknown> => {
          const op = method === "pr.deployments" ? readDriver.getPullRequestDeployments?.(key, signal, context) : method === "pr.viewed_files" ? readDriver.getPullRequestViewedFiles?.(key, signal, context) : method === "pr.workflow_runs" ? readDriver.getPullRequestWorkflowRuns?.(key as WorkflowRunsKey, signal, context) : method === "pr.check_log" ? readDriver.getPullRequestCheckLog?.(key as CheckLogKey, signal, context) : method === "pr.timeline" ? readDriver.getPullRequestTimeline?.(key, signal, context)
            : method === "pr.diff" ? readDriver.getPullRequestDiff?.(key as DiffKey, signal, context)
              : readDriver.getPullRequestDiffFileContents?.(key as ContentsKey, signal, context);
          if (!op) throw new ForgeError("unavailable");
          return op;
        };
        return (isObject(params) && Object.hasOwn(params, "pauses") ? restore(params, context.credential, signal).then(run) : run()).then((value) => {
          const result: unknown = structuredClone(value);
          if (containsCredential(result, context.credential)) throw new ForgeError("transport");
          if (method === "pr.timeline") boundReviewHunks(result);
          if (!(method === "pr.deployments" ? isDeployments(result) : method === "pr.viewed_files" ? isViewedFiles(result) : method === "pr.workflow_runs" ? isWorkflowRuns(result) : method === "pr.check_log" ? isCheckLog(result) : method === "pr.timeline" ? isTimeline(result) : method === "pr.diff" ? isDiff(result) : isContents(result))) throw new ForgeError("transport");
          return result;
        });
      }
      case "credential.gitlab_cli": {
        if (driver === undefined) throw new ForgeError("bad_request");
        const input = parseGitLabCliRequest(params);
        const operation = driver.resolveGitLabCliCredential?.(input, signal);
        if (operation === undefined) throw new ForgeError("unavailable");
        return operation.then((result) => {
          if (!isObject(result) || !hasOnlyKeys(result, ["provider", "origin", "account", "sourceFingerprint"]) ||
              result.provider !== "gitlab" || result.origin !== input.origin || typeof result.account !== "string" ||
              !/^[A-Za-z0-9_][A-Za-z0-9_.-]{0,127}$/.test(result.account) ||
              (input.account !== null && input.account !== result.account) ||
              typeof result.sourceFingerprint !== "string" || !/^glab-cli:[0-9a-f]{64}$/.test(result.sourceFingerprint)) throw new ForgeError("transport");
          return result;
        });
      }
      case "forge.providers": {
        if (driver === undefined) throw new ForgeError("bad_request");
        const statusDriver = driver;
        const context = parseProviderRequest(params);
        hold(context.credential);
        const run = () => {
          const operation = statusDriver.getProviderStatus?.(context, signal);
          if (operation === undefined) throw new ForgeError("unavailable");
          return operation;
        };
        return (isObject(params) && Object.hasOwn(params, "pauses") ? restore(params, context.credential, signal).then(run) : run()).then((value) => {
          const result: unknown = structuredClone(value);
          if (containsCredential(result, context.credential) || !Array.isArray(result) || !result.every(isProviderStatus)) {
            throw new ForgeError("transport");
          }
          return result;
        });
      }
      case "quota.spend": {
        // The admitted credential's own spend; an older helper answers this method bad_request.
        // The host adds the stored pauses to a credential's first request in a helper generation.
        if (driver === undefined || !isObject(params) || !hasOnlyKeys(params, ["credential", "pauses"]) || !Object.hasOwn(params, "credential")) throw new ForgeError("bad_request");
        const credential = parseCredential(params.credential);
        hold(credential);
        const spendDriver = driver;
        const run = () => {
          const operation = spendDriver.spendReport?.(credential, signal);
          if (operation === undefined) throw new ForgeError("unavailable");
          return operation;
        };
        return (Object.hasOwn(params, "pauses") ? restore(params, credential, signal).then(run) : Promise.resolve().then(run)).then((value) => {
          const result = parseSpendReport(structuredClone(value));
          if (containsCredential(result, credential)) throw new ForgeError("transport");
          return result;
        });
      }
      default: throw new ForgeError("bad_request");
    }
  };

  const beginClose = (shutdownId?: number): Promise<void> => {
    if (closing !== undefined) return closing;
    state = "closing";
    options.stopInput?.();
    closing = (async () => {
      let timer: ReturnType<typeof setTimeout> | undefined;
      const deadline = new Promise<"deadline">((resolve) => { timer = setTimeout(() => resolve("deadline"), options.shutdownGraceMs ?? 5_000); });
      // Frames already in the current stdin chunk are observed before taking the snapshot.
      await Promise.resolve();
      while (!ended() && (pending.size > 0 || operations.size > 0)) {
        const outstanding = [
          ...[...pending.values()].map((entry) => entry.done),
          ...[...operations].map((entry) => entry.operationSettled),
        ];
        const outcome = await Promise.race([Promise.all(outstanding).then(() => "done" as const), deadline]);
        if (outcome === "deadline") {
          for (const entry of pending.values()) {
            const alreadyCancelled = entry.abort.signal.aborted;
            entry.abort.abort();
            if (!alreadyCancelled) entry.finish({ id: entry.id, error: errorFrame(isMutationMethod(entry.method) ? "result_unknown" : "transport") });
          }
          if (shutdownId !== undefined) void sendDirect(shutdownId, { id: shutdownId, result: {} });
          void dispose();
          // A blocked write must not hold shutdown beyond this deadline.
          await Promise.resolve();
          if (timer !== undefined) clearTimeout(timer);
          terminate(active === undefined && queue.length === 0 ? 0 : 1);
          return;
        }
      }
      if (!ended()) {
        await Promise.race([dispose(), deadline]);
        if (shutdownId !== undefined) void sendDirect(shutdownId, { id: shutdownId, result: {} });
        const outcome = await Promise.race([flush().then(() => "done" as const), deadline]);
        if (outcome === "deadline") { if (timer !== undefined) clearTimeout(timer); terminate(1); return; }
      }
      if (timer !== undefined) clearTimeout(timer);
      terminate(0);
    })();
    return closing;
  };

  const handleLine = (raw: string): void => {
    if (state === "ended") return;
    if (Buffer.byteLength(raw, "utf8") > MAX_FRAME_LENGTH) { options.diagnostic("Dropping oversized frame"); return; }
    const line = raw.endsWith("\r") ? raw.slice(0, -1) : raw;
    if (line.trim() === "") return;
    let frame: unknown;
    try { frame = JSON.parse(line); }
    catch { options.diagnostic("Dropping malformed JSON frame"); return; }
    if (!isObject(frame) || !isId(frame.id)) { options.diagnostic("Dropping frame without safe numeric id"); return; }
    const id = frame.id;
    if (pending.has(id) || late.has(id) || direct.has(id)) { void sendDirect(id, { id, error: errorFrame("bad_request") }); return; }
    if (state === "closing" || !hasOnlyKeys(frame, ["id", "method", "params"]) || typeof frame.method !== "string") {
      void sendDirect(id, { id, error: errorFrame("bad_request") });
      return;
    }
    if (frame.method === "shutdown") {
      if (frame.params !== undefined && (!isObject(frame.params) || !hasOnlyKeys(frame.params, []))) {
        void sendDirect(id, { id, error: errorFrame("bad_request") });
      } else void beginClose(id);
      return;
    }
    if (frame.method === "cancel") {
      if (!isObject(frame.params) || !hasOnlyKeys(frame.params, ["targetId"]) || !isId(frame.params.targetId) || frame.params.targetId === id) {
        void sendDirect(id, { id, error: errorFrame("bad_request") });
        return;
      }
      const target = pending.get(frame.params.targetId);
if (target !== undefined && (["issue.get", "issue.comments", "issue.search", "pr.get", "pr.detail", "pr.activity", "pr.list", "pr.search", "pr.timeline", "pr.check_log", "pr.workflow_runs", "pr.deployments", "pr.viewed_files", "pr.diff", "pr.diff_file_contents", "forge.providers", "credential.gitlab_cli", "pr.checkout_info", "repository.parent"].includes(target.method) || isWriteMethod(target.method)) && !target.settled) {
        // One waiting acknowledgement per target keeps reservations bounded by the
        // admission limit; a repeated cancel is refused instead of queued.
        if (target.cancelAcked) { void sendDirect(id, { id, error: errorFrame("busy") }); return; }
        target.cancelAcked = true;
        if (!target.operationDone) late.add(target.id);
        // Reserve the cancel ID while cleanup runs; send both responses only after
        // the underlying operation has completed and the target response flushed.
        direct.set(id, 1);
        void target.done.then(() => { direct.delete(id); return sendDirect(id, { id, result: {} }); });
        target.abort.abort();
        return;
      }
      void sendDirect(id, { id, result: {} });
      return;
    }
    const occupied = new Set([...pending.keys(), ...late]);
    if (occupied.size >= MAX_PENDING) { void sendDirect(id, { id, error: errorFrame("busy") }); return; }
    start(id, frame.method, frame.params, (signal, hold) => dispatch(frame.method as string, frame.params, signal, hold));
  };

  return { handleLine, close: () => state === "ended" ? Promise.resolve() : beginClose() };
}
