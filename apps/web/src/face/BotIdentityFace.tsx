import { faceFromId } from "@goat2/bot-face";
import type { BotIdentity } from "../host/botIdentity.ts";
import { StillBotFace } from "./BotFaceV1.tsx";

/** The still face of a resolved bot. One whose profile lives on another machine gets the face its id gives it there. */
export function BotIdentityFace(props: { readonly bot: Pick<BotIdentity, "botId" | "face" | "role">; readonly size: number; readonly className?: string }) {
  return (
    <StillBotFace
      face={props.bot.face ?? faceFromId(props.bot.botId)}
      main={props.bot.role === "main"}
      size={props.size}
      className={props.className}
    />
  );
}
