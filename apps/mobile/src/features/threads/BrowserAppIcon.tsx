import type { EnvironmentId } from "@goat2/contracts";
import { Image as ExpoImage } from "expo-image";
import { useState } from "react";
import type { ColorValue } from "react-native";
import { View } from "react-native";
import {
  SurfaceUseIcon,
  type MobileSurfaceUseKind,
} from "../../components/ui/SurfaceUseIcons";
import { useSurfaceIconUrl } from "../../state/surfaceIconUrl";

export function BrowserAppIcon(props: {
  readonly surface?: MobileSurfaceUseKind;
  readonly size: number;
  readonly color?: ColorValue;
  readonly colorClassName?: string;
  readonly environmentId?: EnvironmentId;
  readonly iconHash?: string | null;
}) {
  const surface = props.surface ?? "computer";
  const realUrl = useSurfaceIconUrl(props.environmentId, props.iconHash);
  const [failedUrl, setFailedUrl] = useState<string | null>(null);
  const [loadedUrl, setLoadedUrl] = useState<string | null>(null);
  const showImage = realUrl !== null && failedUrl !== realUrl;
  const isReady = showImage && loadedUrl === realUrl;

  if (!showImage) {
    return (
      <SurfaceUseIcon
        surface={surface}
        size={props.size}
        color={props.color}
        colorClassName={props.colorClassName}
      />
    );
  }

  return (
    <View
      style={{ width: 16, height: 16 }}
      className="items-center justify-center overflow-hidden rounded-[3px]"
    >
      {!isReady ? (
        <SurfaceUseIcon
          surface={surface}
          size={props.size}
          color={props.color}
          colorClassName={props.colorClassName}
        />
      ) : null}
      <ExpoImage
        source={{ uri: realUrl }}
        contentFit="contain"
        cachePolicy="memory-disk"
        accessible={false}
        style={{
          position: "absolute",
          width: 16,
          height: 16,
          opacity: isReady ? 1 : 0,
        }}
        onLoad={() => setLoadedUrl(realUrl)}
        onError={() => setFailedUrl(realUrl)}
      />
    </View>
  );
}
