/**
 * The Desktop update feed's own trust (issue #4762): packaged Desktop builds take only a feed the release signed, with its
 * channel and a bounded expiry, so a mirror can neither retarget nor replay one forever. The client side is
 * apps/desktop/src/updates/updateIntegrity.ts (createCanonicalManifestPayload, assertSignedFeedFields).
 */
import type { FeedChannel, UpdateFeedManifest } from "./release-types.ts";
import { signEd25519Base64, verifyEd25519Base64 } from "./release-types.ts";

export type SignedDesktopFeedChannel = FeedChannel | "rc" | "canary";
export type SignableDesktopFeedManifest = Omit<UpdateFeedManifest, "channel"> & {
  readonly channel?: SignedDesktopFeedChannel;
};

/** Desktop refuses feeds with expiry further than 400 days ahead (apps/desktop/src/updates/updateIntegrity.ts). */
export const MAX_DESKTOP_FEED_LIFETIME_MS = 400 * 24 * 60 * 60 * 1000;

/**
 * How long a signed Desktop feed stays valid. Desktop refuses an expiry more than 400 days ahead
 * (updateIntegrity.ts MAX_MANIFEST_LIFETIME_MS). A channel that ships nothing for this long needs its feed signed again,
 * or its clients stop seeing updates until the next release.
 */
export const DESKTOP_FEED_LIFETIME_DAYS = 365;

export function desktopFeedExpiresAt(builtAt: string): string {
  const builtMs = Date.parse(builtAt);
  if (!Number.isFinite(builtMs)) throw new Error(`Invalid builtAt for the feed expiry: ${builtAt}`);
  return new Date(builtMs + DESKTOP_FEED_LIFETIME_DAYS * 24 * 60 * 60 * 1000).toISOString();
}

const DESKTOP_FEED_MIN_OS_RE = /^\d+(?:\.\d+){1,3}$/u;

/** Validates an optional dotted numeric minimum OS version (e.g. "13.5" or "13.5.0"). */
export function validateDesktopFeedMinOs(raw: unknown): string {
  if (typeof raw !== "string" || !DESKTOP_FEED_MIN_OS_RE.test(raw.trim())) {
    throw new Error(`Invalid minOs version for the desktop feed: ${String(raw)}`);
  }
  return raw.trim();
}

/** Monotonic positive integer feed serial derived from the release build timestamp (epoch seconds). */
export function desktopFeedSerial(builtAt: string): number {
  const builtMs = Date.parse(builtAt);
  if (!Number.isFinite(builtMs) || builtMs < 1000) throw new Error(`Invalid builtAt for the feed serial: ${builtAt}`);
  return Math.floor(builtMs / 1000);
}

/** Parses a positive safe integer `serial` from a desktop update feed JSON document (returns null if absent). */
export function parseFeedSerialFromJson(rawJson: string | null | undefined): number | null {
  if (rawJson === null || rawJson === undefined || rawJson.trim().length === 0) return null;
  let parsed: unknown;
  try {
    parsed = JSON.parse(rawJson);
  } catch {
    throw new Error("Invalid JSON in desktop update feed while reading monotonic serial.");
  }
  if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
    throw new Error("Desktop update feed JSON must be an object.");
  }
  const serial = (parsed as Record<string, unknown>)["serial"];
  if (serial === undefined) return null;
  if (typeof serial !== "number" || !Number.isSafeInteger(serial) || serial <= 0) {
    throw new Error(`Invalid desktop update feed serial: ${String(serial)}.`);
  }
  return serial;
}

/** Enforces strictly monotonic desktop feed serials so neither promotions nor publish retries regress live clients. */
export function assertMonotonicFeedSerial(input: {
  readonly candidateSerial: number | null;
  readonly liveSerial: number | null;
  readonly channelLabel: string;
}): void {
  if (input.liveSerial === null) return;
  if (input.candidateSerial === null) {
    throw new Error(
      `Refusing ${input.channelLabel} feed without monotonic serial: live feed already carries serial ${input.liveSerial}.`,
    );
  }
  if (input.candidateSerial <= input.liveSerial) {
    throw new Error(
      `Refusing non-monotonic ${input.channelLabel} feed serial ${input.candidateSerial} (live feed serial is ${input.liveSerial}).`,
    );
  }
}

function canonicalJson(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(canonicalJson);
  if (typeof value === "object" && value !== null) {
    const out: Record<string, unknown> = {};
    for (const key of Object.keys(value as Record<string, unknown>).sort()) {
      const child = (value as Record<string, unknown>)[key];
      if (child !== undefined) out[key] = canonicalJson(child);
    }
    return out;
  }
  return value;
}

/**
 * The bytes a Desktop feed signature covers: the feed without its signature fields, object keys sorted at every level,
 * as UTF-8 JSON. It must stay byte-equal to updateIntegrity.ts createCanonicalManifestPayload (desktop-feed.test.ts
 * checks a feed signed here with that function).
 */
export function canonicalDesktopFeedPayload(feed: Readonly<Record<string, unknown>>): Buffer {
  const stripped: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(feed)) {
    if (key === "manifestSignature" || key === "manifestSignatureAlgorithm" || value === undefined) continue;
    stripped[key] = value;
  }
  return Buffer.from(JSON.stringify(canonicalJson(stripped)), "utf8");
}

/** Signs `feed` with the release key and checks the signature against the trusted public keys the release ships. */
export function signDesktopFeed<T extends SignableDesktopFeedManifest>(
  feed: T,
  privateKeyPem: string,
  publicKeysPem: readonly string[],
): T {
  if (feed.minOs !== undefined) validateDesktopFeedMinOs(feed.minOs);
  if (feed.minimumSystemVersion !== undefined) validateDesktopFeedMinOs(feed.minimumSystemVersion);
  for (const artifact of Object.values(feed.platforms)) {
    if (artifact.minOs !== undefined) validateDesktopFeedMinOs(artifact.minOs);
    if (artifact.minimumSystemVersion !== undefined) validateDesktopFeedMinOs(artifact.minimumSystemVersion);
  }
  const canonical = canonicalDesktopFeedPayload(feed as unknown as Record<string, unknown>);
  const manifestSignature = signEd25519Base64(canonical, privateKeyPem);
  if (!publicKeysPem.some((publicKey) => verifyEd25519Base64(canonical, manifestSignature, publicKey))) {
    throw new Error("The desktop feed signature does not verify with the release public key.");
  }
  return { ...feed, manifestSignature, manifestSignatureAlgorithm: "ed25519" };
}
