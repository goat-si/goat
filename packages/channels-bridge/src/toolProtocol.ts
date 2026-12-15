import type { AuthRuntime } from "./auth.ts";
import { isRecord } from "./crypto.ts";
import { BridgeError } from "./types.ts";

export type Fields = Record<string, unknown>;

export function invalid(): never {
  throw new BridgeError(400, "invalid_tool_request", "Invalid channel tool operation or arguments");
}

export function only(fields: Fields, ...allowed: string[]): void {
  if (Object.keys(fields).some((key) => !allowed.includes(key))) invalid();
}

export function text(value: unknown, max: number): string {
  if (
    typeof value !== "string" ||
    !value.trim() ||
    [...value].length > max ||
    /\p{Cs}/u.test(value)
  )
    invalid();
  return value;
}

export function reaction(value: unknown, discord: boolean): string {
  const emoji = text(value, 64);
  if (discord && /^[a-zA-Z0-9_]{1,32}:[1-9]\d{0,19}$/.test(emoji)) return emoji;
  // A Discord emoji occupies a URL path segment. Never allow dot segments or encoded separators.
  if (!/^[\p{Emoji}\p{Emoji_Component}]+$/u.test(emoji) || /^[0-9#*]+$/.test(emoji)) invalid();
  return emoji;
}

export function upstreamFailure(status = 502): never {
  throw new BridgeError(
    status >= 400 && status < 500 ? status : 502,
    "channel_tool_upstream_error",
    "Channel provider request failed",
  );
}

export function record(value: unknown): Fields {
  if (!isRecord(value)) upstreamFailure();
  return value;
}

export function rows(value: unknown): Fields[] {
  if (!Array.isArray(value)) upstreamFailure();
  return value.map(record);
}

// Never spread provider objects. Even allowed scalar fields can contain nested data.
export function project(source: Fields, ...keys: string[]): Fields {
  const result: Fields = {};
  for (const key of keys) {
    const value = source[key];
    if (value === undefined) continue;
    if (value !== null && !["string", "number", "boolean"].includes(typeof value))
      upstreamFailure();
    result[key] = value;
  }
  return result;
}

// Only fixed provider URLs constructed by the operation handlers reach this helper.
// In particular, never follow a redirect, retry a write, or expose fetch/JSON errors.
export async function fetchToolResult(
  runtime: AuthRuntime,
  url: string,
  init: RequestInit,
): Promise<unknown> {
  let response: Response;
  try {
    response = await runtime.fetch(url, { ...init, redirect: "manual" });
  } catch {
    upstreamFailure();
  }
  if (!response.ok) upstreamFailure(response.status);
  if (response.status === 204) return undefined;
  try {
    return await response.json();
  } catch {
    upstreamFailure();
  }
}
