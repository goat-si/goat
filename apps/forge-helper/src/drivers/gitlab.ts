import { prReaders } from "./pr-reads.ts";
import { createHash } from "node:crypto";
import { mkdir, mkdtemp, rm } from "node:fs/promises";
import { homedir } from "node:os";
import { join } from "node:path";
import * as Effect from "effect/Effect";
import { VcsProcessSpawnError } from "../../../web/src/v1/packages/contracts/src/vcs.ts";
import { driver } from "../../v1/packages/source-control-gitlab/src/server/driver.ts";
import { GitLabBoundExecution } from "../../v1/packages/source-control-gitlab/src/server/GitLabCli.ts";
import * as SourceControlHost from "../../v1/packages/source-control-core/src/server/SourceControlHost.ts";
import type { ProviderChangeRequestSummary, ProviderChangeRequestDetail, PullRequestProviderError } from "../../v1/packages/source-control-core/src/server/PullRequestProvider.ts";
import { normalizeDestination } from "../host/index.ts";
import { ForgeError, reserveGitLabCliTokenRead, type CredentialSnapshot, type ErrorCode, type GitLabCliIdentity, type PullRequestKey } from "../protocol.ts";
import { toDetail, toSummary } from "./mapping.ts";
import { requestCredential, type ProviderRuntime } from "./runtime.ts";
import type { ProviderAdapter } from "./types.ts";
import { binaryFingerprint, credentialFreeEnvironment, probeGitLabRedirects, resolveGitLabBinary, type GitLabBinary } from "./gitlabRedirectProbe.ts";

const RAW_LIMIT = 8_000_000;
const CLI_PREFIX = "glab-cli:";
const scrub = { GITLAB_TOKEN: "", GITLAB_ACCESS_TOKEN: "", OAUTH_TOKEN: "", GLAB_TOKEN: "" };
const safeSpawnFailure = () => new VcsProcessSpawnError({ operation: "source-control", command: "process", cwd: "", argumentCount: 0, cause: new Error("GitLab request refused") });
const sha = (value: string) => createHash("sha256").update(value).digest("hex");
const cliFingerprint = (binary: GitLabBinary, host: string, token: string) => CLI_PREFIX +
  sha(JSON.stringify([binary.path, binary.version, binary.fingerprint, host, token]));

async function cliToken(port: SourceControlHost.SourceControlHost["Service"]["process"], binary: GitLabBinary, host: string, cwd: string, signal?: AbortSignal): Promise<string> {
  try {
    const read = reserveGitLabCliTokenRead(host);
    try {
      const result = await Effect.runPromise(port.run({ operation: "glab auth token", command: binary.path,
        args: ["auth", "token", "--hostname", host], cwd, env: { ...credentialFreeEnvironment(true), ...scrub, GITLAB_HOST: host },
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
}): Promise<CredentialSnapshot> {
  const host = normalizeDestination(input.origin);
  if (!host || !normalizedSecureOrigin(input.origin) || await binaryFingerprint(input.binary.path).catch(() => "") !== input.binary.fingerprint) throw new ForgeError("unavailable");
  // An account label is not evidence of which token glab returned. Prove the selected binary's
  // redirect behavior, then ask the admitted host who this exact token belongs to.
  const proof = await probeGitLabRedirects(input.binary, input.signal);
  if (!proof.passed) throw new ForgeError("unavailable");
  const port = await input.runtime.build(Effect.map(SourceControlHost.SourceControlHost, (host) => host.process));
  const value = await cliToken(port, input.binary, host, input.cwd, input.signal);
  let directory: string | undefined;
  try {
    const scratch = join(homedir(), ".cache", "goat2", "scratch", "forge");
    await mkdir(scratch, { recursive: true });
    directory = await mkdtemp(join(scratch, "glab-identity-"));
    if (await binaryFingerprint(input.binary.path) !== input.binary.fingerprint ||
        await cliToken(port, input.binary, host, input.cwd, input.signal) !== value) throw new Error();
    const outcome = await Effect.runPromise(Effect.result(port.run({ operation: "glab account", command: input.binary.path,
      args: ["api", "user", "--hostname", host], cwd: input.cwd,
      env: { ...credentialFreeEnvironment(), HOME: directory, USERPROFILE: directory, XDG_CONFIG_HOME: directory,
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
      host = match[1]!.toLowerCase(); path = match[2]!;
    }
    path = path.replace(/\.git$/u, "").replace(/\/+$/u, "");
    return repository(path) && normalizeDestination(host) === host ? { host, repository: path } : null;
  } catch { return null; }
}
function validCommand(args: readonly string[], stdin: string | undefined, key: PullRequestKey, host: string): boolean {
  if (args[0] !== "api" || !args[1] || args[1].startsWith("-") || args[1].includes("://") || args[1].startsWith("/")) return false;
  const path = args[1].split("?")[0]!;
  if (path === "graphql") {
    if (args.slice(2).join("\0") !== ["--method", "POST", "--input", "-", "--header", "Content-Type: application/json"].join("\0") || !stdin) return false;
    try {
      const body = JSON.parse(stdin);
      if (!body || typeof body !== "object" || body.variables?.fullPath !== key.repository || typeof body.query !== "string") return false;
    } catch { return false; }
  } else {
    if (args.length !== 2 || stdin !== undefined) return false;
    const prefix = `projects/${encodeURIComponent(key.repository)}`;
    if (!(path === prefix || path.startsWith(`${prefix}/`))) return false;
  }
  for (let i = 0; i < args.length; i++) {
    if (args[i] === "--hostname" && normalizeDestination(args[++i] ?? "") !== host) return false;
    if (args[i]?.startsWith("--hostname=") && normalizeDestination(args[i]!.slice(11)) !== host) return false;
  }
  return true;
}

export interface GitLabAdapterOptions { readonly executable?: string; readonly signal?: AbortSignal }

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
  const instance = await runtime.build(driver.make);
  const hostProcess = await runtime.build(Effect.map(SourceControlHost.SourceControlHost, (host) => host.process));
  const installed = binary !== null;
  const enabled = proof?.passed === true && isolatedDirectory !== undefined;

  const materialize = async (snapshot: CredentialSnapshot, cwd: string, signal: AbortSignal): Promise<CredentialSnapshot> => {
    if (snapshot.source !== "glab-cli") return snapshot;
    const host = normalizeDestination(snapshot.origin);
    if (!enabled || !binary || !host || snapshot.provider !== "gitlab" || !snapshot.account ||
        !normalizedSecureOrigin(snapshot.origin) || await binaryFingerprint(binary.path).catch(() => "") !== binary.fingerprint) throw new ForgeError("unavailable");
    const value = await cliToken(hostProcess, binary, host, cwd, signal);
    if (cliFingerprint(binary, host, value) !== snapshot.sourceFingerprint) throw new ForgeError("unavailable");
    const local = { ...snapshot };
    Object.defineProperty(local, "value", { value, enumerable: false });
    return Object.freeze(local) as CredentialSnapshot;
  };

  const call = async (key: PullRequestKey, admitted: CredentialSnapshot, signal: AbortSignal, detail: boolean, raw?: Effect.Effect<unknown, PullRequestProviderError>) => {
    if (!enabled || !binary || !instance.pullRequests) throw new ForgeError("unavailable");
    const credential = await materialize(admitted, key.cwd, signal);
    const host = normalizeDestination(key.host);
    if (!host || normalizeDestination(credential.origin) !== host || credential.provider !== "gitlab" ||
        !credential.value || !repository(key.repository) || !Number.isSafeInteger(key.number) || key.number < 1) throw new ForgeError("bad_request");
    // An isolated glab configuration defaults to HTTPS; never silently change an admitted HTTP origin.
    if (!normalizedSecureOrigin(credential.origin)) throw new ForgeError("unavailable");
    let fault: ErrorCode | undefined;
    const refuse = (code: ErrorCode) => { fault ??= code; return Effect.fail(safeSpawnFailure()); };
    const binding = GitLabBoundExecution.of({
      run: (input, processInput) => Effect.gen(function* () {
        if (input.cwd !== key.cwd || normalizeDestination(input.host ?? "") !== host ||
            (input.callerNamedHost !== undefined && normalizeDestination(input.callerNamedHost) !== host)) return yield* refuse("bad_request");
        const pipeline = input.args.length === 2 && input.args[0] === "api" && input.stdin === undefined
          ? /^projects\/([1-9][0-9]*)\/pipelines\/([1-9][0-9]*)\/bridges(?:\?[^#]*)?$/u.exec(input.args[1] ?? "") : null;
        if (!pipeline && !validCommand(input.args, input.stdin, key, host)) return yield* refuse("unavailable");
        const remotes = yield* hostProcess.run({ operation: "git remotes", command: "git", args: ["remote", "-v"],
          cwd: key.cwd, env: credentialFreeEnvironment(), timeoutMs: 5_000, maxOutputBytes: 64_000, outputMode: "error" }).pipe(
          Effect.catch(() => refuse("unavailable")),
        );
        const fetches = remotes.stdout.split(/\r?\n/u).filter((line) => /\s\(fetch\)$/u.test(line));
        if (fetches.length === 0 || fetches.some((line) => {
          const match = /^([^\s]+)\s+(.+)\s+\(fetch\)$/u.exec(line);
          const destination = match ? remoteDestination(match[2]!) : null;
          return !destination || destination.host !== host || destination.repository !== key.repository;
        })) return yield* refuse("bad_request");
        const validBinary = yield* Effect.tryPromise({ try: async () => await binaryFingerprint(binary.path) === binary.fingerprint, catch: () => safeSpawnFailure() }).pipe(
          Effect.catch(() => Effect.succeed(false)),
        );
        if (!validBinary) return yield* refuse("unavailable");
        if (credential.sourceFingerprint.startsWith(CLI_PREFIX)) {
          const current = yield* Effect.tryPromise({ try: () => cliToken(hostProcess, binary, host, key.cwd, signal), catch: () => safeSpawnFailure() }).pipe(
            Effect.catch(() => refuse("unavailable")),
          );
          if (cliFingerprint(binary, host, current) !== credential.sourceFingerprint || current !== credential.value) return yield* refuse("unavailable");
        }
        // Override v1's default-host scrubbing only after the admitted destination is proven.
        const env = { ...credentialFreeEnvironment(), ...processInput.env, ...scrub, ...isolated, GITLAB_HOST: host, GITLAB_TOKEN: credential.value };
        if (pipeline) {
          // v1 can get a numeric project ID from a pipeline response. Resolve the admitted
          // repository itself first; never trust an ID from the merge-request response alone.
          const project = yield* hostProcess.run({ operation: "glab project identity", command: binary.path,
            args: ["api", `projects/${encodeURIComponent(key.repository)}`, "--hostname", host], cwd: key.cwd,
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
            const current = yield* Effect.tryPromise({ try: () => cliToken(hostProcess, binary, host, key.cwd, signal), catch: () => safeSpawnFailure() }).pipe(
              Effect.catch(() => refuse("unavailable")),
            );
            if (cliFingerprint(binary, host, current) !== credential.sourceFingerprint || current !== credential.value) return yield* refuse("unavailable");
          }
        }
        return yield* hostProcess.run({ ...processInput, command: binary.path,
          args: [...input.args, "--hostname", host], env,
          maxOutputBytes: Math.min(processInput.maxOutputBytes ?? RAW_LIMIT, RAW_LIMIT), outputMode: "error",
        }).pipe(Effect.tapError((error) => {
          if (error._tag === "VcsProcessOutputLimitError" && error.stream === "stdout") fault = "payload_too_large";
          return Effect.void;
        }));
      }),
    });
    const params = { cwd: key.cwd, host, repository: key.repository, number: key.number };
    if (!raw && !detail && !instance.pullRequests.getChangeRequestSummary) throw new ForgeError("unavailable");
    const operation: Effect.Effect<unknown, PullRequestProviderError> =
      raw ?? (detail ? instance.pullRequests.getChangeRequest(params) : instance.pullRequests.getChangeRequestSummary!(params));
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
      const request = result.success as ProviderChangeRequestSummary | ProviderChangeRequestDetail;
      if (!matchesPullRequestUrl(request.url, key, credential.origin)) throw new ForgeError("transport");
      const mapped = detail ? toDetail(key, request as Parameters<typeof toDetail>[1], new Date().toISOString())
        : toSummary(key, request, new Date().toISOString());
      if (containsCredential(mapped, credential.value)) throw new ForgeError("transport");
      return mapped;
    } catch (error) {
      if (fault) throw new ForgeError(fault);
      if (error instanceof ForgeError) throw error;
      throw new ForgeError(signal.aborted ? "cancelled" : "transport");
    }
  };
  const reads = instance.pullRequests && prReaders(instance.pullRequests, async (effect, key, credential, signal) =>
    await call(key, credential, signal, false, effect) as never);
  return {
    kind: "gitlab",
    ...(reads ? {
      getCheckoutInfo: reads.checkout,
      getPullRequestTimeline: reads.timeline as NonNullable<ProviderAdapter["getPullRequestTimeline"]>,
      getPullRequestDiff: reads.diff as NonNullable<ProviderAdapter["getPullRequestDiff"]>,
      getPullRequestDiffFileContents: reads.contents as NonNullable<ProviderAdapter["getPullRequestDiffFileContents"]>,
    } : {}),
    resolveGitLabCliCredential: async (input, signal) => {
      if (!enabled || !binary) throw new ForgeError("unavailable");
      const snapshot = await readGitLabCliCredential({ runtime, binary, ...input, signal });
      if (snapshot.account === null) throw new ForgeError("unavailable");
      return { provider: "gitlab", origin: snapshot.origin, account: snapshot.account, sourceFingerprint: snapshot.sourceFingerprint };
    },
    status: async (request, signal) => {
      let auth: Awaited<ReturnType<ProviderAdapter["status"]>>["auth"] = { status: "unknown", account: null, host: null, detail: null };
      const active = Boolean(enabled && binary && !signal.aborted && await binaryFingerprint(binary.path).catch(() => "") === binary.fingerprint);
      let snapshot = request.credential;
      const host = snapshot ? normalizeDestination(snapshot.origin) : null;
      if (snapshot?.source === "glab-cli") {
        try { snapshot = await materialize(snapshot, request.cwd ?? process.cwd(), signal); }
        catch { snapshot = undefined; }
      }
      if (active && binary && snapshot && host && snapshot.provider === "gitlab" && snapshot.value && normalizedSecureOrigin(snapshot.origin) && !signal.aborted) {
        try {
          if (await binaryFingerprint(binary.path) !== binary.fingerprint) throw new Error();
          const cwd = request.cwd ?? process.cwd();
          if (snapshot.sourceFingerprint.startsWith(CLI_PREFIX)) {
            const current = await cliToken(hostProcess, binary, host, cwd, signal);
            if (cliFingerprint(binary, host, current) !== snapshot.sourceFingerprint || current !== snapshot.value) throw new Error();
          }
          const result = await Effect.runPromise(Effect.result(hostProcess.run({ operation: "glab account", command: binary.path,
            args: ["api", "user", "--hostname", host], cwd,
            env: { ...credentialFreeEnvironment(), ...scrub, ...isolated, GITLAB_HOST: host, GITLAB_TOKEN: snapshot.value },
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
