// Cross-surface onboarding & connection error classifier + redacted diagnostic report builder.
// Classifies raw error text strictly BEFORE redacting so hostnames, auth schemes, and pairing
// markers stay visible to pattern matching while never leaking into rendered or copied details.

import { redactOnboardingDiagnosticText } from "./redact.ts";

export type OnboardingErrorCode =
  | "camera_denied"
  | "disk_full"
  | "port_busy"
  | "non_solo_mesh_conflict"
  | "wrong_channel_or_version"
  | "machine_unlisted"
  | "stale_or_expired_link"
  | "clock_skew"
  | "captive_portal"
  | "tls_proxy"
  | "offline"
  | "local_network_denied"
  | "firewall_blocked"
  | "dns_or_magicdns"
  | "rate_limited"
  | "forbidden_or_waitlist"
  | "auth_unauthorized"
  | "host_unreachable_or_asleep"
  | "timeout"
  | "os_permission_denied"
  | "interrupted_or_missing_cli"
  | "unknown";

export type OnboardingSurface = "web" | "desktop" | "mobile";

export type OnboardingDiagnosticStage =
  | "install"
  | "auth"
  | "identity"
  | "providers"
  | "connection"
  | "pairing"
  | "checklist"
  | "settings";

export interface OnboardingErrorContext {
  readonly deviceOnline?: boolean | undefined;
  readonly platform?: "macos" | "ios" | "android" | "windows" | "linux" | "web" | undefined;
  readonly stage?: OnboardingDiagnosticStage | undefined;
}

export interface OnboardingErrorClassification {
  readonly code: OnboardingErrorCode;
  readonly retryable: boolean;
  readonly redactedDetail: string;
}

export interface OnboardingDiagnosticsInput {
  readonly error: unknown;
  readonly surface: OnboardingSurface;
  readonly stage: OnboardingDiagnosticStage;
  readonly timestampIso?: string | undefined;
  readonly appVersion?: string | undefined;
  readonly platform?: OnboardingErrorContext["platform"] | undefined;
  readonly deviceOnline?: boolean | undefined;
  readonly context?: Readonly<Record<string, string | number | boolean | null | undefined>> | undefined;
}

const SECRET_CONTEXT_KEY_RE =
  /(?:token|secret|password|passwd|key|cookie|auth|jwt|invite|pairing|sas|ticket|code|signature|session)/i;

const PRIVATE_OR_LAN_TARGET_RE =
  /(?:\.local\b|\b192\.168\.\d{1,3}\.\d{1,3}\b|\b10\.\d{1,3}\.\d{1,3}\.\d{1,3}\b|\b172\.(?:1[6-9]|2\d|3[01])\.\d{1,3}\.\d{1,3}\b|\b169\.254\.\d{1,3}\.\d{1,3}\b|\bfe80:)/i;

function extractRawErrorText(error: unknown): string {
  if (typeof error === "string") return error;
  if (error instanceof Error) {
    const parts: string[] = [error.message];
    const code = (error as { readonly code?: unknown }).code;
    if (typeof code === "string" && code && !error.message.includes(code)) {
      parts.unshift(code);
    }
    const cause = (error as { readonly cause?: unknown }).cause;
    if (cause instanceof Error && cause.message && cause.message !== error.message) {
      parts.push(cause.message);
    } else if (typeof cause === "string" && cause && cause !== error.message) {
      parts.push(cause);
    }
    return parts.filter(Boolean).join(": ");
  }
  if (error && typeof error === "object") {
    const record = error as Record<string, unknown>;
    const parts: string[] = [];
    for (const field of ["code", "reason", "error", "message", "detail"]) {
      const val = record[field];
      if (typeof val === "string" && val.trim()) parts.push(val.trim());
      else if (typeof val === "number") parts.push(String(val));
    }
    if (parts.length > 0) return parts.join(": ");
  }
  return "";
}

function classifyRaw(raw: string, context?: OnboardingErrorContext): OnboardingErrorCode {
  const text = raw.trim();

  // 1. Camera permission denied (even if offline)
  if (/(?:camera_denied|avcapture|nscamerausagedescription|camera\s+permission|permission\s+to\s+use\s+the\s+camera)/i.test(text)) {
    return "camera_denied";
  }

  // 2. Disk / storage full. Rust io::Error text names it on every platform ("There is not enough space on the disk." on
  // Windows, "Dis[ck] quota exceeded" for EDQUOT); only ENOSPC's errno 28 is matched by number, because Windows' 112
  // and 39 are EHOSTDOWN and ENOTEMPTY on Linux.
  if (/(?:\bENOSPC\b|\bEDQUOT\b|QuotaExceededError|SQLITE_FULL|no space left on device|disk full|insufficient storage|not enough space on the disk|dis[ck] quota exceeded|os error 28\b)/i.test(text)) {
    return "disk_full";
  }

  // 3. Port already in use
  if (/(?:\bEADDRINUSE\b|address already in use|port is already in use|os error (?:48|98|10048)\b|WSAEADDRINUSE)/i.test(text)) {
    return "port_busy";
  }

  // 4. Non-solo mesh conflict
  if (/(?:already in a mesh|already belongs to (?:another )?mesh|non-solo|mesh conflict|home voter conflict|different mesh|already paired to another|already joined another)/i.test(text)) {
    return "non_solo_mesh_conflict";
  }

  // 5. Wrong app channel / incompatible protocol or version
  if (/(?:remote_outdated|channel mismatch|wrong channel|client not supported|unsupported protocol|protocol version|incompatible version|version mismatch|update goat|older goat 2|unsupported schema|not as a goat hub|\b426\b.*upgrade)/i.test(text)) {
    return "wrong_channel_or_version";
  }

  // The machine answered that it no longer lists this phone.
  if (/(?:no longer lists this phone|ERR_PEN_UNLISTED)/i.test(text)) {
    return "machine_unlisted";
  }

  // 6. Stale or expired pairing link / QR / invite / SAS / handoff code
  if (/(?:(?:pairing|handoff|invite)\s+(?:token|code|link|qr)\s+(?:expired|invalid|used|already used|not found|revoked|rejected|stale|mismatch)|(?:expired|invalid|stale|revoked|used)\s+(?:pairing|handoff|invite)\s+(?:token|code|link|qr)|invite(?:\s+code)?\s+(?:expired|invalid|used|not found|revoked)|invalid_ticket|ticket\s+(?:expired|used|revoked)|code\s+expired|stale\s+(?:link|deep\s*link|code)|pairing\s+declined|\b4401\b|not_listed|not-listed|not_admitted|rejected the pairing code)/i.test(text)) {
    return "stale_or_expired_link";
  }

  // 7. System clock skew (checked BEFORE tls_proxy so CERT_NOT_YET_VALID / CERT_HAS_EXPIRED classify accurately)
  if (/(?:CERT_NOT_YET_VALID|CERT_HAS_EXPIRED|not yet valid|NotValidYet|clock\s*skew|time\s*skew|device clock|token used before issued|\bnbf\b.*future|timestamp out of range|certificate has expired or is not yet valid)/i.test(text)) {
    return "clock_skew";
  }

  // 8. Captive portal (Wi-Fi login intercept)
  if (/(?:\b511\b|network authentication required|captive\s*portal|wifi\s+hotspot|unexpected token ['"]?<|<!doctype\s+html|<html\b|expected json.*text\/html|text\/html.*json)/i.test(text)) {
    return "captive_portal";
  }

  // 9. TLS / SSL / corporate proxy inspection
  if (/(?:\b407\b|proxy authentication|ERR_PROXY_CONNECTION_FAILED|UNABLE_TO_VERIFY_LEAF_SIGNATURE|SELF_SIGNED_CERT_IN_CHAIN|DEPTH_ZERO_SELF_SIGNED_CERT|ERR_TLS_CERT_ALTNAME_INVALID|ERR_CERT_|CERT_[A-Z_]+|unknown authority|certificate verify failed|ssl handshake|tls handshake|\bx509:|mitm)/i.test(text)) {
    return "tls_proxy";
  }

  // 10. Explicit offline state
  if (
    context?.deviceOnline === false ||
    /(?:ERR_INTERNET_DISCONNECTED|network_offline|phone-offline|network is down|appears to be offline|\bENETDOWN\b|you are offline|this phone is offline)/i.test(text)
  ) {
    return "offline";
  }

  // 11. Local network permission denied (iOS/macOS)
  const isApplePlatform = context?.platform === "ios" || context?.platform === "macos";
  if (
    /(?:local_network_denied|local\s+network\s+permission|NSLocalNetworkUsageDescription|kDNSServiceErr_PolicyDenied|PolicyDenied)/i.test(text) ||
    (/(?:os error 65\b|\bEHOSTUNREACH\b|no route to host)/i.test(text) &&
      (isApplePlatform || PRIVATE_OR_LAN_TARGET_RE.test(text)))
  ) {
    return "local_network_denied";
  }

  // 12. Firewall / router AP isolation / blocked port
  if (/(?:firewall|ap isolation|client isolation|WSAEACCES|connection blocked|blocked by (?:firewall|policy)|port.*filtered|\bEHOSTUNREACH\b|\bENETUNREACH\b|no route to host)/i.test(text)) {
    return "firewall_blocked";
  }

  // 13. DNS / Tailscale MagicDNS resolution failure
  if (/(?:\bENOTFOUND\b|\bEAI_AGAIN\b|\bEAI_NONAME\b|NXDOMAIN|getaddrinfo|ERR_NAME_NOT_RESOLVED|no such host|could not resolve|magicdns|phone-tailnet-off|tailscale.*not (?:running|connected|signed))/i.test(text)) {
    return "dns_or_magicdns";
  }

  // 14. Rate limit / quota throttle
  if (/(?:\b429\b|too many requests|rate[ _-]?limit|over-cap|ErrRelayOverCap|retry-after|quota exceeded)/i.test(text)) {
    return "rate_limited";
  }

  // 15. Forbidden / waitlist / policy block
  if (/(?:\b403\b|\bforbidden\b|waitlist|relayAllowed|early\s*access|invite\s+required|access denied by policy|account\s+suspended)/i.test(text)) {
    return "forbidden_or_waitlist";
  }

  // 16. Authentication / OAuth / session expired
  if (/(?:\b401\b|\bunauthorized\b|unauthenticated|invalid_grant|oauth|session\s+expired|jwt\s+expired|login\s+required|sign-in\s+cancelled|state\s+mismatch|not\s+authenticated|token\s+expired|authentication\s+failed)/i.test(text)) {
    return "auth_unauthorized";
  }

  // 17. Host unreachable / asleep / app not running
  if (/(?:\bECONNREFUSED\b|connection refused|os error (?:61|111)\b|WSAECONNREFUSED|node-offline|machine-offline|goat-not-running|host asleep|host offline|machine is offline|machine is unavailable|remote machine is unavailable|peer offline|no direct path|not connected to the host|isn't connected to a goat host|\b502\b|\b503\b|service unavailable)/i.test(text)) {
    return "host_unreachable_or_asleep";
  }

  // 18. Timeout
  if (/(?:\bETIMEDOUT\b|ESOCKETTIMEDOUT|timed?\s*out|deadline exceeded|AbortError|\b504\b|did not answer in|no answer from the host)/i.test(text)) {
    return "timeout";
  }

  // 19. OS / Keychain / TCC / File permission denied
  if (/(?:\bEACCES\b|\bEPERM\b|os error (?:5|13)\b|permission denied|operation not permitted|accessibility_denied|screen_recording_denied|notification_denied|keychain|errSecAuthFailed|errSecInteractionNotAllowed|\btcc\b)/i.test(text)) {
    return "os_permission_denied";
  }

  // 20. Connection interrupted mid-stream / provider CLI missing
  if (/(?:\bENOENT\b|command not found|not installed|executable not found|cli not found|\bECONNRESET\b|\bEPIPE\b|broken pipe|unexpected eof|socket hang up|connection reset|stream interrupted|lost the connection|\b1006\b)/i.test(text)) {
    return "interrupted_or_missing_cli";
  }

  return "unknown";
}

function isRetryable(code: OnboardingErrorCode): boolean {
  switch (code) {
    case "camera_denied":
    case "disk_full":
    case "port_busy":
    case "non_solo_mesh_conflict":
    case "wrong_channel_or_version":
    case "forbidden_or_waitlist":
    case "os_permission_denied":
      return false;
    default:
      return true;
  }
}

/** Classifies a raw onboarding/connection error before redacting its technical detail. */
export function classifyOnboardingError(
  error: unknown,
  context?: OnboardingErrorContext,
): OnboardingErrorClassification {
  const raw = extractRawErrorText(error);
  const code = classifyRaw(raw, context);
  return {
    code,
    retryable: isRetryable(code),
    redactedDetail: redactOnboardingDiagnosticText(raw),
  };
}

/** Builds a deterministic, secret-free diagnostic text block ready for 1-tap clipboard copy. */
export function formatOnboardingDiagnostics(input: OnboardingDiagnosticsInput): string {
  const classified = classifyOnboardingError(input.error, {
    deviceOnline: input.deviceOnline,
    platform: input.platform,
    stage: input.stage,
  });
  const lines: string[] = [
    "GOAT 2 Onboarding Diagnostics",
    `Category: ${classified.code}`,
    `Surface: ${input.surface}`,
    `Stage: ${input.stage}`,
    `Timestamp: ${input.timestampIso ?? new Date().toISOString()}`,
  ];
  if (input.appVersion) lines.push(`App: ${redactOnboardingDiagnosticText(input.appVersion)}`);
  if (input.platform) lines.push(`Platform: ${input.platform}`);
  if (input.deviceOnline !== undefined) lines.push(`Online: ${input.deviceOnline ? "yes" : "no"}`);

  if (input.context) {
    const pairs: string[] = [];
    for (const key of Object.keys(input.context).sort()) {
      const value = input.context[key];
      if (value === undefined || value === null) continue;
      const safeValue = SECRET_CONTEXT_KEY_RE.test(key)
        ? "[REDACTED]"
        : redactOnboardingDiagnosticText(String(value));
      pairs.push(`${key}=${safeValue}`);
    }
    if (pairs.length > 0) lines.push(`Context: ${pairs.join(", ")}`);
  }

  lines.push(`Detail: ${classified.redactedDetail || "(none)"}`);
  return lines.join("\n");
}
