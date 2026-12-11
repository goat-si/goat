import { sanitizeBotAvatarPath } from "@goat2/bot-face/shapes";
import type { EnvironmentId } from "@goat2/contracts";
import { PEN_HTTP_HOST } from "../../connection/penHttpTunnel";
import { useEnvironmentMediaUri } from "../../lib/environmentMediaUri";

function isDirectLocalUri(value: string): boolean {
  return value.startsWith("file://") || value.startsWith("data:image/");
}

/** Resolves a bot's custom avatar path (`/api/bots/avatars/...`) over Pen into a displayable local URI. */
export function useMobileBotAvatarUri(
  environmentId: EnvironmentId | null | undefined,
  avatarImageUrl: string | null | undefined,
): string | null {
  const trimmed = avatarImageUrl?.trim() ?? "";
  const direct = trimmed !== "" && isDirectLocalUri(trimmed) ? trimmed : null;
  const safePath = direct ? null : sanitizeBotAvatarPath(trimmed);
  const resolved = useEnvironmentMediaUri(
    safePath && environmentId ? environmentId : null,
    safePath ? `http://${PEN_HTTP_HOST}${safePath}` : "",
    "image",
  );
  if (direct) return direct;
  if (!safePath) return null;
  return resolved.uri;
}
