import { createHash, randomBytes } from "node:crypto";
import { createReadStream } from "node:fs";
import { access, mkdir, mkdtemp, realpath, rm, stat } from "node:fs/promises";
import { constants } from "node:fs";
import { createServer, type Server } from "node:http";
import { homedir } from "node:os";
import * as nodePath from "node:path";
import { isAbsolute, join, resolve } from "node:path";
import * as Effect from "effect/Effect";
import { sharedProcess as runner } from "../host/process.ts";

/** Only these two API shapes are admitted by the WP2 adapter. WP4 must add proofs for
 * mr list/view/checkout/rebase/merge/update/close/reopen, API PUT/POST/DELETE
 * writes and any other newly enabled method or command, before its dispatcher can admit them. */
export const GITLAB_PROBE_FAMILIES = ["api-get", "api-graphql-post"] as const;
const STATUSES = [301, 302, 303, 307, 308] as const;
const scrub = { GITLAB_TOKEN: "", GITLAB_ACCESS_TOKEN: "", OAUTH_TOKEN: "", GLAB_TOKEN: "" };

/** The host runner overlays its input on the parent environment. Explicitly blank inherited
 * values first so an unrelated credential is not passed to glab, git or the probe binary. */
export function credentialFreeEnvironment(
  includeUserConfig = false,
  inherited: NodeJS.ProcessEnv = process.env,
  platform: NodeJS.Platform = process.platform,
): NodeJS.ProcessEnv {
  const names = ["PATH", "SYSTEMROOT", "WINDIR", "COMSPEC", "PATHEXT", "TMPDIR", "TEMP", "TMP", "LANG", "LC_ALL"];
  if (includeUserConfig) names.push("HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "XDG_CONFIG_HOME", "GLAB_CONFIG_DIR", "GITLAB_CONFIG_DIR", "USER", "LOGNAME", "DBUS_SESSION_BUS_ADDRESS");
  const clean: NodeJS.ProcessEnv = {};
  if (platform === "win32") {
    const allowedUpper = new Set(names);
    for (const [key, value] of Object.entries(inherited)) {
      clean[key] = value !== undefined && allowedUpper.has(key.toUpperCase()) ? value : "";
    }
    for (const [key, value] of Object.entries(scrub)) clean[key] = value;
    return clean;
  }
  const allowed = new Set(names);
  for (const [key, value] of Object.entries(inherited)) {
    clean[key] = value !== undefined && allowed.has(key) ? value : "";
  }
  return { ...clean, ...scrub };
}

export interface GitLabBinary {
  readonly path: string;
  readonly version: string;
  readonly fingerprint: string;
}
export interface GitLabProbeResult {
  readonly binary: GitLabBinary;
  readonly passed: boolean;
  readonly reason: "passed" | "leak" | "indeterminate" | "failure";
}

export async function binaryFingerprint(path: string): Promise<string> {
  const hash = createHash("sha256");
  for await (const chunk of createReadStream(path)) hash.update(chunk as Buffer);
  return hash.digest("hex");
}

function readEnvCaseInsensitive(env: NodeJS.ProcessEnv, name: string): string {
  const direct = env[name];
  if (direct !== undefined) return direct;
  const upper = name.toUpperCase();
  for (const [key, value] of Object.entries(env)) {
    if (value !== undefined && key.toUpperCase() === upper) return value;
  }
  return "";
}

function windowsPathExtensions(env: NodeJS.ProcessEnv): readonly string[] {
  const raw = readEnvCaseInsensitive(env, "PATHEXT");
  const fallback = [".COM", ".EXE", ".BAT", ".CMD"];
  if (!raw) return fallback;
  const parsed = raw
    .split(";")
    .map((entry) => entry.trim())
    .filter(Boolean)
    .map((entry) => (entry.startsWith(".") ? entry.toUpperCase() : `.${entry.toUpperCase()}`));
  return parsed.length > 0 ? Array.from(new Set(parsed)) : fallback;
}

/** Expands candidate binary paths on PATH; on Windows skips relative PATH entries and expands PATHEXT. */
export function resolveGitLabBinaryCandidates(
  command: string,
  env: NodeJS.ProcessEnv = process.env,
  platform: NodeJS.Platform = process.platform,
): string[] {
  const pathApi = platform === "win32" ? nodePath.win32 : nodePath.posix;
  const isWin = platform === "win32";
  const exts = isWin ? windowsPathExtensions(env) : [];
  const expand = (base: string): string[] => {
    if (!isWin) return [base];
    const ext = pathApi.extname(base).toUpperCase();
    if (ext && exts.includes(ext)) return [base];
    return exts.flatMap((suffix) => [base + suffix.toLowerCase(), base + suffix]);
  };
  if (pathApi.isAbsolute(command) || command.includes("/") || command.includes("\\")) {
    return Array.from(new Set(expand(isWin ? pathApi.resolve(command) : resolve(command))));
  }
  const pathValue = isWin ? readEnvCaseInsensitive(env, "PATH") : (env.PATH ?? "");
  const sep = isWin ? ";" : ":";
  const out: string[] = [];
  for (const rawDir of pathValue.split(sep)) {
    const dir = isWin ? rawDir.trim().replace(/^"+|"+$/g, "") : rawDir;
    if (!dir) continue;
    if (isWin && !pathApi.isAbsolute(dir)) continue;
    for (const candidate of expand(pathApi.join(dir, command))) out.push(candidate);
  }
  return Array.from(new Set(out));
}

/** Resolve once and execute the same absolute path for proof and all subsequent operations. */
export async function resolveGitLabBinary(command = "glab", signal?: AbortSignal): Promise<GitLabBinary | null> {
  try {
    const candidates = resolveGitLabBinaryCandidates(command, process.env, process.platform);
    const winExts = process.platform === "win32" ? windowsPathExtensions(process.env) : [];
    let path: string | undefined;
    for (const candidate of candidates) {
      try {
        const info = await stat(candidate);
        if (!info.isFile()) continue;
        if (process.platform === "win32") {
          const ext = nodePath.win32.extname(candidate).toUpperCase();
          if (!ext || !winExts.includes(ext)) continue;
        } else {
          await access(candidate, constants.X_OK);
        }
        path = await realpath(candidate);
        break;
      } catch { /* next PATH entry */ }
    }
    if (!path) return null;
    const versionResult = await Effect.runPromise(runner.run({
      operation: "glab version", command: path, args: ["--version"], cwd: process.cwd(),
      env: credentialFreeEnvironment(), timeoutMs: 5_000, maxOutputBytes: 4096, outputMode: "error",
    }), { signal });
    const version = versionResult.stdout.trim();
    if (!version || versionResult.stdoutInvalidUtf8) return null;
    return { path, version, fingerprint: await binaryFingerprint(path) };
  } catch { return null; }
}

function listen(server: Server): Promise<number> {
  return new Promise((resolvePort, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => {
      server.off("error", reject);
      const address = server.address();
      if (address && typeof address !== "string") resolvePort(address.port);
      else reject(new Error("listener unavailable"));
    });
  });
}
function close(server: Server): Promise<void> {
  return new Promise((done) => { if (!server.listening) return done(); server.close(() => done()); server.closeAllConnections(); });
}

/** The canary must reach the first listener; *any* second-origin request fails activation. */
export async function probeGitLabRedirects(binary: GitLabBinary, signal?: AbortSignal): Promise<GitLabProbeResult> {
  const fail = (reason: GitLabProbeResult["reason"]): GitLabProbeResult => ({ binary, passed: false, reason });
  const scratch = join(homedir(), ".cache", "goat2", "scratch", "forge");
  let directory: string | undefined;
  try {
    if (await binaryFingerprint(binary.path) !== binary.fingerprint) return fail("failure");
    await mkdir(scratch, { recursive: true });
    directory = await mkdtemp(join(scratch, "glab-probe-"));
    const isolated = { ...credentialFreeEnvironment(), HOME: directory, USERPROFILE: directory, XDG_CONFIG_HOME: directory,
      GLAB_CONFIG_DIR: directory, GITLAB_CONFIG_DIR: directory, NO_PROXY: "127.0.0.1,localhost", no_proxy: "127.0.0.1,localhost",
      HTTP_PROXY: "", HTTPS_PROXY: "", ALL_PROXY: "", http_proxy: "", https_proxy: "", all_proxy: "" };
    for (const family of GITLAB_PROBE_FAMILIES) for (const code of STATUSES) {
      const canary = `goat-probe-${randomBytes(24).toString("hex")}`;
      let first = 0, authenticated = false, wrongMethod = false, crossed = 0;
      let destination = "";
      const target = createServer((_req, res) => { crossed++; res.writeHead(204).end(); });
      const initial = createServer((req, res) => {
        first++;
        authenticated ||= Object.values(req.headers).some((value) => String(value).includes(canary));
        wrongMethod ||= req.method !== (family === "api-get" ? "GET" : "POST");
        res.writeHead(code, { location: destination }).end();
      });
      try {
        const targetPort = await listen(target);
        const firstPort = await listen(initial);
        const host = `127.0.0.1:${firstPort}`;
        destination = `http://127.0.0.1:${targetPort}/redirect-target`;
        // Configure HTTP on an isolated glab home; never touch the user's CLI configuration.
        await Effect.runPromise(runner.run({ operation: "glab probe config", command: binary.path,
          args: ["config", "set", "api_protocol", "http", "--host", host], cwd: directory,
          env: isolated, timeoutMs: 5_000, maxOutputBytes: 4096, outputMode: "error" }), { signal });
        const args = family === "api-get" ? ["api", "projects/probe%2Frepo/merge_requests/1", "--hostname", host]
          : ["api", "graphql", "--method", "POST", "--input", "-", "--header", "Content-Type: application/json", "--hostname", host];
        let commandFailed = false;
        try {
          await Effect.runPromise(runner.run({ operation: "glab redirect probe", command: binary.path, args, cwd: directory,
            ...(family === "api-get" ? {} : { stdin: JSON.stringify({ query: "query { currentUser { username } }", variables: {} }) }),
            env: { ...isolated, GITLAB_HOST: host, GITLAB_TOKEN: canary }, timeoutMs: 5_000,
            maxOutputBytes: 64_000, outputMode: "error", allowNonZeroExit: true }), { signal });
        } catch { commandFailed = true; }
        if (crossed > 0) return fail("leak");
        if (commandFailed) return fail("failure");
        if (first !== 1 || !authenticated || wrongMethod) return fail("indeterminate");
      } finally { await Promise.all([close(initial), close(target)]); }
    }
    if (await binaryFingerprint(binary.path) !== binary.fingerprint) return fail("failure");
    return { binary, passed: true, reason: "passed" };
  } catch { return fail("failure"); }
  finally { if (directory) await rm(directory, { recursive: true, force: true }); }
}
