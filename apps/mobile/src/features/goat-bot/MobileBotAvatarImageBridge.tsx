import type { EnvironmentId } from "@goat2/contracts";
import type { ReactNode } from "react";
import { useMobileBotAvatarUri } from "./useMobileBotAvatarUri";

/**
 * Resolves a host-managed bot avatar path (`/api/bots/avatars/...`) over Pen on demand.
 * Loaded lazily by `GoatBotFaceAvatar` only when a bot actually has a custom avatar image so
 * default SVG/preset faces stay free of session/connection hooks and native crypto imports.
 */
export function MobileBotAvatarImageBridge(props: {
  readonly environmentId: EnvironmentId;
  readonly avatarImageUrl: string;
  readonly sessionThreadId?: string | null | undefined;
  readonly render: (resolvedUri: string | null) => ReactNode;
}) {
  const resolvedUri = useMobileBotAvatarUri(props.environmentId, props.avatarImageUrl, props.sessionThreadId);
  return props.render(resolvedUri);
}
