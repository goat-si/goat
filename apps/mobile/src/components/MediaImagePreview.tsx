import { createContext, useContext, useState } from "react";
import { Platform, Pressable, View } from "react-native";
import ImageViewing from "react-native-image-viewing";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { useSafeGT } from "../i18n/safeGT";
import { useMediaActions } from "../state/mediaActions";
import { AppText } from "./ui/AppText";
import { SymbolView } from "./ui/AppSymbol";
import type { ResolvedFilePreviewSource } from "./FilePreviewModal.types";
import { MediaActionsMenu } from "./MediaActionsMenu";
import { MediaSourceCaption } from "./MediaSourceCaption";

type MediaImagePreviewProps = {
  readonly source: ResolvedFilePreviewSource;
  readonly onRequestClose: () => void;
};

const ImagePreviewContext = createContext<MediaImagePreviewProps | null>(null);

function ImagePreviewHeader(header: { readonly imageIndex: number }) {
  const gt = useSafeGT();
  const props = useContext(ImagePreviewContext);
  const insets = useSafeAreaInsets();
  const gallery = props?.source.gallery ?? (props ? [props.source] : []);
  const source = gallery[header.imageIndex] ?? props?.source;
  const mediaActions = useMediaActions(source?.actionsSource, props?.onRequestClose);
  if (!props || !source) return null;
  const totalCount = gallery.length;
  return (
    <View className="bg-black/70" style={{ paddingTop: insets.top }}>
      <View className="flex-row items-center gap-2 px-3">
        <AppText className="flex-1 text-base text-white" numberOfLines={2}>
          {source.name ?? gt("Image")}
        </AppText>
        {totalCount > 1 ? (
          <View
            accessible
            accessibilityLabel={gt("Image {current} of {total}", {
              current: header.imageIndex + 1,
              total: totalCount,
            })}
            className="rounded-full bg-black/60 px-2.5 py-1"
          >
            <AppText className="text-xs font-goat-medium text-white/90 tabular-nums">
              {`${header.imageIndex + 1} / ${totalCount}`}
            </AppText>
          </View>
        ) : null}
        <MediaActionsMenu media={mediaActions} inModal />
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={gt("Close image")}
          onPress={props.onRequestClose}
          className={
            Platform.OS === "android"
              ? "min-h-[48px] min-w-[48px] items-center justify-center"
              : "min-h-11 min-w-11 items-center justify-center"
          }
        >
          <SymbolView name="xmark" size={20} tintColor="#ffffff" type="monochrome" />
        </Pressable>
      </View>
      <MediaSourceCaption source={mediaActions.title} />
    </View>
  );
}

export function MediaImagePreview(props: MediaImagePreviewProps) {
  const gallery = props.source.gallery ?? [props.source];
  // Freeze imageIndex: react-native-image-viewing remounts the Modal and replays its fade when it changes.
  const [initialIndex] = useState(() =>
    Math.max(
      0,
      gallery.findIndex((item) => item.uri === props.source.uri),
    ),
  );
  return (
    <ImagePreviewContext value={props}>
      <ImageViewing
        images={gallery.map((item) => ({ uri: item.uri }))}
        imageIndex={initialIndex}
        visible
        presentationStyle="fullScreen"
        onRequestClose={props.onRequestClose}
        swipeToCloseEnabled
        doubleTapToZoomEnabled
        HeaderComponent={ImagePreviewHeader}
      />
    </ImagePreviewContext>
  );
}
