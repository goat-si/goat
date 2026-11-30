// Narrow the generated unions as apps/web/src/host/wire.ts does.
export type { ClientFrame, HostFrame, CommandError, CommandValue, CardCursor, ThreadCursor } from "@goat2/contracts-rs";
import type { ClientFrame, MeshHello } from "@goat2/contracts-rs";
export type FrameOf<U, T extends string> = Extract<U, { type: T }>;
export type CommandFrame = Extract<ClientFrame, { clientRequestId: string }>;
export type CommandBody = CommandFrame extends infer F ? F extends CommandFrame ? Omit<F, "reqId" | "clientRequestId"> : never : never;
export type ReadFrame = Extract<ClientFrame, { type: "read_page" | "vcs_diff" | "vcs_patch" }>;
export type ReadBody = ReadFrame extends infer F ? F extends ReadFrame ? Omit<F, "reqId"> : never : never;
export type SubscribeFrame = Extract<ClientFrame, { type: `subscribe_${string}` }>;
export type SubscribeBody = SubscribeFrame extends infer F ? F extends SubscribeFrame ? Omit<F, "subId"> : never : never;

// pending lane C contract; replace with the generated HostFrame variant
export type PhoneHello = { type: "phone_hello"; hello: MeshHello; environmentId: string; label: string; phoneId: string };
export function decodePhoneHello(value: unknown): PhoneHello | undefined {
  if (!value || typeof value !== "object" || Array.isArray(value)) return undefined;
  const v = value as Record<string, unknown>;
  const valid = (s: unknown): s is string => typeof s === "string" && s.trim().length > 0 && s.length <= 256;
  if (v.type !== "phone_hello" || !valid(v.environmentId) || !valid(v.label) || !valid(v.phoneId) || !v.hello || typeof v.hello !== "object" || Array.isArray(v.hello)) return undefined;
  const h = v.hello as Record<string, unknown>;
  if (!Number.isSafeInteger(h.protocolVersion) || !Number.isSafeInteger(h.minProtocolVersion) || (h.protocolVersion as number) < 1 || (h.minProtocolVersion as number) < 1 || (h.minProtocolVersion as number) > (h.protocolVersion as number) || !valid(h.hostVersion) || !Array.isArray(h.capabilities) || !h.capabilities.every(valid)) return undefined;
  return { type: "phone_hello", environmentId: v.environmentId, label: v.label, phoneId: v.phoneId, hello: h as MeshHello };
}
