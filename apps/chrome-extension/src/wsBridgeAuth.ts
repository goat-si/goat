// Extension-side Localhost WebSocket Bridge Authentication & Authority Validation.
// Enforces:
// 1. Strict loopback WS `Host` authority validation (`127.0.0.1`, `[::1]`, `localhost` only).
// 2. Non-extension `Origin` HTTP 403 rejection (blocks Cross-Site WebSocket Hijacking).
// 3. Registered extension ID allowlist checked in constant time (fail-closed if empty).

import { constantTimeEqual, validateExtensionId } from "./auth.ts";

const UTF8_ENCODER = new TextEncoder();
const STRICT_PORT_RE = /^[1-9]\d{0,4}$/u;

export type WsHostValidationResult =
  | { readonly ok: true; readonly host: string; readonly port: number | null }
  | { readonly ok: false; readonly status: 403; readonly code: "invalid_ws_host"; readonly message: string };

export type WsOriginValidationResult =
  | { readonly ok: true; readonly extensionId: string; readonly origin: string }
  | {
      readonly ok: false;
      readonly status: 403;
      readonly code: "forbidden_origin" | "unregistered_extension_id";
      readonly message: string;
    };

export type WsUpgradeValidationResult =
  | {
      readonly ok: true;
      readonly host: string;
      readonly port: number | null;
      readonly extensionId: string;
      readonly origin: string;
    }
  | {
      readonly ok: false;
      readonly status: 403;
      readonly code: "invalid_ws_host" | "forbidden_origin" | "unregistered_extension_id";
      readonly message: string;
    };

function rejectHost(message: string): WsHostValidationResult {
  return { ok: false, status: 403, code: "invalid_ws_host", message };
}

function rejectOrigin(
  code: "forbidden_origin" | "unregistered_extension_id",
  message: string,
): WsOriginValidationResult {
  return { ok: false, status: 403, code, message };
}

/**
 * Validate an HTTP/WS `Host` header strictly against canonical loopback authorities:
 * `127.0.0.1[:port]`, `[::1][:port]`, or `localhost[:port]`.
 */
export function validateLoopbackWsHost(
  rawHost: string | undefined,
  expectedPort?: number,
): WsHostValidationResult {
  if (typeof rawHost !== "string") {
    return rejectHost("Missing Host header.");
  }
  if (/[\s\u0000-\u001f\u007f,/@?#\\]/u.test(rawHost)) {
    return rejectHost("Host header contains disallowed characters.");
  }
  const lower = rawHost.toLowerCase();
  if (lower.length === 0) {
    return rejectHost("Empty Host header.");
  }

  let hostPart: string;
  let portPart: string | null = null;
  if (lower.startsWith("[")) {
    const closeIdx = lower.indexOf("]");
    if (closeIdx === -1) {
      return rejectHost("Unclosed IPv6 literal in Host header.");
    }
    hostPart = lower.slice(0, closeIdx + 1);
    const rest = lower.slice(closeIdx + 1);
    if (rest.length > 0) {
      if (!rest.startsWith(":")) {
        return rejectHost("Unexpected suffix after IPv6 Host literal.");
      }
      portPart = rest.slice(1);
    }
  } else {
    const colonIdx = lower.indexOf(":");
    if (colonIdx !== -1) {
      if (lower.indexOf(":", colonIdx + 1) !== -1) {
        return rejectHost("Ambiguous Host authority with multiple colons.");
      }
      hostPart = lower.slice(0, colonIdx);
      portPart = lower.slice(colonIdx + 1);
    } else {
      hostPart = lower;
    }
  }

  if (hostPart !== "127.0.0.1" && hostPart !== "[::1]" && hostPart !== "localhost") {
    return rejectHost(`Non-loopback WS Host authority "${rawHost}" rejected.`);
  }

  let parsedPort: number | null = null;
  if (portPart !== null) {
    if (!STRICT_PORT_RE.test(portPart)) {
      return rejectHost("Invalid WS Host port format.");
    }
    const portNum = Number(portPart);
    if (!Number.isInteger(portNum) || portNum < 1 || portNum > 65535) {
      return rejectHost("WS Host port out of range.");
    }
    parsedPort = portNum;
  }

  if (expectedPort !== undefined && parsedPort !== expectedPort) {
    return rejectHost(`WS Host port mismatch (expected ${expectedPort}).`);
  }

  return { ok: true, host: hostPart, port: parsedPort };
}

function constantTimeInAllowlist(candidateId: string, allowlist: ReadonlySet<string>): boolean {
  const candidateBytes = UTF8_ENCODER.encode(candidateId);
  let matched = false;
  for (const allowed of allowlist) {
    if (!validateExtensionId(allowed)) continue;
    const allowedBytes = UTF8_ENCODER.encode(allowed);
    if (constantTimeEqual(candidateBytes, allowedBytes)) {
      matched = true;
    }
  }
  return matched;
}

/**
 * Validate an HTTP/WS `Origin` header: must be a strict `chrome-extension://<32-[a-p]>` origin
 * (no trailing slash, path, query, port, or uppercase) and its extension ID MUST appear in the
 * non-empty registered extension ID allowlist. Non-extension or unlisted origins fail with 403.
 */
export function validateExtensionWsOrigin(
  rawOrigin: string | undefined,
  allowedExtensionIds: ReadonlySet<string>,
): WsOriginValidationResult {
  if (typeof rawOrigin !== "string" || rawOrigin.length === 0) {
    return rejectOrigin("forbidden_origin", "Missing Origin header.");
  }
  if (/[\s\u0000-\u001f\u007f]/u.test(rawOrigin)) {
    return rejectOrigin("forbidden_origin", "Origin contains disallowed whitespace or control characters.");
  }
  const prefix = "chrome-extension://";
  if (!rawOrigin.startsWith(prefix)) {
    return rejectOrigin("forbidden_origin", `Non-extension Origin "${rawOrigin}" rejected with 403.`);
  }
  const extensionId = rawOrigin.slice(prefix.length);
  if (!validateExtensionId(extensionId)) {
    return rejectOrigin("forbidden_origin", "Malformed chrome-extension Origin rejected with 403.");
  }
  if (allowedExtensionIds.size === 0 || !constantTimeInAllowlist(extensionId, allowedExtensionIds)) {
    return rejectOrigin(
      "unregistered_extension_id",
      `Extension ID "${extensionId}" is not in the registered allowlist.`,
    );
  }
  return { ok: true, extensionId, origin: rawOrigin };
}

/**
 * Validate a complete localhost extension WS upgrade request (`Host` + `Origin` + extension ID allowlist).
 */
export function validateWsBridgeUpgradeRequest(params: {
  readonly host: string | undefined;
  readonly origin: string | undefined;
  readonly expectedPort?: number;
  readonly allowedExtensionIds: ReadonlySet<string>;
}): WsUpgradeValidationResult {
  const hostResult = validateLoopbackWsHost(params.host, params.expectedPort);
  if (!hostResult.ok) {
    return hostResult;
  }
  const originResult = validateExtensionWsOrigin(params.origin, params.allowedExtensionIds);
  if (!originResult.ok) {
    return originResult;
  }
  return {
    ok: true,
    host: hostResult.host,
    port: hostResult.port,
    extensionId: originResult.extensionId,
    origin: originResult.origin,
  };
}

/**
 * Validate an extension-side outbound WebSocket bridge URL (`ws://127.0.0.1:<port>/...`,
 * `ws://[::1]:<port>/...`, or `ws://localhost:<port>/...`).
 */
export function validateLoopbackWsUrl(rawUrl: string): WsHostValidationResult {
  if (/[\s\u0000-\u001f\u007f]/u.test(rawUrl)) {
    return rejectHost("WS URL contains disallowed whitespace or control characters.");
  }
  const match = /^ws:\/\/([^/?#]+)(?:[/?#].*)?$/u.exec(rawUrl);
  if (!match) {
    return rejectHost("WS bridge URL must use ws:// scheme with a strict loopback authority.");
  }
  const rawAuthority = match[1] ?? "";
  const hostRes = validateLoopbackWsHost(rawAuthority);
  if (!hostRes.ok) {
    return hostRes;
  }
  if (hostRes.port === null) {
    return rejectHost("WS bridge URL must specify an explicit loopback port.");
  }
  return hostRes;
}
