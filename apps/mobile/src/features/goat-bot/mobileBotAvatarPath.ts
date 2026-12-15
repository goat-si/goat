import { decodeRemoteMachineThreadId } from "@goat2/client";
import { sanitizeBotAvatarPath } from "@goat2/bot-face/shapes";

function isDirectLocalUri(value: string): boolean {
  return value.startsWith("file://") || value.startsWith("data:image/");
}

/** Returns a direct local/data URI when no Pen resolution is needed, else null. */
export function directMobileBotAvatarUri(avatarImageUrl: string | null | undefined): string | null {
  const trimmed = avatarImageUrl?.trim() ?? "";
  return trimmed !== "" && isDirectLocalUri(trimmed) ? trimmed : null;
}

/** Pure check (no hooks or native imports) for whether a bot has a direct or host-managed custom avatar image. */
export function hasMobileBotAvatarImage(avatarImageUrl: string | null | undefined): boolean {
  return (
    directMobileBotAvatarUri(avatarImageUrl) !== null ||
    sanitizeBotAvatarPath(avatarImageUrl) !== null
  );
}

/** Only a validated avatar path and the roster's encoded session may select an asset and peer. */
export function mobileBotAvatarRequestPath(value: string | null | undefined, sessionThreadId?: string | null) {
  const path = sanitizeBotAvatarPath(value);
  if (!path) return null;
  const owner = sessionThreadId ? decodeRemoteMachineThreadId(sessionThreadId)?.nodeId : undefined;
  return owner ? `${path}?machine=${encodeURIComponent(owner)}` : path;
}
