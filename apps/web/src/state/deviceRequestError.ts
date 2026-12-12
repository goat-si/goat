// A failed /api/device/* request (state/device.ts deviceHttpRequest) as a typed error. The message stays the
// host's public text; a physical iPhone and iPad discovery failure also keeps the recovery id the host
// names (issue 5564: `recovery` in the 503 body, `details.recovery` over Pen 2). Only allowlisted ids pass.
import * as Cause from "effect/Cause";

/** Recovery steps a host may name for physical iPhone and iPad discovery; any other value is ignored. */
export const PHYSICAL_IOS_RECOVERIES = ["usbmuxd_unreachable"] as const;
export type PhysicalIosRecovery = (typeof PHYSICAL_IOS_RECOVERIES)[number];

export function parsePhysicalIosRecovery(value: unknown): PhysicalIosRecovery | null {
  return PHYSICAL_IOS_RECOVERIES.find((id) => id === value) ?? null;
}

export class DeviceRequestError extends Error {
  readonly status: number;
  readonly code: string | null;
  readonly recovery: PhysicalIosRecovery | null;

  constructor(message: string, status: number, code: string | null, recovery: PhysicalIosRecovery | null) {
    super(message);
    this.name = "DeviceRequestError";
    this.status = status;
    this.code = code;
    this.recovery = recovery;
  }
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function nonEmpty(value: unknown): string | null {
  return typeof value === "string" && value.trim().length > 0 ? value : null;
}

/** Reads a failed response once: `error` or `message` (else the plain text, else the status line), `code`, `recovery`. */
export async function readDeviceRequestError(response: Response): Promise<DeviceRequestError> {
  const fallback = `${response.status} ${response.statusText}`.trim() || "Device request failed.";
  let text = "";
  try {
    text = await response.text();
  } catch {
    return new DeviceRequestError(fallback, response.status, null, null);
  }
  if (!text) return new DeviceRequestError(fallback, response.status, null, null);
  let parsed: unknown = null;
  try {
    parsed = JSON.parse(text);
  } catch {
    // Plain-text error body.
  }
  if (isRecord(parsed)) {
    const message = nonEmpty(parsed.error) ?? nonEmpty(parsed.message) ?? (text.trim() || fallback);
    return new DeviceRequestError(message, response.status, nonEmpty(parsed.code), parsePhysicalIosRecovery(parsed.recovery));
  }
  return new DeviceRequestError(text.trim() || fallback, response.status, null, null);
}

/** The recovery id of a failed device command on this machine, or null. */
export function physicalIosRecoveryOf(cause: Cause.Cause<unknown>): PhysicalIosRecovery | null {
  const error = Cause.isCause(cause) ? Cause.squash(cause) : cause;
  return error instanceof DeviceRequestError ? error.recovery : null;
}

/** The recovery id another machine names in a failed `device_settings` reply (`CommandError.details`), or null. */
export function physicalIosRecoveryFromDetails(details: unknown): PhysicalIosRecovery | null {
  return isRecord(details) ? parsePhysicalIosRecovery(details.recovery) : null;
}
