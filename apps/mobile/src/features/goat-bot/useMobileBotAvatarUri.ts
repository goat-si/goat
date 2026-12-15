import type { EnvironmentId } from "@goat2/contracts";
import { PEN_HTTP_HOST } from "../../connection/penHttpTunnel";
import { useEnvironmentMediaUri } from "../../lib/environmentMediaUri";
import { directMobileBotAvatarUri, mobileBotAvatarRequestPath } from "./mobileBotAvatarPath";

/** Resolves a bot's custom avatar path (`/api/bots/avatars/...`) over Pen into a displayable local URI. */
export function useMobileBotAvatarUri(
  environmentId: EnvironmentId | null | undefined,
  avatarImageUrl: string | null | undefined,
  sessionThreadId?: string | null,
): string | null {
  const direct = directMobileBotAvatarUri(avatarImageUrl);
  const safePath = direct ? null : mobileBotAvatarRequestPath(avatarImageUrl, sessionThreadId);
  const resolved = useEnvironmentMediaUri(
    safePath && environmentId ? environmentId : null,
    safePath ? `http://${PEN_HTTP_HOST}${safePath}` : "",
    "image",
  );
  if (direct) return direct;
  if (!safePath) return null;
  return resolved.uri;
}
