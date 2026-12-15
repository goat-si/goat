import { goatBotAccent, type GoatBotFaceState } from "@goat2/client-runtime/goatBot";
import type { BotProfile, EnvironmentId } from "@goat2/contracts";
import { GoatBotFaceAvatar } from "./GoatBotFace";
import { mobileGoatBotMemberPicture } from "./mobileGoatBotMembers";

type DisplayProfile = Pick<BotProfile, "name" | "role" | "avatar" | "color" | "avatarImageUrl" | "avatarCrop"> &
  Partial<Pick<BotProfile, "environmentId" | "sessionThreadId">>;

/** A retained row has no session. Only its scoped roster supplies the paired computer. */
export function MobileBotProfileAvatar(props: {
  readonly profile: DisplayProfile | null | undefined;
  readonly environmentId?: EnvironmentId | null;
  readonly size: number;
  readonly state?: GoatBotFaceState;
  readonly hideWaitingDot?: boolean;
}) {
  const bot = props.profile;
  return (
    <GoatBotFaceAvatar
      state={props.state ?? "idle"}
      hideWaitingDot={props.hideWaitingDot ?? false}
      size={props.size}
      emoji={bot?.avatar ?? (bot?.role === "member" ? mobileGoatBotMemberPicture(bot) : null)}
      accent={goatBotAccent(bot)}
      avatarEnvironmentId={bot?.environmentId ?? props.environmentId}
      avatarSessionThreadId={bot?.sessionThreadId}
      avatarImageUrl={bot?.avatarImageUrl}
      imageCrop={bot?.avatarCrop}
    />
  );
}
