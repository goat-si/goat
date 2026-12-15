import type { GoatBotAccent, GoatBotFaceInput } from "@goat2/client-runtime/goatBot";
import type { EnvironmentId } from "@goat2/contracts";
import { GoatBotFaceAvatar } from "./GoatBotFace";
import { useMobileGoatBotFace } from "./useMobileGoatBotFace";

export function GoatBotHeroFace(props: {
  readonly activity: GoatBotFaceInput["activity"];
  readonly conversation?: Parameters<typeof useMobileGoatBotFace>[1];
  readonly emoji?: string | null | undefined;
  readonly imageUri?: string | null | undefined;
  readonly avatarSessionThreadId?: string | null | undefined;
  readonly avatarImageUrl?: string | null | undefined;
  readonly avatarEnvironmentId?: EnvironmentId | null | undefined;
  readonly imageCrop?: string | null | undefined;
  readonly accent?: GoatBotAccent | null | undefined;
  readonly size?: number;
}) {
  const face = useMobileGoatBotFace(props.activity, props.conversation);
  return (
    <GoatBotFaceAvatar
      state={face.state}
      size={props.size ?? 96}
      motion={null}
      emoji={props.emoji}
      imageUri={props.imageUri}
      avatarImageUrl={props.avatarImageUrl}
      avatarSessionThreadId={props.avatarSessionThreadId}
      avatarEnvironmentId={props.avatarEnvironmentId}
      imageCrop={props.imageCrop}
      accent={props.accent}
    />
  );
}
