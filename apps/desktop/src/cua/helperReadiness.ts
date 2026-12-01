// Structured helper readiness classification, protocol-1 hello parsing, secret-free grant-read
// log formatting, and target-arch macOS helper build argument planning.

export type HelperReadinessKind =
  | "ready"
  | "missing_permission"
  | "helper_unanswered"
  | "screen_locked"
  | "secure_desktop"
  | "driver_unavailable";

export interface HelperHelloMessage {
  readonly protocol: 1;
  readonly pid: number;
  readonly bundleId?: string;
  readonly platform?: string;
  readonly version: string;
  readonly features: readonly string[];
}

export interface HelperGrantSnapshot {
  readonly accessibility: boolean;
  readonly screenRecording: boolean;
  readonly inputMonitoring?: boolean;
  readonly settled?: boolean;
  readonly waitedMs?: number;
  readonly accessibilityReads?: number;
  readonly screenRecordingReads?: number;
  readonly screenLocked?: boolean;
  readonly secureDesktop?: boolean;
  readonly statusCode?: string;
  readonly diagnosticReason?: string | null;
}

export interface HelperReadinessClassification {
  readonly kind: HelperReadinessKind;
  readonly summary: string;
  readonly missingPermissions: readonly ("accessibility" | "screen-recording")[];
  readonly needsRestart: false;
}

const CONTROL_CHARS = /[\u0000-\u001f\u007f-\u009f]/gu;

function sanitizeToken(value: string, maxLength = 96): string {
  const cleaned = value.replace(CONTROL_CHARS, " ").trim();
  return cleaned.length > maxLength ? cleaned.slice(0, maxLength) : cleaned;
}

/**
 * Parses a protocol version 1 hello line emitted by the macOS or Windows computer-use helper.
 * Returns null if the line is malformed or uses an unsupported protocol version.
 */
export function parseHelperHello(line: string): HelperHelloMessage | null {
  if (!line || line.length > 65_536) return null;
  let parsed: unknown;
  try {
    parsed = JSON.parse(line);
  } catch {
    return null;
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return null;
  const obj = parsed as Record<string, unknown>;
  if (obj["type"] !== "hello" || obj["protocol"] !== 1) return null;
  const pid = obj["pid"];
  if (typeof pid !== "number" || !Number.isInteger(pid) || pid <= 0) return null;
  const version = typeof obj["version"] === "string" ? sanitizeToken(obj["version"], 64) : "";
  const rawFeatures = Array.isArray(obj["features"]) ? obj["features"] : [];
  const features = rawFeatures
    .filter((item): item is string => typeof item === "string")
    .map((item) => sanitizeToken(item, 48))
    .filter((item) => item.length > 0);
  const bundleId = typeof obj["bundleId"] === "string" ? sanitizeToken(obj["bundleId"], 128) : undefined;
  const platform = typeof obj["platform"] === "string" ? sanitizeToken(obj["platform"], 32) : undefined;
  return {
    protocol: 1,
    pid,
    ...(bundleId ? { bundleId } : {}),
    ...(platform ? { platform } : {}),
    version,
    features,
  };
}

/**
 * Classifies a helper grant/readiness read so the UI and host NEVER conflate
 * "Helper did not answer" with "Missing Accessibility / Screen Recording permission".
 */
export function classifyHelperGrantRead(
  snapshot: HelperGrantSnapshot | null,
  helperError?: string,
): HelperReadinessClassification {
  if (!snapshot) {
    const detail = helperError ? sanitizeToken(helperError, 160) : "";
    return {
      kind: "helper_unanswered",
      summary: detail ? `Helper did not answer (${detail})` : "Helper did not answer",
      missingPermissions: [],
      needsRestart: false,
    };
  }
  if (snapshot.statusCode === "driver_missing" || snapshot.statusCode === "driver_untrusted") {
    return {
      kind: "driver_unavailable",
      summary: snapshot.diagnosticReason
        ? sanitizeToken(snapshot.diagnosticReason, 160)
        : "Computer use driver is unavailable",
      missingPermissions: [],
      needsRestart: false,
    };
  }
  if (snapshot.screenLocked) {
    return {
      kind: "screen_locked",
      summary: "Screen locked",
      missingPermissions: [],
      needsRestart: false,
    };
  }
  if (snapshot.secureDesktop) {
    return {
      kind: "secure_desktop",
      summary: "Waiting on Windows security prompt",
      missingPermissions: [],
      needsRestart: false,
    };
  }
  const missing: ("accessibility" | "screen-recording")[] = [];
  if (!snapshot.accessibility) missing.push("accessibility");
  if (!snapshot.screenRecording) missing.push("screen-recording");
  if (missing.length > 0) {
    const labels = missing.map((p) => (p === "accessibility" ? "Accessibility" : "Screen Recording"));
    return {
      kind: "missing_permission",
      summary: `Missing ${labels.join(" / ")} permission`,
      missingPermissions: missing,
      needsRestart: false,
    };
  }
  return {
    kind: "ready",
    summary: "Ready",
    missingPermissions: [],
    needsRestart: false,
  };
}

/**
 * Formats a concise, secret-free diagnostic line for grant reads (never includes process argv,
 * tokens, or environment values).
 */
export function formatGrantReadLog(
  bundleId: string,
  classification: HelperReadinessClassification,
  snapshot: HelperGrantSnapshot | null,
): string {
  const safeBundle = sanitizeToken(bundleId || "unknown", 128);
  if (!snapshot) {
    return `cua-grant-read bundle=${safeBundle} kind=${classification.kind} summary="${sanitizeToken(classification.summary, 160)}"`;
  }
  const waited = typeof snapshot.waitedMs === "number" && Number.isFinite(snapshot.waitedMs)
    ? Math.max(0, Math.round(snapshot.waitedMs))
    : 0;
  return [
    "cua-grant-read",
    `bundle=${safeBundle}`,
    `kind=${classification.kind}`,
    `accessibility=${snapshot.accessibility}`,
    `screenRecording=${snapshot.screenRecording}`,
    `waitedMs=${waited}`,
  ].join(" ");
}

export type MacHelperArch = "arm64" | "x86_64" | "universal";
export type MacHelperChannel = "dev" | "nightly" | "stable";

export interface MacHelperBuildPlan {
  readonly channel: MacHelperChannel;
  readonly arch: MacHelperArch;
  readonly identity?: string;
  readonly adHoc?: boolean;
}

/**
 * Builds deterministic CLI arguments for `scripts/build-computer-use-helper.sh`, enforcing
 * dev-only ad-hoc signing and valid target architectures (`arm64`, `x86_64`, or `universal`).
 */
export function planMacHelperBuildArgs(plan: MacHelperBuildPlan): readonly string[] {
  if (plan.adHoc && plan.channel !== "dev") {
    throw new Error(`Ad-hoc signing is dev-only and cannot be used for channel "${plan.channel}".`);
  }
  if (plan.adHoc && plan.identity) {
    throw new Error("Cannot combine adHoc with an explicit signing identity.");
  }
  const args: string[] = ["--channel", plan.channel, "--arch", plan.arch];
  if (plan.adHoc) {
    args.push("--ad-hoc");
  } else if (plan.identity) {
    const cleanIdentity = sanitizeToken(plan.identity, 160);
    if (!cleanIdentity) throw new Error("Signing identity must not be blank.");
    args.push("--identity", cleanIdentity);
  }
  return args;
}
