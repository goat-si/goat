import { spawn as nodeSpawn, type ChildProcess } from "node:child_process";
import { accessSync, constants as fsConstants } from "node:fs";
import { dirname, join } from "node:path";
import { stripVTControlCharacters } from "node:util";
import { redactDiagnosticText } from "@goat2/secret-redaction";
import { stripInspectOptions } from "../inspectorGuard.ts";
import { stripPasskeyBridgeEnv } from "./passkeyBridgeEnv.ts";
import {
  isPasskeyBridgeErrorCode,
  isValidAssertionResponse,
  isValidRegistrationResponse,
  MAC_PASSKEY_BRIDGE_VERSION,
  mapNodePlatformToPasskeyPlatform,
  MAX_PASSKEY_BRIDGE_MESSAGE_BYTES,
  PasskeyBridgeError,
  type MacNativePasskeyExecutor,
  type MacPasskeyBridgeRequest,
  type MacPasskeyBridgeResponse,
  type PasskeyBackendStatus,
} from "./types.ts";

export interface MacPasskeyExecutorOptions {
  readonly platform?: NodeJS.Platform;
  readonly packaged?: boolean;
  readonly execPath?: string;
  readonly resourcesPath?: string;
  readonly env?: NodeJS.ProcessEnv;
  readonly isExecutable?: (filePath: string) => boolean;
  readonly spawnHelper?: (
    command: string,
    args: readonly string[],
    options: { readonly env: NodeJS.ProcessEnv },
  ) => ChildProcess;
  /** Grace window in ms between SIGTERM and SIGKILL when aborting a helper (defaults to 1500ms). */
  readonly killGraceMs?: number;
  /** Watchdog timeout in ms for `--probe` execution (defaults to 5000ms). */
  readonly probeTimeoutMs?: number;
  readonly log?: (line: string) => void;
}

type MacPasskeyProbeResult = PasskeyBackendStatus;

const HELPER_BINARY_NAME = "goat2-passkey-helper";
const ABORT_KILL_GRACE_MS = 1_500;
const POST_SIGKILL_SAFETY_MS = 2_000;
const DEFAULT_PROBE_TIMEOUT_MS = 5_000;
const MAX_HELPER_DETAIL_CHARS = 256;

function defaultIsExecutable(filePath: string): boolean {
  try {
    accessSync(filePath, fsConstants.X_OK);
    return true;
  } catch {
    return false;
  }
}

function defaultSpawnHelper(
  command: string,
  args: readonly string[],
  options: { readonly env: NodeJS.ProcessEnv },
): ChildProcess {
  return nodeSpawn(command, [...args], {
    shell: false,
    stdio: ["pipe", "pipe", "pipe"],
    env: options.env,
  });
}

function buildHelperEnv(sourceEnv: NodeJS.ProcessEnv): NodeJS.ProcessEnv {
  const sanitized: NodeJS.ProcessEnv = { ...sourceEnv };
  delete sanitized.ELECTRON_RUN_AS_NODE;
  stripPasskeyBridgeEnv(sanitized);
  stripInspectOptions(sanitized, false);
  return sanitized;
}

function platformLabel(platform: NodeJS.Platform): string {
  if (platform === "win32") return "Windows";
  if (platform === "linux") return "Linux";
  if (platform === "darwin") return "macOS";
  return platform;
}

/**
 * Resolves the native macOS `AuthenticationServices` helper binary path when present.
 * Packaged builds only trust binaries inside the signed app bundle (`Contents/Helpers/` or
 * `Contents/Resources/bin/`) and ignore environment overrides.
 */
export function resolveMacPasskeyHelperPath(options: {
  readonly platform: NodeJS.Platform;
  readonly packaged: boolean;
  readonly execPath: string;
  readonly resourcesPath: string;
  readonly env: NodeJS.ProcessEnv;
  readonly isExecutable: (filePath: string) => boolean;
}): string | null {
  if (options.platform !== "darwin") return null;

  const candidates: string[] = [];
  if (!options.packaged) {
    const override = options.env.GOAT2_PASSKEY_HELPER?.trim();
    if (override) candidates.push(override);
  }
  if (options.execPath) {
    candidates.push(join(dirname(options.execPath), "..", "Helpers", HELPER_BINARY_NAME));
  }
  if (options.resourcesPath) {
    candidates.push(join(options.resourcesPath, "bin", HELPER_BINARY_NAME));
  }

  for (const candidate of candidates) {
    if (options.isExecutable(candidate)) {
      return candidate;
    }
  }
  return null;
}

/**
 * Concrete macOS passkey executor backed by a signed/configured native `AuthenticationServices`
 * helper binary (`goat2-passkey-helper`). Fails closed when the platform is non-macOS or when the
 * native helper binary is unavailable; never fabricates WebAuthn credentials or signatures.
 */
export class MacPasskeyExecutor implements MacNativePasskeyExecutor {
  readonly #probeResults = new Map<string, MacPasskeyProbeResult>();
  readonly #platform: NodeJS.Platform;
  readonly #packaged: boolean;
  readonly #execPath: string;
  readonly #resourcesPath: string;
  readonly #env: NodeJS.ProcessEnv;
  readonly #isExecutable: (filePath: string) => boolean;
  readonly #spawnHelper: (
    command: string,
    args: readonly string[],
    options: { readonly env: NodeJS.ProcessEnv },
  ) => ChildProcess;
  readonly #killGraceMs: number;
  readonly #probeTimeoutMs: number;
  readonly #log: ((line: string) => void) | undefined;

  constructor(options: MacPasskeyExecutorOptions = {}) {
    this.#platform = options.platform ?? process.platform;
    this.#packaged = options.packaged ?? false;
    this.#execPath = options.execPath ?? process.execPath;
    this.#resourcesPath = options.resourcesPath ?? (process.resourcesPath ?? "");
    this.#env = options.env ?? process.env;
    this.#isExecutable = options.isExecutable ?? defaultIsExecutable;
    this.#spawnHelper = options.spawnHelper ?? defaultSpawnHelper;
    this.#killGraceMs = Math.max(10, Math.floor(options.killGraceMs ?? ABORT_KILL_GRACE_MS));
    this.#probeTimeoutMs = Math.max(10, Math.floor(options.probeTimeoutMs ?? DEFAULT_PROBE_TIMEOUT_MS));
    this.#log = options.log;
  }

  resolveHelperPath(): string | null {
    return resolveMacPasskeyHelperPath({
      platform: this.#platform,
      packaged: this.#packaged,
      execPath: this.#execPath,
      resourcesPath: this.#resourcesPath,
      env: this.#env,
      isExecutable: this.#isExecutable,
    });
  }

  /** Check the bundled helper without starting a passkey ceremony. */
  async probe(signal?: AbortSignal): Promise<boolean> {
    if (signal?.aborted) throw mapAbortReason(signal.reason);
    const path = this.resolveHelperPath();
    if (path === null) return false;
    const unavailable: MacPasskeyProbeResult = {
      available: false, platform: "mac_os", supportsAssertion: false, supportsRegistration: false,
      requiresUserPresence: true, unavailableReason: "macOS passkey helper probe failed",
    };
    const result = await new Promise<MacPasskeyProbeResult>((resolve, reject) => {
      let child: ChildProcess;
      try {
        child = this.#spawnHelper(path, ["--probe"], { env: buildHelperEnv(this.#env) });
      } catch {
        resolve(unavailable);
        return;
      }
      const chunks: Buffer[] = [];
      let totalBytes = 0;
      let finished = false;
      let aborting = false;
      let abortError: PasskeyBridgeError | null = null;
      let abortSafetyTimer: ReturnType<typeof setTimeout> | null = null;
      const cleanup = () => {
        clearTimeout(timer);
        if (abortSafetyTimer !== null) {
          clearTimeout(abortSafetyTimer);
          abortSafetyTimer = null;
        }
        signal?.removeEventListener("abort", onAbort);
      };
      const finish = (value: MacPasskeyProbeResult) => {
        if (finished) return;
        finished = true;
        cleanup();
        resolve(value);
      };
      const settleAborted = () => {
        if (finished) return;
        finished = true;
        cleanup();
        reject(abortError ?? mapAbortReason(signal?.reason));
      };
      const failAborted = () => {
        if (finished || aborting) return;
        aborting = true;
        abortError = mapAbortReason(signal?.reason);
        clearTimeout(timer);
        try { child.kill("SIGKILL"); } catch { /* already exited */ }
        abortSafetyTimer = setTimeout(settleAborted, POST_SIGKILL_SAFETY_MS);
      };
      const onAbort = () => failAborted();
      const stop = () => { try { child.kill("SIGKILL"); } catch { /* already exited */ } finish(unavailable); };
      const timer = setTimeout(stop, this.#probeTimeoutMs);
      signal?.addEventListener("abort", onAbort, { once: true });
      if (signal?.aborted) { failAborted(); return; }
      child.stderr?.resume();
      child.stdin?.on("error", () => { /* early helper exit */ });
      child.stdin?.end();
      child.stdout?.on("data", (chunk: Buffer) => {
        if (finished || aborting) return;
        totalBytes += chunk.length;
        if (totalBytes > MAX_PASSKEY_BRIDGE_MESSAGE_BYTES) {
          stop();
          return;
        }
        chunks.push(chunk);
      });
      child.once("error", () => {
        if (aborting) settleAborted();
        else finish(unavailable);
      });
      child.once("close", (code) => {
        if (finished) return;
        if (aborting) {
          settleAborted();
          return;
        }
        try {
          const output = Buffer.concat(chunks).toString("utf8");
          const p: unknown = JSON.parse(output);
          if (code !== 0 || p === null || typeof p !== "object" || Array.isArray(p)) return finish(unavailable);
          const v = p as Record<string, unknown>;
          if (v.status !== "ok" || v.version !== 1 || v.helper !== HELPER_BINARY_NAME || v.platform !== "mac_os" ||
              v.requiresUserPresence !== true || typeof v.supportsAssertion !== "boolean" || typeof v.supportsRegistration !== "boolean") return finish(unavailable);
          const available = v.supportsAssertion || v.supportsRegistration;
          const fallbackReason = available ? null : "macOS passkey helper is unavailable";
          const unavailableReason =
            v.unavailableReason == null
              ? fallbackReason
              : available
                ? sanitizeHelperDetailOrNull(v.unavailableReason)
                : sanitizeHelperDetail(v.unavailableReason, "macOS passkey helper is unavailable");
          finish({ available, platform: "mac_os", supportsAssertion: v.supportsAssertion,
            supportsRegistration: v.supportsRegistration, requiresUserPresence: true,
            unavailableReason });
        } catch { finish(unavailable); }
      });
    });
    this.#probeResults.set(path, result);
    return result.available;
  }

  status(): PasskeyBackendStatus {
    const platform = mapNodePlatformToPasskeyPlatform(this.#platform);
    if (this.#platform !== "darwin") {
      return {
        available: false,
        platform,
        supportsAssertion: false,
        supportsRegistration: false,
        requiresUserPresence: true,
        unavailableReason: `Native OS passkey backend is not supported on ${platformLabel(this.#platform)}`,
      };
    }

    const helperPath = this.resolveHelperPath();
    if (helperPath === null) {
      return {
        available: false,
        platform: "mac_os",
        supportsAssertion: false,
        supportsRegistration: false,
        requiresUserPresence: true,
        unavailableReason: "macOS AuthenticationServices passkey helper is not installed in this build",
      };
    }

    return this.#probeResults.get(helperPath) ?? {
      available: false, platform: "mac_os", supportsAssertion: false, supportsRegistration: false,
      requiresUserPresence: true, unavailableReason: "macOS passkey helper availability has not been probed yet",
    };
  }

  async execute(
    request: MacPasskeyBridgeRequest,
    signal: AbortSignal,
  ): Promise<MacPasskeyBridgeResponse> {
    if (this.#platform !== "darwin") {
      throw new PasskeyBridgeError(
        "unsupported_platform",
        `Native OS passkey backend is not supported on ${platformLabel(this.#platform)}`,
      );
    }

    const helperPath = this.resolveHelperPath();
    if (helperPath === null) {
      throw new PasskeyBridgeError(
        "bridge_unavailable",
        "macOS AuthenticationServices passkey helper is not installed in this build",
      );
    }

    if (signal.aborted) {
      throw mapAbortReason(signal.reason);
    }

    if (!this.#probeResults.has(helperPath)) await this.probe(signal);
    if (signal.aborted) throw mapAbortReason(signal.reason);
    const cached = this.#probeResults.get(helperPath);
    if (!cached || (request.operation === "assert" && !cached.supportsAssertion) ||
        (request.operation === "register" && !cached.supportsRegistration)) {
      throw new PasskeyBridgeError("bridge_unavailable", cached?.unavailableReason ?? "macOS passkey helper does not support this operation");
    }

    return await new Promise<MacPasskeyBridgeResponse>((resolve, reject) => {
      let settled = false;
      let terminating = false;
      let childExited = false;
      let pendingError: PasskeyBridgeError | null = null;
      let killTimer: ReturnType<typeof setTimeout> | null = null;
      let postKillTimer: ReturnType<typeof setTimeout> | null = null;
      const chunks: Buffer[] = [];
      let totalBytes = 0;

      const clearKillTimers = () => {
        if (killTimer !== null) {
          clearTimeout(killTimer);
          killTimer = null;
        }
        if (postKillTimer !== null) {
          clearTimeout(postKillTimer);
          postKillTimer = null;
        }
      };

      const finish = (
        outcome:
          | { readonly ok: true; readonly value: MacPasskeyBridgeResponse }
          | { readonly ok: false; readonly error: PasskeyBridgeError },
      ) => {
        if (settled) return;
        settled = true;
        signal.removeEventListener("abort", onAbort);
        clearKillTimers();
        if (outcome.ok) resolve(outcome.value);
        else reject(outcome.error);
      };

      let child: ChildProcess;
      try {
        child = this.#spawnHelper(helperPath, [], {
          env: buildHelperEnv(this.#env),
        });
      } catch {
        finish({
          ok: false,
          error: new PasskeyBridgeError("bridge_unavailable", "Failed to start macOS passkey helper"),
        });
        return;
      }

      // Send SIGTERM, escalate to SIGKILL after killGraceMs, and hold settlement until the child's
      // "close" event fires so SIGKILL is never cancelled prematurely and PasskeyBridgeServer's
      // single-flight slot stays held until the old native helper process has actually exited.
      const beginTermination = (error: PasskeyBridgeError) => {
        if (pendingError === null) {
          pendingError = error;
        }
        if (childExited) {
          finish({ ok: false, error: pendingError });
          return;
        }
        if (terminating) return;
        terminating = true;
        try {
          child.kill("SIGTERM");
        } catch {
          // Child already exited.
        }
        killTimer = setTimeout(() => {
          killTimer = null;
          if (childExited || settled) return;
          try {
            child.kill("SIGKILL");
          } catch {
            // Child already exited.
          }
          postKillTimer = setTimeout(() => {
            postKillTimer = null;
            if (!settled) {
              finish({ ok: false, error: pendingError ?? error });
            }
          }, POST_SIGKILL_SAFETY_MS);
        }, this.#killGraceMs);
      };

      const onAbort = () => {
        beginTermination(mapAbortReason(signal.reason));
      };

      signal.addEventListener("abort", onAbort, { once: true });
      if (signal.aborted) onAbort();

      child.stderr?.resume();
      child.stdin?.on("error", () => {
        // Ignore EPIPE when helper exits early; exit handler reports failure.
      });

      child.stdout?.on("data", (chunk: Buffer) => {
        if (settled || terminating) return;
        totalBytes += chunk.length;
        if (totalBytes > MAX_PASSKEY_BRIDGE_MESSAGE_BYTES) {
          beginTermination(
            new PasskeyBridgeError("bridge_error", "macOS passkey helper output exceeded size limit"),
          );
          return;
        }
        chunks.push(chunk);
      });

      child.once("error", () => {
        childExited = true;
        clearKillTimers();
        this.#log?.("passkey helper failed to launch");
        finish({
          ok: false,
          error:
            pendingError ??
            new PasskeyBridgeError("bridge_unavailable", "Failed to execute macOS passkey helper"),
        });
      });

      child.once("close", (code, exitSignal) => {
        childExited = true;
        clearKillTimers();
        if (settled) return;
        if (pendingError !== null) {
          finish({ ok: false, error: pendingError });
          return;
        }
        const rawStdout = Buffer.concat(chunks).toString("utf8").trim();
        if (rawStdout.length === 0) {
          finish({
            ok: false,
            error: new PasskeyBridgeError(
              "bridge_unavailable",
              exitSignal
                ? `macOS passkey helper terminated with signal ${exitSignal}`
                : `macOS passkey helper exited without a response (code ${String(code ?? -1)})`,
            ),
          });
          return;
        }
        const firstLine = rawStdout.split("\n", 1)[0] ?? "";
        try {
          const parsed = parseHelperOutput(firstLine, request.operation);
          if (code !== 0) throw new PasskeyBridgeError("bridge_unavailable", "macOS passkey helper exited unsuccessfully");
          finish({ ok: true, value: parsed });
        } catch (error) {
          finish({
            ok: false,
            error:
              error instanceof PasskeyBridgeError
                ? error
                : new PasskeyBridgeError("bridge_error", "macOS passkey helper returned an invalid response"),
          });
        }
      });

      const payloadLine = `${JSON.stringify({ version: MAC_PASSKEY_BRIDGE_VERSION, payload: request })}\n`;
      child.stdin?.end(payloadLine);
    });
  }
}

function mapAbortReason(reason: unknown): PasskeyBridgeError {
  if (reason instanceof PasskeyBridgeError) return reason;
  if (reason === "timed_out") {
    return new PasskeyBridgeError("timed_out", "Passkey ceremony timed out");
  }
  return new PasskeyBridgeError("user_cancelled", "Passkey ceremony was cancelled");
}

const C1_CSI_RE = /\u009b[0-?]*[ -/]*[@-~]/g;
const C1_STRING_SEQ_RE = /[\u0090\u0098\u009d\u009e\u009f][\s\S]*?(?:\u0007|\u001b\\|\u009c|$)/g;
const HTML_TAG_RE = /<[^<>]*>/g;
const INVISIBLE_FORMAT_RE = /\p{Cf}/gu;

function sanitizeHelperDetailOrNull(raw: unknown): string | null {
  if (typeof raw !== "string") return null;
  let stripped = stripVTControlCharacters(raw).replace(C1_STRING_SEQ_RE, "").replace(C1_CSI_RE, "");
  let converged = false;
  for (let pass = 0; pass < 8; pass += 1) {
    const next = stripped.replace(HTML_TAG_RE, "");
    if (next === stripped) {
      converged = true;
      break;
    }
    stripped = next;
  }
  // Fail closed to fallback if markup did not converge or left stray/unclosed angle brackets.
  if (!converged || stripped.includes("<") || stripped.includes(">")) return null;
  const withoutControls: string[] = [];
  for (const ch of stripped.replace(INVISIBLE_FORMAT_RE, "")) {
    const code = ch.codePointAt(0) ?? 0;
    if ((code >= 0x00 && code <= 0x1f) || (code >= 0x7f && code <= 0x9f)) {
      continue;
    }
    withoutControls.push(ch);
  }
  const trimmed = redactDiagnosticText(withoutControls.join("")).trim();
  if (trimmed.length === 0) return null;
  return Array.from(trimmed).slice(0, MAX_HELPER_DETAIL_CHARS).join("");
}

function sanitizeHelperDetail(raw: unknown, fallback: string): string {
  return sanitizeHelperDetailOrNull(raw) ?? fallback;
}

function parseHelperOutput(
  line: string,
  expectedOperation: MacPasskeyBridgeRequest["operation"],
): MacPasskeyBridgeResponse {
  let parsed: unknown;
  try {
    parsed = JSON.parse(line);
  } catch {
    throw new PasskeyBridgeError("bridge_error", "macOS passkey helper returned malformed JSON");
  }
  if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
    throw new PasskeyBridgeError("bridge_error", "macOS passkey helper returned an unexpected payload");
  }
  const record = parsed as Record<string, unknown>;
  if (record["status"] === "error") {
    const errObj = record["error"];
    if (typeof errObj === "object" && errObj !== null && !Array.isArray(errObj)) {
      const e = errObj as Record<string, unknown>;
      const code = isPasskeyBridgeErrorCode(e["code"]) ? e["code"] : "bridge_error";
      const detail = sanitizeHelperDetail(e["detail"], code);
      throw new PasskeyBridgeError(code, detail);
    }
    throw new PasskeyBridgeError("bridge_error", "macOS passkey helper returned an unspecified error");
  }

  if (record["status"] !== "ok" || record["version"] !== MAC_PASSKEY_BRIDGE_VERSION) {
    throw new PasskeyBridgeError("protocol_mismatch", "macOS passkey helper protocol version mismatch");
  }

  const payload = record["payload"];
  if (typeof payload !== "object" || payload === null || Array.isArray(payload)) {
    throw new PasskeyBridgeError("bridge_error", "macOS passkey helper omitted response payload");
  }
  const p = payload as Record<string, unknown>;
  if (p["version"] !== MAC_PASSKEY_BRIDGE_VERSION) {
    throw new PasskeyBridgeError("protocol_mismatch", "macOS passkey helper payload version mismatch");
  }

  if (expectedOperation === "assert") {
    if (p["operation"] !== "assertion" || !isValidAssertionResponse(p["response"])) {
      throw new PasskeyBridgeError("bridge_error", "macOS passkey helper returned an invalid assertion response");
    }
    return {
      operation: "assertion",
      version: MAC_PASSKEY_BRIDGE_VERSION,
      response: p["response"],
    };
  }

  if (p["operation"] !== "registration" || !isValidRegistrationResponse(p["response"])) {
    throw new PasskeyBridgeError("bridge_error", "macOS passkey helper returned an invalid registration response");
  }
  return {
    operation: "registration",
    version: MAC_PASSKEY_BRIDGE_VERSION,
    response: {
      credentialIdB64url: p["response"].credentialIdB64url,
      clientDataJsonB64url: p["response"].clientDataJsonB64url,
      attestationObjectB64url: p["response"].attestationObjectB64url,
      transports: p["response"].transports ?? [],
    },
  };
}
