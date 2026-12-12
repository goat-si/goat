import { APP_SCHEMES } from "@goat2/client/mobile-app-identity";
import { MOBILE_PAIRING_URL_PARAM } from "@goat2/client/mobile-pairing-link";
import {
  classifyApproveQrPayload,
  type MeshJoinQrPayload,
  type TempWebQrPayload,
} from "@goat2/shared/qrApproval";
import { readHostedPairingRequest } from "@goat2/shared/remote";

import { isPenPairingQrPayload, PEN_PAIRING_QR_SCHEMES } from "../../connection/penRelays";
import { parsePairingUrl } from "./pairing";

export type PenBuildChannel = "dev" | "release";

export interface PenChannelMismatch {
  readonly expectedChannel: PenBuildChannel;
  readonly scannedChannel: PenBuildChannel;
  readonly scannedScheme: string;
}

export type ClassifiedPairingInput =
  | { readonly kind: "empty" }
  | {
      readonly kind: "pen-link";
      readonly payload: string;
      readonly scheme: string;
      readonly channelMismatch: PenChannelMismatch | null;
    }
  | {
      readonly kind: "hub-link";
      readonly pairingUrl: string;
      readonly host: string;
      readonly code: string;
    }
  | { readonly kind: "sas-code"; readonly code: string }
  | { readonly kind: "mesh-join-approve"; readonly payload: MeshJoinQrPayload }
  | { readonly kind: "temp-web-approve"; readonly payload: TempWebQrPayload }
  | {
      readonly kind: "approve-qr-expired";
      readonly target: "mesh" | "web";
      readonly reason: string;
    }
  | { readonly kind: "approve-qr-invalid"; readonly reason: string }
  | {
      readonly kind: "unrecognized";
      readonly reason: "not-goat-qr" | "missing-pen-param" | "non-pairing-url";
    };

const ACCEPTED_PEN_SCHEMES: ReadonlySet<string> = PEN_PAIRING_QR_SCHEMES;

const HUB_WRAPPER_PROTOCOLS: ReadonlySet<string> = new Set([
  ...APP_SCHEMES.map((scheme) => `${scheme}:`),
  "goat:",
  "goat-dev:",
  "goat-preview:",
  "t3code:",
  "t3code-dev:",
  "t3code-preview:",
]);

const BARE_SAS_CODE_PATTERN = /^\d{3} ?\d{3}$/;
const BARE_WRAPPED_PEN_LINK_PATTERN =
  /^["'“”‘’<(\[\s]*([a-z0-9-]+):\/\/pair\?pen=([A-Za-z0-9_\r\n-]+)["'“”‘’>)\],.;!\s]*$/i;
const EMBEDDED_PEN_LINK_PATTERN = /\b([a-z0-9-]+):\/\/pair\?pen=([A-Za-z0-9_-]+)/i;
const EMBEDDED_APP_HUB_LINK_PATTERN =
  /\b([a-z0-9-]+):\/\/pair\?[^\s"'“”‘’<>)\]]+/i;
const EMBEDDED_HTTP_URL_PATTERN = /\bhttps?:\/\/[^\s"'“”‘’<>)\]]+/i;

export function penChannelForVariant(appVariant: unknown): PenBuildChannel | null {
  if (appVariant === "development") return "dev";
  if (appVariant === "production" || appVariant === "preview") return "release";
  return null;
}

export function penChannelForScheme(scheme: string): PenBuildChannel | null {
  const normalized = scheme.toLowerCase();
  if (!ACCEPTED_PEN_SCHEMES.has(normalized)) return null;
  return normalized === "goat2-dev" || normalized === "goat-dev" ? "dev" : "release";
}

function stripOuterDelimiters(raw: string): string {
  return raw
    .trim()
    .replace(/^["'“”‘’<(\[]+/, "")
    .replace(/["'“”‘’>)\],.;!]+$/, "")
    .trim();
}

function tryClassifyHubUrl(
  candidate: string,
): Extract<ClassifiedPairingInput, { readonly kind: "hub-link" }> | null {
  const cleaned = stripOuterDelimiters(candidate);
  if (!cleaned) return null;

  let parsed: URL;
  try {
    parsed = new URL(cleaned);
  } catch {
    return null;
  }

  if (HUB_WRAPPER_PROTOCOLS.has(parsed.protocol.toLowerCase())) {
    const wrapped = parsed.searchParams.get(MOBILE_PAIRING_URL_PARAM)?.trim() ?? "";
    if (!wrapped) return null;
    return tryClassifyHubUrl(wrapped);
  }

  if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
    return null;
  }

  const hosted = readHostedPairingRequest(parsed);
  if (hosted && hosted.token.trim().length > 0) {
    return {
      kind: "hub-link",
      pairingUrl: cleaned,
      host: hosted.host.replace(/\/$/, ""),
      code: hosted.token,
    };
  }

  const { host, code } = parsePairingUrl(cleaned);
  if (host.length > 0 && code.length > 0) {
    return {
      kind: "hub-link",
      pairingUrl: cleaned,
      host,
      code,
    };
  }

  return null;
}

function buildPenClassification(
  schemeRaw: string,
  token: string,
  currentChannel: PenBuildChannel | null,
): Extract<ClassifiedPairingInput, { readonly kind: "pen-link" }> | null {
  const scheme = schemeRaw.toLowerCase();
  const reconstructed = `${scheme}://pair?pen=${token}`;
  if (!isPenPairingQrPayload(reconstructed)) {
    return null;
  }
  const scannedChannel = penChannelForScheme(scheme);
  const channelMismatch =
    currentChannel !== null && scannedChannel !== null && scannedChannel !== currentChannel
      ? {
          expectedChannel: currentChannel,
          scannedChannel,
          scannedScheme: scheme,
        }
      : null;
  return {
    kind: "pen-link",
    payload: reconstructed,
    scheme,
    channelMismatch,
  };
}

/**
 * Classifies QR scan payloads and pasted clipboard text into a validated Pen pairing link,
 * a GOAT 1 hub pairing URL, a bare 6-digit SAS code (wrong field), or a rejected input.
 * Uses only `new URL(...)` inside try/catch to remain strictly Hermes-safe.
 */
export function classifyPairingInput(
  raw: string,
  options?: {
    readonly currentChannel?: PenBuildChannel | null;
    readonly nowMs?: number;
    readonly allowLoopbackWebOriginForTests?: boolean;
  },
): ClassifiedPairingInput {
  const trimmed = raw.trim();
  if (trimmed.length === 0) {
    return { kind: "empty" };
  }

  const currentChannel = options?.currentChannel ?? null;

  // 0. In-app-only QR approval payloads (`goat2-approve:mesh/v1?...`, `goat2-approve:web/v1?...`)
  // and blocked external deep-link approval URLs.
  const approveQr = classifyApproveQrPayload(
    trimmed,
    options?.nowMs,
    options?.allowLoopbackWebOriginForTests === true
      ? { allowLoopbackForTests: true }
      : undefined,
  );
  if (approveQr !== null) {
    switch (approveQr.kind) {
      case "mesh_join":
        return { kind: "mesh-join-approve", payload: approveQr.payload };
      case "temp_web":
        return { kind: "temp-web-approve", payload: approveQr.payload };
      case "expired":
        return {
          kind: "approve-qr-expired",
          target: approveQr.target === "mesh_join" ? "mesh" : "web",
          reason: approveQr.reason,
        };
      case "invalid":
        return { kind: "approve-qr-invalid", reason: approveQr.reason };
    }
  }

  // 1. Bare 6-digit SAS verification code (whole trimmed string only).
  if (BARE_SAS_CODE_PATTERN.test(trimmed)) {
    return { kind: "sas-code", code: trimmed.replace(/\s+/g, "") };
  }

  // 2. Bare Pen link, optionally wrapped in quotes or line-broken across multiple lines.
  const bareWrapped = BARE_WRAPPED_PEN_LINK_PATTERN.exec(trimmed);
  if (bareWrapped?.[1] !== undefined && bareWrapped[2] !== undefined) {
    const compactToken = bareWrapped[2].replace(/[\r\n]+/g, "");
    const pen = buildPenClassification(bareWrapped[1], compactToken, currentChannel);
    if (pen !== null) return pen;
  }

  // 3. Embedded Pen link inside copied prose (stops at first char outside [A-Za-z0-9_-]).
  const embeddedPen = EMBEDDED_PEN_LINK_PATTERN.exec(trimmed);
  if (embeddedPen?.[1] !== undefined && embeddedPen[2] !== undefined) {
    const pen = buildPenClassification(embeddedPen[1], embeddedPen[2], currentChannel);
    if (pen !== null) return pen;
    // Explicit unsupported scheme like t3code://pair?pen=... must not fall through to hub dial.
    return { kind: "unrecognized", reason: "not-goat-qr" };
  }

  // 4. Direct or embedded GOAT 1 hub pairing link (`goat2://pair?pairingUrl=...`, `t3code://pair?pairingUrl=...`, or `https://...#token=...`).
  const directHub = tryClassifyHubUrl(trimmed);
  if (directHub !== null) return directHub;

  const embeddedAppHub = EMBEDDED_APP_HUB_LINK_PATTERN.exec(trimmed);
  if (embeddedAppHub?.[0] !== undefined) {
    const hub = tryClassifyHubUrl(embeddedAppHub[0]);
    if (hub !== null) return hub;
  }

  const embeddedHttp = EMBEDDED_HTTP_URL_PATTERN.exec(trimmed);
  if (embeddedHttp?.[0] !== undefined) {
    const hub = tryClassifyHubUrl(embeddedHttp[0]);
    if (hub !== null) return hub;
    return { kind: "unrecognized", reason: "non-pairing-url" };
  }

  // 5. Recognized GOAT scheme `pair` link with missing/empty `pen` or `pairingUrl`.
  try {
    const parsed = new URL(stripOuterDelimiters(trimmed));
    const scheme = parsed.protocol.replace(/:$/, "").toLowerCase();
    if (
      (ACCEPTED_PEN_SCHEMES.has(scheme) || HUB_WRAPPER_PROTOCOLS.has(parsed.protocol.toLowerCase())) &&
      parsed.hostname.toLowerCase() === "pair"
    ) {
      return { kind: "unrecognized", reason: "missing-pen-param" };
    }
    if (parsed.protocol === "http:" || parsed.protocol === "https:") {
      return { kind: "unrecognized", reason: "non-pairing-url" };
    }
  } catch {
    // Non-URL text (e.g. WIFI:S:... or arbitrary note)
  }

  return { kind: "unrecognized", reason: "not-goat-qr" };
}
