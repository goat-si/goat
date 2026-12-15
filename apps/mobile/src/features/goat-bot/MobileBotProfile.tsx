import type { BotProfile } from "@goat2/contracts";
import { goatBotPicture } from "./goatBotAvatarPicture";
import { MobileBotProfileAvatar } from "./MobileBotProfileAvatar";

export { MobileBotProfileSheet } from "./MobileBotProfileSheet";

/** Settings keeps action icons for a text avatar. A preset key is never part of the spoken name. */
export function botProfileRow(bot: BotProfile, action: "person.crop.circle" | "archivebox" | "arrow.uturn.backward") {
  const picture = goatBotPicture(bot.avatar);
  return bot.avatarImageUrl || (bot.avatar && !picture)
    ? { icon: <MobileBotProfileAvatar profile={bot} size={24} />, label: bot.name }
    : { icon: action, label: [picture, bot.name].filter(Boolean).join(" ") };
}
