import { capabilityMetadata } from "./provider-writes.ts";
import { prReaders } from "./pr-reads.ts";
import { createHash } from "node:crypto";
import { mkdir, mkdtemp, realpath, rm } from "node:fs/promises";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import * as Effect from "effect/Effect";
import { VcsProcessSpawnError } from "../../../../packages/v1/contracts/src/vcs.ts";
import { driver } from "../../../../packages/v1/source-control-gitlab/src/server/driver.ts";
import { GitLabBoundExecution } from "../../../../packages/v1/source-control-gitlab/src/server/GitLabCli.ts";
import * as SourceControlHost from "../../../../packages/v1/source-control-core/src/server/SourceControlHost.ts";
import type { ProviderChangeRequestSummary, ProviderChangeRequestDetail, PullRequestProviderError } from "../../../../packages/v1/source-control-core/src/server/PullRequestProvider.ts";
import { normalizeDestination } from "../host/index.ts";
import { ForgeError, reserveGitLabCliTokenRead, type CredentialSnapshot, type ErrorCode, type GitLabCliIdentity, type PullRequestKey } from "../protocol.ts";
import { toDetail, toSummary } from "./mapping.ts";
import { requestCredential, type ProviderRuntime } from "./runtime.ts";
import type { ProviderAdapter } from "./types.ts";
import { failClosedPermissions, isAdmittedGitLabReviewMutation, isMutationMethod, pullRequestHoldReason } from "../pr-writes.ts";
import { gitLabDirectAction, gitLabDirectRequest } from "./gitlab-direct.ts";
import { binaryFingerprint, credentialFreeEnvironment, probeGitLabRedirects, resolveGitLabBinary, type GitLabBinary } from "./gitlabRedirectProbe.ts";
import { pagedPath, readSplitPage } from "./gitlab-paging.ts";

const RAW_LIMIT = 8_000_000;
const CLI_PREFIX = "glab-cli:";
const scrub = { GITLAB_TOKEN: "", GITLAB_ACCESS_TOKEN: "", OAUTH_TOKEN: "", GLAB_TOKEN: "" };
const safeSpawnFailure = () => new VcsProcessSpawnError({ operation: "source-control", command: "process", cwd: "", argumentCount: 0, cause: new Error("GitLab request refused") });
const sha = (value: string) => createHash("sha256").update(value).digest("hex");
const cliFingerprint = (binary: GitLabBinary, host: string, token: string) => CLI_PREFIX +
  sha(JSON.stringify([binary.path, binary.version, binary.fingerprint, host, token]));

async function cliToken(port: SourceControlHost.SourceControlHost["Service"]["process"], binary: GitLabBinary, host: string, cwd: string, signal?: AbortSignal, fence: Record<string, string> = {}): Promise<string> {
  try {
    const read = reserveGitLabCliTokenRead(host);
    try {
      const result = await Effect.runPromise(port.run({ operation: "glab auth token", command: binary.path,
        args: ["auth", "token", "--hostname", host], cwd, env: { ...credentialFreeEnvironment(true), ...scrub, ...fence, GITLAB_HOST: host },
        timeoutMs: 5_000, maxOutputBytes: 16_384, outputMode: "error" }), { signal });
      const token = result.stdout.replace(/\r?\n$/, "");
      if (!token || /[\s\x00-\x1f\x7f]/u.test(token) || result.stdoutInvalidUtf8) throw new Error();
      read.remember(token);
      return token;
    } finally { read.release(); }
  } catch { throw new ForgeError("unavailable"); }
}

/** Wire this to the host's CLI-credential reader. The fingerprint names the actual token and
 * selected binary; each dispatched child re-reads it immediately before launch. */
export async function readGitLabCliCredential(input: {
  readonly runtime: ProviderRuntime; readonly binary: GitLabBinary; readonly origin: string; readonly account: string | null;
  readonly cwd: string; readonly signal?: AbortSignal;
  /** Extra environment for every glab child (the git discovery fence of a folder-free read). */
  readonly fence?: Record<string, string>;
}): Promise<CredentialSnapshot> {
  const host = normalizeDestination(input.origin);
  if (!host || !normalizedSecureOrigin(input.origin) || await binaryFingerprint(input.binary.path).catch(() => "") !== input.binary.fingerprint) throw new ForgeError("unavailable");
  // An account label is not evidence of which token glab returned. Prove the selected binary's
  // redirect behavior, then ask the admitted host who this exact token belongs to.
  const proof = await probeGitLabRedirects(input.binary, input.signal);
  if (!proof.passed) throw new ForgeError("unavailable");
  const port = await input.runtime.build(Effect.map(SourceControlHost.SourceControlHost, (host) => host.process));
  const fence = input.fence ?? {};
  const value = await cliToken(port, input.binary, host, input.cwd, input.signal, fence);
  let directory: string | undefined;
  try {
    const scratch = join(homedir(), ".cache", "goat2", "scratch", "forge");
    await mkdir(scratch, { recursive: true });
    directory = await mkdtemp(join(scratch, "glab-identity-"));
    if (await binaryFingerprint(input.binary.path) !== input.binary.fingerprint ||
        await cliToken(port, input.binary, host, input.cwd, input.signal, fence) !== value) throw new Error();
    const outcome = await Effect.runPromise(Effect.result(port.run({ operation: "glab account", command: input.binary.path,
      args: ["api", "user", "--hostname", host], cwd: input.cwd,
      env: { ...credentialFreeEnvironment(), ...fence, HOME: directory, USERPROFILE: directory, XDG_CONFIG_HOME: directory,
        GLAB_CONFIG_DIR: directory, GITLAB_CONFIG_DIR: directory, GITLAB_API_HOST: "", GITLAB_HOST: host, GITLAB_TOKEN: value },
      timeoutMs: 5_000, maxOutputBytes: 64_000, outputMode: "error",
    })), { signal: input.signal });
    if (outcome._tag === "Failure") {
      if (outcome.failure._tag === "VcsProcessExitError" && outcome.failure.failureKind === "rate-limited") throw new ForgeError("rate_limited");
      throw new Error();
    }
    const account = JSON.parse(outcome.success.stdout)?.username;
    if (typeof account !== "string" || !/^[A-Za-z0-9_][A-Za-z0-9_.-]{0,127}$/u.test(account) || account.includes(value) ||
        (input.account !== null && input.account !== account) || await binaryFingerprint(input.binary.path) !== input.binary.fingerprint) {
      throw new Error();
    }
    const snapshot = { provider: "gitlab", origin: input.origin, account,
      sourceFingerprint: cliFingerprint(input.binary, host, value) };
    Object.defineProperty(snapshot, "value", { value, enumerable: false });
    return Object.freeze(snapshot) as CredentialSnapshot;
  } catch (error) {
    if (error instanceof ForgeError && error.code === "rate_limited") throw error;
    throw new ForgeError("unavailable");
  } finally { if (directory) await rm(directory, { recursive: true, force: true }); }

}

function normalizedSecureOrigin(value: string): boolean {
  try { const url = new URL(value); return url.protocol === "https:" && url.origin === value && !url.username && !url.password; }
  catch { return false; }
}
function containsCredential(value: unknown, credential: string): boolean {
  if (typeof value === "string") return value.includes(credential);
  if (Array.isArray(value)) return value.some((item) => containsCredential(item, credential));
  if (value && typeof value === "object") return Object.values(value).some((item) => containsCredential(item, credential));
  return false;
}
function matchesPullRequestUrl(value: string, key: PullRequestKey, origin: string): boolean {
  try {
    const url = new URL(value);
    return url.origin === origin && !url.username && !url.password && !url.search && !url.hash &&
      decodeURIComponent(url.pathname).replace(/\/$/u, "") === `/${key.repository}/-/merge_requests/${key.number}`;
  } catch { return false; }
}
function repository(value: string): boolean {
  return value === value.trim() && value.split("/").length >= 2 &&
    value.split("/").every((part) => /^[A-Za-z0-9_][A-Za-z0-9_.-]*$/u.test(part) && part !== "." && part !== "..");
}
/** A folder-free read sends only literal API paths: no glab placeholder (`:id`, `:fullpath`,
 * `:branch`), which glab would fill from whatever repository its folder belongs to. */
function literalApiPath(args: readonly string[]): boolean {
  return args[0] === "api" && /^[A-Za-z0-9%._/?=&,+~-]+$/u.test(args[1] ?? "");
}
function remoteDestination(raw: string): { host: string; repository: string } | null {
  try {
    let host: string, path: string;
    if (/^(?:https?|ssh):\/\//i.test(raw)) {
      const url = new URL(raw);
      if (url.password || (url.protocol !== "ssh:" && url.username) || url.search || url.hash) return null;
      host = url.host.toLowerCase(); path = decodeURIComponent(url.pathname).replace(/^\/+/, "");
    } else {
      const match = /^(?:[^@/:]+@)?([^/:]+):(.+)$/u.exec(raw);
      if (!match) return null;
      const hostPart = match[1];
      const pathPart = match[2];
      if (hostPart === undefined || pathPart === undefined) return null;
      host = hostPart.toLowerCase(); path = pathPart;
    }
    path = path.replace(/\.git$/u, "").replace(/\/+$/u, "");
    return repository(path) && normalizeDestination(host) === host ? { host, repository: path } : null;
  } catch { return null; }
}
function validCommand(args: readonly string[], stdin: string | undefined, key: PullRequestKey, host: string,
  write?: { method: import("../pr-writes.ts").WriteMethod; input: Record<string, unknown> }): boolean {
  if (write?.method === "pr.run_action" && args[0] === "mr") {
    const expected: Record<string, string> = { merge: "merge", "enable-auto-merge": "merge", ready: "update", draft: "update", close: "close", reopen: "reopen", "update-branch": "rebase" };
    return args[2] === String(key.number) && args[3] === "--repo" && args[4] === key.repository &&
      typeof write.input.action === "string" && expected[write.input.action] === args[1] && stdin === undefined;
  }
  if (args[0] !== "api" || !args[1] || args[1].startsWith("-") || args[1].includes("://") || args[1].startsWith("/")) return false;
  const path = args[1].split("?")[0] ?? "";
  if (path === "graphql") {
    if (args.slice(2).join("\0") !== ["--method", "POST", "--input", "-", "--header", "Content-Type: application/json"].join("\0") || !stdin) return false;
    try {
      const body = JSON.parse(stdin);
      if (!body || typeof body !== "object" || typeof body.query !== "string") return false;
      if (/\bmutation\b/u.test(body.query)) {
        if (write?.method !== "pr.submit_review" || write.input.verdict !== "request-changes" || !isAdmittedGitLabReviewMutation(body.query, body.variables, key)) return false;
      } else if (body.variables?.fullPath !== key.repository) return false;
    } catch { return false; }
  } else {
    const isMutation = args[2] === "--method" && ["POST", "PUT", "DELETE"].includes(args[3] ?? "");
    if (isMutation) {
      const prefix = `projects/${encodeURIComponent(key.repository)}/merge_requests/${key.number}`;
      const suffix = path.startsWith(prefix) ? path.slice(prefix.length) : null;
      const verb = args[3];
      const allowed = write && suffix !== null && (
        (write.method === "pr.update" && verb === "PUT" && suffix === "") ||
        (write.method === "pr.set_labels" && verb === "PUT" && suffix === "") ||
        (write.method === "pr.request_reviewers" && verb === "PUT" && suffix === "") ||
        (write.method === "pr.comment" && verb === "POST" && suffix === "/notes") ||
        (write.method === "pr.update_comment" && verb === "PUT" && suffix === `/notes/${encodeURIComponent(String(write.input.commentId))}`) ||
        (write.method === "pr.reply_thread" && verb === "POST" && suffix === `/discussions/${encodeURIComponent(String(write.input.threadId))}/notes`) ||
        (write.method === "pr.set_thread_resolution" && verb === "PUT" && suffix === `/discussions/${encodeURIComponent(String(write.input.threadId))}`) ||
        (write.method === "pr.submit_review" && verb === "POST" && ["/notes", "/discussions", "/approve", "/request_changes"].includes(suffix)) ||
        (write.method === "pr.set_reaction" && ["POST", "DELETE"].includes(verb ?? "") && /^\/(?:notes\/[^/]+\/)?award_emoji(?:\/[0-9]+)?$/u.test(suffix)) ||
        (write.method === "pr.run_action" && write.input.action === "disable-auto-merge" && verb === "POST" && suffix === "/cancel_merge_when_pipeline_succeeds")
      );
      const project = `projects/${encodeURIComponent(key.repository)}`;
      const revert = write?.method === "pr.run_action" && write.input.action === "revert" &&
        ((verb === "POST" && (path === `${project}/repository/branches` || path === `${project}/merge_requests` || new RegExp(`^${project}/repository/commits/[0-9a-fA-F]{40,64}/revert$`, "u").test(path))) ||
         (verb === "DELETE" && new RegExp(`^${project}/repository/branches/revert-[0-9a-fA-F]{8}$`, "u").test(path)));
      if ((!allowed && !revert) || path.includes("..") || !/^[A-Za-z0-9%._/-]+$/u.test(path)) return false;
      const tail = args.slice(4).join("\0");
      if (stdin === undefined ? tail !== "" : tail !== ["--input", "-", "--header", "Content-Type: application/json"].join("\0")) return false;
    } else if (args.length !== 2 || stdin !== undefined) return false;
    const prefix = `projects/${encodeURIComponent(key.repository)}`;
    if (!(path === prefix || path.startsWith(`${prefix}/`) || (["pr.set_reaction", "pr.submit_review"].includes(write?.method ?? "") && path === "user"))) return false;
  }
  for (let i = 0; i < args.length; i++) {
    if (args[i] === "--hostname" && normalizeDestination(args[++i] ?? "") !== host) return false;
    const arg = args[i];
    if (arg?.startsWith("--hostname=") && normalizeDestination(arg.slice(11)) !== host) return false;
  }
  return true;
}

export interface GitLabAdapterOptions {
  readonly executable?: string;
  readonly signal?: AbortSignal;
  /** The host's credential context folder (its data folder). A read whose folder is exactly this
   * one names its merge request by URL alone: it is bound to that URL's host and project and never
   * looks for a checkout. Every other folder must be a checkout whose remotes match. */
  readonly credentialContext?: string;
}

/** The real pinned driver is built once; every operation installs its own bound dispatcher. */
export async function makeGitLabAdapter(runtime: ProviderRuntime, options: GitLabAdapterOptions = {}): Promise<ProviderAdapter & {
  resolveGitLabCliCredential(input: { cwd: string; origin: string; account: string | null }, signal: AbortSignal): Promise<GitLabCliIdentity>;
}> {
  if (options.signal?.aborted) throw new ForgeError("unavailable");
  // Construction belongs to the generation, not the first request waiting for it.
  // Runtime disposal also aborts a directly constructed adapter's probe.
  const lifetime = new AbortController();
  await runtime.build(Effect.addFinalizer(() => Effect.sync(() => { lifetime.abort(); })));
  const signal = options.signal ? AbortSignal.any([options.signal, lifetime.signal]) : lifetime.signal;
  if (signal.aborted) throw new ForgeError("unavailable");
  const binary = await resolveGitLabBinary(options.executable, signal);
  if (signal.aborted) throw new ForgeError("unavailable");
  const proof = binary ? await probeGitLabRedirects(binary, signal) : null;
  if (signal.aborted) throw new ForgeError("unavailable");
  // Credentialed commands get a private, empty glab configuration. User configuration may
  // redirect an otherwise correct --hostname through a different API host.
  let isolatedDirectory: string | undefined;
  try {
    const scratch = join(homedir(), ".cache", "goat2", "scratch", "forge");
    await mkdir(scratch, { recursive: true });
    isolatedDirectory = await mkdtemp(join(scratch, "glab-config-"));
    const directory = isolatedDirectory;
    await runtime.build(Effect.addFinalizer(() => Effect.promise(() => rm(directory, { recursive: true, force: true }))));
  } catch { isolatedDirectory = undefined; }
  const isolated = isolatedDirectory ? {
    HOME: isolatedDirectory, USERPROFILE: isolatedDirectory, XDG_CONFIG_HOME: isolatedDirectory,
    GLAB_CONFIG_DIR: isolatedDirectory, GITLAB_CONFIG_DIR: isolatedDirectory, GITLAB_API_HOST: "",
    HTTP_PROXY: "", HTTPS_PROXY: "", ALL_PROXY: "", http_proxy: "", https_proxy: "", all_proxy: "",
  } : {};
  // Folder-free reads run glab in a private empty folder whose parent is a git ceiling, so neither
  // glab nor git can find a repository (or a repository's glab configuration) around it.
  // The folder is resolved to its physical path: the scratch root may sit behind a symlink, and
  // the child's working directory and the ceiling must name the same path.
  let privateDirectory: string | undefined;
  if (options.credentialContext !== undefined) {
    try {
      const scratch = join(homedir(), ".cache", "goat2", "scratch", "forge");
      await mkdir(scratch, { recursive: true });
      const directory = await mkdtemp(join(scratch, "glab-cwd-"));
      await runtime.build(Effect.addFinalizer(() => Effect.promise(() => rm(directory, { recursive: true, force: true }))));
      privateDirectory = await realpath(directory);
    } catch { privateDirectory = undefined; }
  }
  const fence: Record<string, string> = privateDirectory ? { GIT_CEILING_DIRECTORIES: dirname(privateDirectory) } : {};
  /** Whether a request comes from the host's credential context folder (no checkout). */
  const folderFree = (cwd: string | undefined) => options.credentialContext !== undefined && cwd === options.credentialContext;
  /** Where glab runs for a request folder, and with which extra environment. */
  const placement = (cwd: string): { cwd: string; fence: Record<string, string> } => {
    if (!folderFree(cwd)) return { cwd, fence: {} };
    if (!privateDirectory) throw new ForgeError("unavailable");
    return { cwd: privateDirectory, fence };
  };
  const instance = await runtime.build(driver.make);
  const hostProcess = await runtime.build(Effect.map(SourceControlHost.SourceControlHost, (host) => host.process));
  const installed = binary !== null;
  const enabled = proof?.passed === true && isolatedDirectory !== undefined;

  const materialize = async (snapshot: CredentialSnapshot, cwd: string, signal: AbortSignal, extra: Record<string, string> = {}): Promise<CredentialSnapshot> => {
    if (snapshot.source !== "glab-cli") return snapshot;
    const host = normalizeDestination(snapshot.origin);
    if (!enabled || !binary || !host || snapshot.provider !== "gitlab" || !snapshot.account ||
        !normalizedSecureOrigin(snapshot.origin) || await binaryFingerprint(binary.path).catch(() => "") !== binary.fingerprint) throw new ForgeError("unavailable");
    const value = await cliToken(hostProcess, binary, host, cwd, signal, extra);
    if (cliFingerprint(binary, host, value) !== snapshot.sourceFingerprint) throw new ForgeError("unavailable");
    const local = { ...snapshot };
    Object.defineProperty(local, "value", { value, enumerable: false });
    return Object.freeze(local) as CredentialSnapshot;
  };

  const call = async (key: PullRequestKey, admitted: CredentialSnapshot, signal: AbortSignal, detail: boolean,
    write?: { method: import("../pr-writes.ts").WriteMethod; input: Record<string, unknown> }, raw?: Effect.Effect<unknown, PullRequestProviderError>) => {
    if (!enabled || !binary || !instance.pullRequests) throw new ForgeError("unavailable");
    // A folder-free read is a read: writes and capability checks keep needing a checkout.
    const unbound = folderFree(key.cwd);
    if (unbound && write) throw new ForgeError("unavailable");
    const place = placement(key.cwd);
    const credential = await materialize(admitted, place.cwd, signal, place.fence);
    const host = normalizeDestination(key.host);
    if (!host || normalizeDestination(credential.origin) !== host || credential.provider !== "gitlab" ||
        !credential.value || !repository(key.repository) || !Number.isSafeInteger(key.number) || key.number < 1) throw new ForgeError("bad_request");
    // An isolated glab configuration defaults to HTTPS; never silently change an admitted HTTP origin.
    if (!normalizedSecureOrigin(credential.origin)) throw new ForgeError("unavailable");
    let fault: ErrorCode | undefined;
    let viewerCanMerge = false;
    const refuse = (code: ErrorCode) => { fault ??= code; return Effect.fail(safeSpawnFailure()); };
    const binding = GitLabBoundExecution.of({
      run: (input, processInput) => Effect.gen(function* () {
        if (input.cwd !== key.cwd || normalizeDestination(input.host ?? "") !== host ||
            (input.callerNamedHost !== undefined && normalizeDestination(input.callerNamedHost) !== host)) return yield* refuse("bad_request");
        const pipeline = input.args.length === 2 && input.args[0] === "api" && input.stdin === undefined
          ? /^projects\/([1-9][0-9]*)\/pipelines\/([1-9][0-9]*)\/bridges(?:\?[^#]*)?$/u.exec(input.args[1] ?? "") : null;
        if (!pipeline && !validCommand(input.args, input.stdin, key, host, write)) return yield* refuse("unavailable");
        if (unbound) {
          // Bound to the URL's host and project by validCommand and --hostname; no folder is read.
          if (!literalApiPath(input.args)) return yield* refuse("unavailable");
        } else {
          const remotes = yield* hostProcess.run({ operation: "git remotes", command: "git", args: ["remote", "-v"],
            cwd: key.cwd, env: credentialFreeEnvironment(), timeoutMs: 5_000, maxOutputBytes: 64_000, outputMode: "error" }).pipe(
            Effect.catch(() => refuse("unavailable")),
          );
          const fetches = remotes.stdout.split(/\r?\n/u).filter((line) => /\s\(fetch\)$/u.test(line));
          if (fetches.length === 0 || fetches.some((line) => {
            const match = /^([^\s]+)\s+(.+)\s+\(fetch\)$/u.exec(line);
            const remote = match?.[2];
            const destination = remote !== undefined ? remoteDestination(remote) : null;
            return !destination || destination.host !== host || destination.repository !== key.repository;
          })) return yield* refuse("bad_request");
        }
        // Re-proves the binary and re-reads a glab-cli token immediately before each glab child.
        const preLaunch = Effect.gen(function* () {
          const validBinary = yield* Effect.tryPromise({ try: async () => await binaryFingerprint(binary.path) === binary.fingerprint, catch: () => safeSpawnFailure() }).pipe(
            Effect.catch(() => Effect.succeed(false)),
          );
          if (!validBinary) return yield* refuse("unavailable");
          if (credential.sourceFingerprint.startsWith(CLI_PREFIX)) {
            const current = yield* Effect.tryPromise({ try: () => cliToken(hostProcess, binary, host, place.cwd, signal, place.fence), catch: () => safeSpawnFailure() }).pipe(
              Effect.catch(() => refuse("unavailable")),
            );
            if (cliFingerprint(binary, host, current) !== credential.sourceFingerprint || current !== credential.value) return yield* refuse("unavailable");
          }
        });
        yield* preLaunch;
        // Override v1's default-host scrubbing only after the admitted destination is proven.
        const env = { ...credentialFreeEnvironment(), ...processInput.env, ...scrub, ...isolated, ...place.fence, GITLAB_HOST: host, GITLAB_TOKEN: credential.value };
        if (pipeline) {
          // v1 can get a numeric project ID from a pipeline response. Resolve the admitted
          // repository itself first; never trust an ID from the merge-request response alone.
          const project = yield* hostProcess.run({ operation: "glab project identity", command: binary.path,
            args: ["api", `projects/${encodeURIComponent(key.repository)}`, "--hostname", host], cwd: place.cwd,
            env, timeoutMs: 5_000, maxOutputBytes: 64_000, outputMode: "error" }).pipe(
              Effect.catch(() => refuse("unavailable")),
            );
          let projectId: unknown;
          try { projectId = JSON.parse(project.stdout)?.id; } catch { return yield* refuse("unavailable"); }
          if (!Number.isSafeInteger(projectId) || String(projectId) !== pipeline[1]) return yield* refuse("unavailable");
          const stillValid = yield* Effect.tryPromise({ try: async () => await binaryFingerprint(binary.path) === binary.fingerprint, catch: () => safeSpawnFailure() }).pipe(
            Effect.catch(() => Effect.succeed(false)),
          );
          if (!stillValid) return yield* refuse("unavailable");
          if (credential.sourceFingerprint.startsWith(CLI_PREFIX)) {
            const current = yield* Effect.tryPromise({ try: () => cliToken(hostProcess, binary, host, place.cwd, signal, place.fence), catch: () => safeSpawnFailure() }).pipe(
              Effect.catch(() => refuse("unavailable")),
            );
            if (cliFingerprint(binary, host, current) !== credential.sourceFingerprint || current !== credential.value) return yield* refuse("unavailable");
          }
        }
        // glab's activation probe covers reads only. Translate every admitted mutation to the
        // direct no-redirect transport; never hand a write to the unproven CLI.
        if (write && isMutationMethod(write.method)) {
          const method = input.args[2] === "--method" ? input.args[3] : "GET";
          const targetPath = input.args[1];
          if (!targetPath) return yield* refuse("bad_request");
          if (input.args[0] !== "mr" && !["GET", "POST", "PUT", "DELETE"].includes(method ?? "")) return yield* refuse("bad_request");
          const output = yield* Effect.tryPromise({
            try: (requestSignal) => input.args[0] === "mr"
              ? gitLabDirectAction(credential.origin, key, input.args, credential.value, AbortSignal.any([signal, requestSignal]))
              : gitLabDirectRequest(credential.origin, targetPath, method as "GET" | "POST" | "PUT" | "DELETE", input.stdin, credential.value, AbortSignal.any([signal, requestSignal])),
            catch: () => safeSpawnFailure(),
          });
          return { exitCode: 0 as SourceControlHost.SourceControlProcessOutput["exitCode"], stdout: output, stderr: "", stdoutTruncated: false, stderrTruncated: false, stdoutInvalidUtf8: false, stderrInvalidUtf8: false };
        }
        const cap = Math.min(processInput.maxOutputBytes ?? RAW_LIMIT, RAW_LIMIT);
        const launch = (args: readonly string[], maxOutputBytes: number, timeoutMs = processInput.timeoutMs) => hostProcess.run({ ...processInput, cwd: place.cwd, command: binary.path,
          args: [...args, "--hostname", host], env, maxOutputBytes, outputMode: "error", ...(timeoutMs === undefined ? {} : { timeoutMs }) });
        const overflow = (error: { readonly _tag: string; readonly stream?: unknown }) => error._tag === "VcsProcessOutputLimitError" && error.stream === "stdout";
        // A list page only a smaller page size can carry is read again as aligned sub-pages (P3G-PAGING).
        // A read v1 itself capped below RAW_LIMIT keeps v1's limit.
        const paged = cap === RAW_LIMIT && !pipeline ? pagedPath(input.args, input.stdin) : null;
        // Each sub-page child's timeout is cut to what is left of one budget of twice the original read's
        // timeout, measured right before it launches; once the budget is spent no further child starts.
        const pagingDeadline = Date.now() + 2 * (processInput.timeoutMs ?? 30_000);
        const subPage = (path: string) => Effect.gen(function* () {
          const args = ["api", path];
          if (!validCommand(args, undefined, key, host, write) || (unbound && !literalApiPath(args))) return yield* refuse("unavailable");
          yield* preLaunch;
          const remaining = pagingDeadline - Date.now();
          if (remaining <= 0) return yield* refuse("transport");
          const result = yield* launch(args, RAW_LIMIT, Math.min(processInput.timeoutMs ?? 30_000, remaining)).pipe(
            Effect.catchIf(overflow, () => Effect.succeed(null)),
          );
          if (result === null) return null;
          // A joined page has no way to carry v1's invalid-UTF-8 flag, so such a sub-page is refused.
          if (result.stdoutInvalidUtf8) return yield* refuse("transport");
          return result.stdout;
        });
        const output = yield* launch(input.args, cap).pipe(Effect.catchIf(overflow, (error) => paged === null ? Effect.fail(error)
          : readSplitPage(paged, subPage).pipe(Effect.flatMap((split) => split.kind === "ok"
            ? Effect.succeed({ exitCode: 0 as SourceControlHost.SourceControlProcessOutput["exitCode"], stdout: split.stdout, stderr: "", stdoutTruncated: false, stderrTruncated: false, stdoutInvalidUtf8: false, stderrInvalidUtf8: false })
            : split.kind === "too_large" ? Effect.fail(error) : refuse("transport")))),
        Effect.tapError((error) => {
          if (error._tag === "VcsProcessOutputLimitError" && error.stream === "stdout") fault = "payload_too_large";
          return Effect.void;
        }));
        const detailPath = `projects/${encodeURIComponent(key.repository)}/merge_requests/${key.number}`;
        if (write?.method === "pr.capabilities" && input.args[0] === "api" && input.args[1]?.split("?")[0] === detailPath) {
          try { viewerCanMerge = JSON.parse(output.stdout)?.user?.can_merge === true; } catch { viewerCanMerge = false; }
        }
        return output;
      }),
    });
    const params = { cwd: key.cwd, host, repository: key.repository, number: key.number };
    if (!raw && !write && !detail && !instance.pullRequests.getChangeRequestSummary) throw new ForgeError("unavailable");
    const provider = instance.pullRequests;
    const args = { ...params, ...write?.input };
    let operation: Effect.Effect<unknown, PullRequestProviderError>;
    if (raw) operation = raw;
    else if (!write) {
      if (detail) operation = provider.getChangeRequest(params);
      else {
        const summary = provider.getChangeRequestSummary;
        if (!summary) throw new ForgeError("unavailable");
        operation = summary(params);
      }
    }
    else switch (write.method) {
      case "issue.capabilities": case "issue.candidates": case "issue.create": case "issue.comment": case "issue.update": case "issue.state": throw new ForgeError("unavailable");
      case "pr.watch_fingerprints": throw new ForgeError("unavailable");
      case "pr.assignee_candidates":
      case "pr.set_assignees": throw new ForgeError("unavailable");
      case "pr.milestone_candidates":
      case "pr.set_milestone": throw new ForgeError("unavailable");
      case "pr.capabilities": operation = Effect.all({ viewer: provider.getViewerPermissions({ ...params, includeUpdateBranch: true }), detail: provider.getChangeRequest(params), identity: provider.getRoutingIdentity ? provider.getRoutingIdentity(params) : Effect.succeed(undefined) }); break;
      case "pr.routing_identity": if (!provider.getRoutingIdentity) throw new ForgeError("unavailable"); operation = provider.getRoutingIdentity(params); break;
      case "pr.merge_hold": operation = provider.getChangeRequest(params); break;
      case "pr.run_action": operation = provider.runAction(args as Parameters<typeof provider.runAction>[0]); break;
      case "pr.update": if (!provider.updateChangeRequest) throw new ForgeError("unavailable"); operation = provider.updateChangeRequest(args as Parameters<NonNullable<typeof provider.updateChangeRequest>>[0]); break;
      case "pr.comment": operation = provider.comment(args as Parameters<typeof provider.comment>[0]); break;
      case "pr.update_comment": if (!provider.updateComment) throw new ForgeError("unavailable"); operation = provider.updateComment(args as Parameters<NonNullable<typeof provider.updateComment>>[0]); break;
      case "pr.submit_review": operation = provider.submitReview(args as Parameters<typeof provider.submitReview>[0]); break;
      case "pr.reply_thread": operation = provider.replyToThread(args as Parameters<typeof provider.replyToThread>[0]); break;
      case "pr.set_thread_resolution": operation = provider.setThreadResolution(args as Parameters<typeof provider.setThreadResolution>[0]); break;
      case "pr.set_reaction": operation = provider.setReaction(args as Parameters<typeof provider.setReaction>[0]); break;
      case "pr.set_file_viewed": throw new ForgeError("unavailable");
      case "pr.reviewer_candidates": operation = provider.listReviewerCandidates(args as Parameters<typeof provider.listReviewerCandidates>[0]); break;
      case "pr.request_reviewers": operation = provider.setReviewerRequest(args as Parameters<typeof provider.setReviewerRequest>[0]); break;
      case "pr.label_candidates": if (!provider.listLabelCandidates) throw new ForgeError("unavailable"); operation = provider.listLabelCandidates(args as Parameters<NonNullable<typeof provider.listLabelCandidates>>[0]); break;
      case "pr.base_candidates": throw new ForgeError("unavailable");
      case "pr.set_labels": if (!provider.setLabels) throw new ForgeError("unavailable"); operation = provider.setLabels(args as Parameters<NonNullable<typeof provider.setLabels>>[0]); break;
    }
    try {
      const result = await runtime.run(Effect.result(Effect.provideService(operation, GitLabBoundExecution, binding)),
        { signal, credential: requestCredential(credential) });
      if (fault) throw new ForgeError(fault);
      if (result._tag === "Failure") {
        const reason = result.failure.reason;
        if (reason === "rate-limited") throw new ForgeError("rate_limited", result.failure.retryAt);
        throw new ForgeError(reason === "not-found" ? "not_found" : reason === "missing-tool" || reason === "unauthenticated" ? "unavailable" : "transport");
      }
      if (raw) { if (containsCredential(result.success, credential.value)) throw new ForgeError("transport"); return result.success; }
      if (write) {
        if (write.method === "pr.capabilities") {
          const { viewer, detail, identity } = result.success as { viewer: Parameters<typeof failClosedPermissions>[0]; detail: ProviderChangeRequestDetail; identity?: { accountId: string } };
          if (!matchesPullRequestUrl(detail.url, key, credential.origin)) throw new ForgeError("transport");
          const privileged = new Set(["merge", "update-branch", "enable-auto-merge", "disable-auto-merge", "revert"]);
          return { capabilities: provider.capabilities, viewerPermissions: failClosedPermissions({ ...viewer,
            actions: viewer.actions.filter((action) => viewerCanMerge || !privileged.has(action)),
            ...(!viewerCanMerge ? { updateMethods: [] } : {}) }), ...capabilityMetadata(detail, identity) };
        }
        if (write.method === "pr.merge_hold") {
          const detail = result.success as ProviderChangeRequestDetail;
          if (!matchesPullRequestUrl(detail.url, key, credential.origin)) throw new ForgeError("transport");
          return { reason: await pullRequestHoldReason(detail) };
        }
        if (write.method === "pr.run_action") {
          if (result.success === undefined) return {};
          const summary = result.success as ProviderChangeRequestSummary;
          if (!matchesPullRequestUrl(summary.url, key, credential.origin)) throw new ForgeError("transport");
          return { summary: toSummary(key, summary, new Date().toISOString()) };
        }
        return result.success ?? {};
      }
      const success = result.success as ProviderChangeRequestDetail;
      if (!matchesPullRequestUrl(success.url, key, credential.origin)) throw new ForgeError("transport");
      const mapped = detail ? toDetail(key, success, new Date().toISOString())
        : toSummary(key, success, new Date().toISOString());
      if (containsCredential(mapped, credential.value)) throw new ForgeError("transport");
      return mapped;
    } catch (error) {
      if (fault) throw new ForgeError(fault);
      if (error instanceof ForgeError) throw error;
      throw new ForgeError(signal.aborted ? "cancelled" : "transport");
    }
  };
  const reads = instance.pullRequests && prReaders(instance.pullRequests, async (effect, key, credential, signal) =>
    await call(key, credential, signal, false, undefined, effect) as never);
  return {
    kind: "gitlab",
    ...(reads ? {
      getCheckoutInfo: reads.checkout,
      getPullRequestTimeline: reads.timeline as NonNullable<ProviderAdapter["getPullRequestTimeline"]>,
      getPullRequestDiff: reads.diff as NonNullable<ProviderAdapter["getPullRequestDiff"]>,
      getPullRequestDiffFileContents: reads.contents as NonNullable<ProviderAdapter["getPullRequestDiffFileContents"]>,
    } : {}),
    writePullRequest: (method, key, input, credential, signal) => call(key, credential, signal, false, { method, input }),
    resolveGitLabCliCredential: async (input, signal) => {
      if (!enabled || !binary) throw new ForgeError("unavailable");
      const place = placement(input.cwd);
      const snapshot = await readGitLabCliCredential({ runtime, binary, ...input, cwd: place.cwd, fence: place.fence, signal });
      if (snapshot.account === null) throw new ForgeError("unavailable");
      return { provider: "gitlab", origin: snapshot.origin, account: snapshot.account, sourceFingerprint: snapshot.sourceFingerprint };
    },
    status: async (request, signal) => {
      let auth: Awaited<ReturnType<ProviderAdapter["status"]>>["auth"] = { status: "unknown", account: null, host: null, detail: null };
      const active = Boolean(enabled && binary && !signal.aborted && await binaryFingerprint(binary.path).catch(() => "") === binary.fingerprint);
      let snapshot = request.credential;
      const host = snapshot ? normalizeDestination(snapshot.origin) : null;
      if (snapshot?.source === "glab-cli") {
        try {
          const place = placement(request.cwd ?? process.cwd());
          snapshot = await materialize(snapshot, place.cwd, signal, place.fence);
        }
        catch { snapshot = undefined; }
      }
      if (active && binary && snapshot && host && snapshot.provider === "gitlab" && snapshot.value && normalizedSecureOrigin(snapshot.origin) && !signal.aborted) {
        try {
          if (await binaryFingerprint(binary.path) !== binary.fingerprint) throw new Error();
          const place = placement(request.cwd ?? process.cwd());
          const cwd = place.cwd;
          if (snapshot.sourceFingerprint.startsWith(CLI_PREFIX)) {
            const current = await cliToken(hostProcess, binary, host, cwd, signal, place.fence);
            if (cliFingerprint(binary, host, current) !== snapshot.sourceFingerprint || current !== snapshot.value) throw new Error();
          }
          const result = await Effect.runPromise(Effect.result(hostProcess.run({ operation: "glab account", command: binary.path,
            args: ["api", "user", "--hostname", host], cwd,
            env: { ...credentialFreeEnvironment(), ...scrub, ...isolated, ...place.fence, GITLAB_HOST: host, GITLAB_TOKEN: snapshot.value },
            timeoutMs: 5_000, maxOutputBytes: 64_000, outputMode: "error",
            classifyFailure: (stderr) => /invalid_grant|glab auth login/iu.test(stderr) ? "authentication" : null,
          })), { signal });
          if (result._tag === "Failure") {
            if (result.failure._tag === "VcsProcessExitError") {
              if (result.failure.failureKind === "rate-limited") throw new ForgeError("rate_limited");
              if (result.failure.failureKind === "authentication") auth = { status: "unauthenticated", account: null, host, detail: null };
            }
          } else {
            const user = JSON.parse(result.success.stdout) as { username?: unknown };
            if (typeof user.username === "string" && /^[A-Za-z0-9_][A-Za-z0-9_.-]{0,127}$/u.test(user.username) &&
                !user.username.includes(snapshot.value) && (snapshot.account === null || snapshot.account === user.username)) {
              auth = { status: "authenticated", account: user.username, host, detail: null };
            }
          }
        } catch (error) {
          if (error instanceof ForgeError && error.code === "rate_limited") throw error;
          // Other status failures never return CLI text or guess an account.
        }
      }
      return { kind: "gitlab", label: "GitLab", executable: "glab",
        status: installed ? "available" : "missing", version: installed && /^glab version [\w. +()-]{1,100}$/iu.test(binary.version) ? binary.version : null,
        installHint: "Install the GitLab command-line tool (`glab`).",
        detail: active ? null : "GitLab credentialed reads are unavailable until redirect safety is verified.", auth };
    },
    getPullRequest: async (key, credential, signal) => await call(key, credential, signal, false) as Awaited<ReturnType<ProviderAdapter["getPullRequest"]>>,
    getPullRequestDetail: async (key, credential, signal) => await call(key, credential, signal, true) as Awaited<ReturnType<ProviderAdapter["getPullRequestDetail"]>>,
  };
}
