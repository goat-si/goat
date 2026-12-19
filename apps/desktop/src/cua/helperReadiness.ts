// Structured helper readiness classification, protocol-1 hello parsing, secret-free grant-read
// log formatting, and target-arch macOS helper build argument planning.

export type HelperReadinessKind =
  | "ready"
  | "missing_permission"
  | "helper_unanswered"
  | "screen_locked"
  | "secure_desktop"
  | "session_inactive"
  | "display_unavailable"
  | "driver_unavailable";

export type LinuxDisplayServer = "x11" | "wayland" | "headless" | "unknown";

export interface HelperHelloMessage {
  readonly protocol: 1;
  readonly pid: number;
  readonly bundleId?: string;
  readonly platform?: string;
  readonly displayServer?: string;
  readonly version: string;
  readonly features: readonly string[];
  readonly accessibility?: boolean;
  readonly screenRecording?: boolean;
  readonly inputMonitoring?: boolean;
}

export interface HelperGrantSnapshot {
  readonly accessibility: boolean;
  readonly screenRecording: boolean;
  readonly inputMonitoring?: boolean;
  readonly platform?: string;
  readonly displayServer?: LinuxDisplayServer;
  readonly sessionActive?: boolean;
  readonly portalGranted?: boolean;
  readonly globalEscapeSupported?: boolean;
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

export interface CrossOsReadinessInput {
  readonly platform: NodeJS.Platform;
  readonly env?: Readonly<Record<string, string | undefined>>;
  readonly driverAvailable?: boolean;
  readonly driverDiagnostic?: string | null;
  readonly sessionLocked?: boolean;
  readonly secureDesktop?: boolean;
  readonly sessionActive?: boolean;
  readonly accessibilityGranted?: boolean;
  readonly screenRecordingGranted?: boolean;
  readonly portalGranted?: boolean;
  readonly globalEscapeSupported?: boolean;
}

export interface CrossOsReadinessReport extends HelperReadinessClassification {
  readonly platform: NodeJS.Platform;
  readonly displayServer?: LinuxDisplayServer;
  readonly sessionLocked: boolean;
  readonly globalEscapeSupported: boolean;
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
  const displayServer =
    typeof obj["displayServer"] === "string" ? sanitizeToken(obj["displayServer"], 32) : undefined;
  const accessibility = typeof obj["accessibility"] === "boolean" ? obj["accessibility"] : undefined;
  const screenRecording =
    typeof obj["screenRecording"] === "boolean" ? obj["screenRecording"] : undefined;
  const inputMonitoring =
    typeof obj["inputMonitoring"] === "boolean" ? obj["inputMonitoring"] : undefined;
  return {
    protocol: 1,
    pid,
    ...(bundleId ? { bundleId } : {}),
    ...(platform ? { platform } : {}),
    ...(displayServer ? { displayServer } : {}),
    version,
    features,
    ...(accessibility !== undefined ? { accessibility } : {}),
    ...(screenRecording !== undefined ? { screenRecording } : {}),
    ...(inputMonitoring !== undefined ? { inputMonitoring } : {}),
  };
}

function normalizePlatform(platform: string | undefined): "darwin" | "win32" | "linux" | null {
  if (!platform) return null;
  const lower = platform.trim().toLowerCase();
  if (lower === "darwin" || lower === "macos" || lower === "mac") return "darwin";
  if (lower === "win32" || lower === "windows" || lower === "win") return "win32";
  if (lower === "linux") return "linux";
  return null;
}

export function detectLinuxDisplayServer(
  env: Readonly<Record<string, string | undefined>> = process.env,
): LinuxDisplayServer {
  const sessionType = env["XDG_SESSION_TYPE"]?.trim().toLowerCase() ?? "";
  const hasWayland = Boolean(
    env["WAYLAND_DISPLAY"]?.trim() ||
      env["SWAYSOCK"]?.trim() ||
      env["HYPRLAND_INSTANCE_SIGNATURE"]?.trim() ||
      env["NIRI_SOCKET"]?.trim(),
  );
  const hasX11 = Boolean(env["DISPLAY"]?.trim());
  if (sessionType === "wayland") return "wayland";
  if (sessionType === "x11") return "x11";
  if (hasWayland) return "wayland";
  if (hasX11) return "x11";
  if (sessionType === "tty") return "headless";
  return "headless";
}

const LINUX_DISPLAY_UNAVAILABLE_CODES = new Set([
  "no_display",
  "display_unavailable",
  "dbus_session_unavailable",
  "xdg_runtime_dir_invalid",
  "wayland_session_unsupported",
  "wayland_backend_disabled",
]);

/**
 * Classifies a helper grant/readiness read so the UI and host NEVER conflate
 * "Helper did not answer" with "Missing Accessibility / Screen Recording permission",
 * and never emit macOS TCC permission errors on Windows or Linux.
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
  if (
    snapshot.statusCode === "driver_missing" ||
    snapshot.statusCode === "driver_untrusted" ||
    snapshot.statusCode === "driver_unavailable"
  ) {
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
  if (snapshot.sessionActive === false || snapshot.statusCode === "session_inactive") {
    return {
      kind: "session_inactive",
      summary: "User session is not active",
      missingPermissions: [],
      needsRestart: false,
    };
  }
  if (
    snapshot.displayServer === "headless" ||
    (typeof snapshot.statusCode === "string" && LINUX_DISPLAY_UNAVAILABLE_CODES.has(snapshot.statusCode))
  ) {
    const preserved = snapshot.diagnosticReason?.trim();
    const fallbackByCode: Record<string, string> = {
      no_display: "No graphical desktop session detected",
      display_unavailable: "No graphical desktop session detected",
      dbus_session_unavailable: "D-Bus session bus is unavailable",
      xdg_runtime_dir_invalid: "XDG_RUNTIME_DIR is missing or has unsafe permissions",
      wayland_session_unsupported: "Wayland compositor session is unsupported for computer use",
      wayland_backend_disabled: "Wayland computer use backend is disabled",
    };
    const defaultSummary =
      (typeof snapshot.statusCode === "string" ? fallbackByCode[snapshot.statusCode] : undefined) ??
      "No graphical desktop session detected";
    return {
      kind: "display_unavailable",
      summary: preserved && preserved.length > 0 ? sanitizeToken(preserved, 160) : defaultSummary,
      missingPermissions: [],
      needsRestart: false,
    };
  }

  const normalizedPlatform = normalizePlatform(snapshot.platform);
  if (normalizedPlatform === "linux") {
    if (snapshot.portalGranted === false || snapshot.statusCode === "wayland_portal_denied") {
      return {
        kind: "missing_permission",
        summary: "Wayland RemoteDesktop / ScreenCast portal permission required",
        missingPermissions: ["screen-recording"],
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
  if (normalizedPlatform === "win32") {
    return {
      kind: "ready",
      summary: "Ready",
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
 * Normalizes desktop Computer Use readiness across macOS, Windows, and Linux (X11/Wayland/headless).
 */
export function classifyPlatformReadiness(input: CrossOsReadinessInput): CrossOsReadinessReport {
  const displayServer =
    input.platform === "linux" ? detectLinuxDisplayServer(input.env ?? process.env) : undefined;
  const sessionLocked = input.sessionLocked === true;
  const globalEscapeSupported =
    input.globalEscapeSupported ??
    (input.platform === "darwin" || (input.platform === "linux" && displayServer === "x11"));

  const classification = classifyHelperGrantRead({
    platform: input.platform,
    ...(displayServer !== undefined ? { displayServer } : {}),
    accessibility: input.accessibilityGranted ?? input.platform !== "darwin",
    screenRecording: input.screenRecordingGranted ?? input.platform !== "darwin",
    ...(sessionLocked ? { screenLocked: true } : {}),
    ...(input.secureDesktop ? { secureDesktop: true } : {}),
    ...(input.sessionActive !== undefined ? { sessionActive: input.sessionActive } : {}),
    ...(input.portalGranted !== undefined ? { portalGranted: input.portalGranted } : {}),
    ...(input.driverAvailable === false
      ? {
          statusCode: "driver_unavailable",
          diagnosticReason: input.driverDiagnostic ?? "Computer use driver is unavailable",
        }
      : {}),
  });

  return {
    ...classification,
    platform: input.platform,
    ...(displayServer !== undefined ? { displayServer } : {}),
    sessionLocked,
    globalEscapeSupported,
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
