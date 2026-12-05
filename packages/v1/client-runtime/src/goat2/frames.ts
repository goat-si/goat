// Narrow the generated unions as apps/web/src/host/wire.ts does.
export type { ClientFrame, HostFrame, CommandError, CommandValue, CardCursor, ThreadCursor } from "@goat2/contracts-rs";
import type { ClientFrame, HostFrame } from "@goat2/contracts-rs";
export type FrameOf<U, T extends string> = Extract<U, { type: T }>;
export type CommandFrame = Extract<ClientFrame, { clientRequestId: string }>;
export type CommandBody = CommandFrame extends infer F ? F extends CommandFrame ? Omit<F, "reqId" | "clientRequestId"> : never : never;
export type ReadFrame = Extract<ClientFrame, { type: "read_page" | "vcs_commits" | "vcs_diff" | "vcs_patch" | "vcs_diff_file_contents" }>;
export type ReadBody = ReadFrame extends infer F ? F extends ReadFrame ? Omit<F, "reqId"> : never : never;
export type SubscribeFrame = Extract<ClientFrame, { type: `subscribe_${string}` }>;
export type SubscribeBody = SubscribeFrame extends infer F ? F extends SubscribeFrame ? Omit<F, "subId"> : never : never;


// The generated HostFrame variant (lane C, goat2 b50a725e173; crates/goat2-contracts/src/subscribe.rs PhoneHello).
export type PhoneHello = FrameOf<HostFrame, "phone_hello">;

// The host's serde rules, which the JSON Schema only approximates (lane C): machine::valid_id for environmentId,
// machine::clean for label (trimmed of ECMAScript whitespace, then 1..=256 UTF-16 units, no Cc control, no
// U+2028/2029), phone::read_phone_id for phoneId, and minProtocolVersion <= protocolVersion.
const MACHINE_ID = /^[A-Za-z0-9][A-Za-z0-9._-]*$/;
const PHONE_ID = /^[a-z2-7]{26}$/;
const PHONE_SCOPE = /^[a-z][a-z0-9:_-]{1,62}[a-z0-9_-]$/;
const MAX_PHONE_SCOPES = 64;
const CONTROL = /[\u0000-\u001f\u007f-\u009f\u2028\u2029]/;
const cleanText = (value: unknown): string | undefined => {
  if (typeof value !== "string") return undefined;
  const text = value.trim();
  return text.length === 0 || text.length > 256 || CONTROL.test(text) ? undefined : text;
};
const u32 = (value: unknown): value is number => Number.isInteger(value) && (value as number) >= 0 && (value as number) <= 0xffffffff;
const isValidPhoneScope = (value: unknown): value is string =>
  typeof value === "string" && value.includes(":") && PHONE_SCOPE.test(value);
export function decodePhoneHello(value: unknown): PhoneHello | undefined {
  if (!value || typeof value !== "object" || Array.isArray(value)) return undefined;
  const v = value as Record<string, unknown>;
  if (v.type !== "phone_hello") return undefined;
  if (typeof v.environmentId !== "string" || v.environmentId.length > 256 || !MACHINE_ID.test(v.environmentId)) return undefined;
  if (typeof v.phoneId !== "string" || !PHONE_ID.test(v.phoneId)) return undefined;
  const label = cleanText(v.label);
  if (label === undefined) return undefined;
  const h = v.hello;
  if (!h || typeof h !== "object" || Array.isArray(h)) return undefined;
  const hello = h as Record<string, unknown>;
  const hostVersion = cleanText(hello.hostVersion);
  if (!u32(hello.protocolVersion) || !u32(hello.minProtocolVersion) || hello.minProtocolVersion > hello.protocolVersion || hostVersion === undefined) return undefined;
  if (!Array.isArray(hello.capabilities) || !hello.capabilities.every((c) => typeof c === "string")) return undefined;
  let trustLevel: "owner" | undefined;
  if ("trustLevel" in v) {
    if (v.trustLevel !== "owner") return undefined;
    trustLevel = v.trustLevel;
  }
  let scopes: Array<string> | undefined;
  if ("scopes" in v) {
    if (!Array.isArray(v.scopes) || v.scopes.length > MAX_PHONE_SCOPES) return undefined;
    const seen = new Set<string>();
    const parsed: Array<string> = [];
    for (const entry of v.scopes) {
      if (!isValidPhoneScope(entry) || seen.has(entry)) return undefined;
      seen.add(entry);
      parsed.push(entry);
    }
    scopes = parsed;
  }
  return {
    type: "phone_hello",
    environmentId: v.environmentId,
    label,
    phoneId: v.phoneId,
    hello: {
      protocolVersion: hello.protocolVersion,
      minProtocolVersion: hello.minProtocolVersion,
      capabilities: hello.capabilities as string[],
      hostVersion,
    },
    ...(trustLevel !== undefined ? { trustLevel } : {}),
    ...(scopes !== undefined ? { scopes } : {}),
  };
}
