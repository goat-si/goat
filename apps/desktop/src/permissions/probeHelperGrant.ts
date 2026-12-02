// Probes a trusted macOS computer-use helper .app bundle over protocol 1 to read its own TCC
// grants (Accessibility / Screen Recording) without leaking parent environment secrets.
import { execFile, spawn } from "node:child_process";
import { lstatSync, realpathSync } from "node:fs";
import { basename, join, sep } from "node:path";
import type { MacPermission } from "./MacPermissionHelper.ts";

const CONTROL_CHARS = /[\u0000-\u001f\u007f-\u009f\u2028\u2029]/u;
const SAFE_ENV_KEYS = ["PATH", "HOME", "USER", "LOGNAME", "SHELL", "TMPDIR", "LANG"] as const;
const DEFAULT_TIMEOUT_MS = 5_000;
const DEFAULT_PLUTIL_TIMEOUT_MS = 3_000;
const MAX_STDOUT_BUFFER_BYTES = 256 * 1024;
const MAX_STDERR_BYTES = 4 * 1024;
const KILL_GRACE_MS = 500;

export interface ProbeHelperGrantOptions {
  readonly timeoutMs?: number | undefined;
  readonly plutilTimeoutMs?: number | undefined;
  readonly env?: NodeJS.ProcessEnv | undefined;
}

export function buildSafeHelperEnv(sourceEnv: NodeJS.ProcessEnv = process.env): Record<string, string> {
  const safe: Record<string, string> = {};
  for (const key of SAFE_ENV_KEYS) {
    const value = sourceEnv[key];
    if (typeof value === "string") {
      safe[key] = value;
    }
  }
  return safe;
}

function readBundleExecutableName(
  infoPlistPath: string,
  timeoutMs: number,
  env: Record<string, string>,
): Promise<string> {
  return new Promise((resolve, reject) => {
    execFile(
      "plutil",
      ["-extract", "CFBundleExecutable", "raw", "-o", "-", infoPlistPath],
      { timeout: timeoutMs, maxBuffer: 8 * 1024, encoding: "utf8", env },
      (error, stdout) => {
        if (error) {
          reject(new Error(`Failed to read CFBundleExecutable from Info.plist: ${error.message}`));
          return;
        }
        resolve(stdout.replace(/[\r\n]+$/u, ""));
      },
    );
  });
}

function sanitizeDiagnosticText(raw: string): string {
  return raw.replace(/[\u0000-\u001f\u007f]+/gu, " ").trim();
}

export async function resolveHelperExecutable(
  bundlePath: string,
  opts: { readonly plutilTimeoutMs?: number | undefined; readonly env?: NodeJS.ProcessEnv | undefined } = {},
): Promise<string> {
  if (
    !bundlePath.startsWith("/") ||
    !bundlePath.endsWith(".app") ||
    CONTROL_CHARS.test(bundlePath)
  ) {
    throw new Error("Invalid helper bundle path.");
  }

  let bundleStat: ReturnType<typeof lstatSync>;
  try {
    bundleStat = lstatSync(bundlePath);
  } catch {
    throw new Error("Helper bundle is not accessible.");
  }
  if (bundleStat.isSymbolicLink() || !bundleStat.isDirectory()) {
    throw new Error("Helper bundle must be a non-symlink directory.");
  }

  const realBundle = realpathSync(bundlePath);
  const contentsDir = join(realBundle, "Contents");
  let contentsStat: ReturnType<typeof lstatSync>;
  try {
    contentsStat = lstatSync(contentsDir);
  } catch {
    throw new Error("Helper bundle Contents directory is missing.");
  }
  if (contentsStat.isSymbolicLink() || !contentsStat.isDirectory()) {
    throw new Error("Helper bundle Contents must be a non-symlink directory.");
  }

  const infoPlist = join(contentsDir, "Info.plist");
  let plistStat: ReturnType<typeof lstatSync>;
  try {
    plistStat = lstatSync(infoPlist);
  } catch {
    throw new Error("Helper bundle Info.plist is missing.");
  }
  if (plistStat.isSymbolicLink() || !plistStat.isFile()) {
    throw new Error("Helper bundle Info.plist must be a regular file.");
  }
  const realPlist = realpathSync(infoPlist);
  if (!realPlist.startsWith(`${realBundle}${sep}Contents${sep}`)) {
    throw new Error("Helper bundle Info.plist escapes bundle root.");
  }

  const executableName = await readBundleExecutableName(
    realPlist,
    opts.plutilTimeoutMs ?? DEFAULT_PLUTIL_TIMEOUT_MS,
    buildSafeHelperEnv(opts.env),
  );
  if (
    executableName.length === 0 ||
    executableName === "." ||
    executableName === ".." ||
    executableName.includes("/") ||
    executableName.includes("\\") ||
    executableName.includes("..") ||
    CONTROL_CHARS.test(executableName) ||
    basename(executableName) !== executableName
  ) {
    throw new Error("Helper bundle CFBundleExecutable is invalid.");
  }

  const macosDir = join(contentsDir, "MacOS");
  let macosStat: ReturnType<typeof lstatSync>;
  try {
    macosStat = lstatSync(macosDir);
  } catch {
    throw new Error("Helper bundle Contents/MacOS directory is missing.");
  }
  if (macosStat.isSymbolicLink() || !macosStat.isDirectory()) {
    throw new Error("Helper bundle Contents/MacOS must be a non-symlink directory.");
  }

  const execPath = join(macosDir, executableName);
  let execStat: ReturnType<typeof lstatSync>;
  try {
    execStat = lstatSync(execPath);
  } catch {
    throw new Error("Helper executable is missing.");
  }
  if (execStat.isSymbolicLink() || !execStat.isFile()) {
    throw new Error("Helper executable must be a regular non-symlink file.");
  }

  const realExec = realpathSync(execPath);
  if (!realExec.startsWith(`${realBundle}${sep}Contents${sep}MacOS${sep}`)) {
    throw new Error("Helper executable escapes bundle Contents/MacOS directory.");
  }
  return realExec;
}

export async function probeMacHelperGrant(
  bundlePath: string,
  permission: MacPermission,
  opts: ProbeHelperGrantOptions = {},
): Promise<boolean> {
  const execPath = await resolveHelperExecutable(bundlePath, {
    plutilTimeoutMs: opts.plutilTimeoutMs,
    env: opts.env,
  });
  const timeoutMs = opts.timeoutMs ?? DEFAULT_TIMEOUT_MS;
  const safeEnv = buildSafeHelperEnv(opts.env);

  return new Promise<boolean>((resolve, reject) => {
    const child = spawn(execPath, [], {
      stdio: ["pipe", "pipe", "pipe"],
      env: safeEnv,
    });

    let settled = false;
    let phase: "awaiting_hello" | "awaiting_grants" = "awaiting_hello";
    let stdoutBuffer = "";
    let stderrBuffer = "";
    let killTimer: ReturnType<typeof setTimeout> | undefined;

    const stderrDetail = (): string => {
      const cleaned = sanitizeDiagnosticText(stderrBuffer);
      return cleaned.length > 0 ? ` (stderr: ${cleaned})` : "";
    };

    const cleanupChild = () => {
      clearTimeout(timeoutTimer);
      try {
        child.stdin.end();
      } catch {
        // Ignore broken pipe when child already exited.
      }
      if (child.exitCode === null && child.signalCode === null) {
        try {
          child.kill("SIGTERM");
        } catch {
          // Process already exited.
        }
        killTimer = setTimeout(() => {
          if (child.exitCode === null && child.signalCode === null) {
            try {
              child.kill("SIGKILL");
            } catch {
              // Process already exited.
            }
          }
        }, KILL_GRACE_MS);
        killTimer.unref();
      }
    };

    const finishOk = (granted: boolean) => {
      if (settled) return;
      settled = true;
      cleanupChild();
      resolve(granted);
    };

    const finishErr = (message: string) => {
      if (settled) return;
      settled = true;
      cleanupChild();
      reject(new Error(`${message}${stderrDetail()}`));
    };

    const timeoutTimer = setTimeout(() => {
      finishErr(`Helper grant probe timed out after ${timeoutMs}ms`);
    }, timeoutMs);

    child.once("exit", () => {
      if (killTimer !== undefined) {
        clearTimeout(killTimer);
        killTimer = undefined;
      }
    });

    child.once("error", (error) => {
      finishErr(`Failed to spawn helper: ${error.message}`);
    });

    child.stderr.on("data", (chunk: Buffer) => {
      if (stderrBuffer.length >= MAX_STDERR_BYTES) return;
      const remaining = MAX_STDERR_BYTES - stderrBuffer.length;
      stderrBuffer += chunk.toString("utf8").slice(0, remaining);
    });

    const handleLine = (line: string) => {
      if (settled || line.length === 0) return;
      let parsed: unknown;
      try {
        parsed = JSON.parse(line);
      } catch {
        finishErr("Helper returned malformed JSON");
        return;
      }
      if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
        finishErr("Helper returned non-object JSON payload");
        return;
      }
      const record = parsed as Record<string, unknown>;

      if (phase === "awaiting_hello") {
        if (record["type"] === "error" || record["error"] !== undefined) {
          const message =
            typeof record["message"] === "string"
              ? record["message"]
              : typeof record["code"] === "string"
                ? record["code"]
                : "refused";
          finishErr(`Helper refused connection: ${message}`);
          return;
        }
        if (record["type"] !== "hello" || record["protocol"] !== 1) {
          finishErr("Helper sent unexpected handshake");
          return;
        }
        phase = "awaiting_grants";
        const request = `${JSON.stringify({ id: "grants", method: "permissions", params: { prompt: false } })}\n`;
        child.stdin.write(request, (err) => {
          if (err && !settled) {
            finishErr(`Failed to write helper permissions request: ${err.message}`);
          }
        });
        return;
      }

      if (record["id"] !== "grants") {
        return;
      }
      if (record["error"] !== undefined) {
        const errRecord =
          typeof record["error"] === "object" && record["error"] !== null
            ? (record["error"] as Record<string, unknown>)
            : null;
        const message =
          typeof errRecord?.["message"] === "string"
            ? errRecord["message"]
            : typeof errRecord?.["code"] === "string"
              ? errRecord["code"]
              : "error";
        finishErr(`Helper permissions request failed: ${message}`);
        return;
      }
      const result = record["result"];
      if (typeof result !== "object" || result === null || Array.isArray(result)) {
        finishErr("Helper permissions reply missing result object");
        return;
      }
      const resultRecord = result as Record<string, unknown>;
      const accessibility = resultRecord["accessibility"];
      const screenRecording = resultRecord["screenRecording"];
      if (typeof accessibility !== "boolean" || typeof screenRecording !== "boolean") {
        finishErr("Helper permissions reply missing boolean grant fields");
        return;
      }
      finishOk(permission === "accessibility" ? accessibility : screenRecording);
    };

    child.stdout.on("data", (chunk: Buffer) => {
      if (settled) return;
      stdoutBuffer += chunk.toString("utf8");
      if (Buffer.byteLength(stdoutBuffer, "utf8") > MAX_STDOUT_BUFFER_BYTES) {
        finishErr("Helper stdout exceeded maximum buffer size");
        return;
      }
      let newlineIndex = stdoutBuffer.indexOf("\n");
      while (newlineIndex !== -1 && !settled) {
        const line = stdoutBuffer.slice(0, newlineIndex).trim();
        stdoutBuffer = stdoutBuffer.slice(newlineIndex + 1);
        handleLine(line);
        newlineIndex = stdoutBuffer.indexOf("\n");
      }
    });

    child.once("close", (code, signal) => {
      if (settled) return;
      const trailing = stdoutBuffer.trim();
      if (trailing.length > 0) {
        stdoutBuffer = "";
        handleLine(trailing);
      }
      if (!settled) {
        finishErr(
          `Helper exited before answering permissions probe (code=${String(code)}, signal=${String(signal)})`,
        );
      }
    });
  });
}
