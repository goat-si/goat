import type { MenuAction } from "@react-native-menu/menu";
import { Platform, Pressable } from "react-native";

import { useAndroidControlSizing } from "../../components/ui/useAndroidControlSizing";
import { SymbolView } from "../../components/ui/AppSymbol";
import { Menu } from "../../components/ui/Menu";
import { useSafeGT } from "../../i18n/safeGT";

export function ComposerAttachmentButton(props: {
  readonly disabled?: boolean;
  readonly size?: "regular" | "large";
  readonly supportsFiles: boolean;
  readonly onPickMedia: () => Promise<void>;
  readonly onPickFiles: () => Promise<void>;
  readonly onTakePhoto: () => Promise<void>;
  readonly onOpenMediaStudio?: (() => void) | undefined;
}) {
  const gt = useSafeGT();
  const { scale } = useAndroidControlSizing();
  const listed: MenuAction[] = [
    { id: "photos", title: gt("Photo Library"), image: "photo" },
    { id: "camera", title: gt("Take Photo"), image: "camera" },
    ...(props.supportsFiles
      ? [{ id: "files", title: gt("Choose Files"), image: "folder" } satisfies MenuAction]
      : []),
    ...(props.onOpenMediaStudio
      ? [{ id: "media-studio", title: gt("Media Studio"), image: "photo.on.rectangle" } satisfies MenuAction]
      : []),
  ];
  // UIMenu opens upward from the composer's + and then lists its actions bottom-up, so iOS gets them reversed to
  // read Photo Library first from the top, as the Android menu does dropping down.
  const actions = Platform.OS === "ios" ? [...listed].reverse() : listed;
  const button = (
    <Pressable
      accessibilityLabel="Add attachment"
      accessibilityRole="button"
      accessibilityState={{ disabled: props.disabled }}
      className="size-[44px] shrink-0 items-center justify-center rounded-full active:opacity-70 disabled:opacity-50"
      disabled={props.disabled}
    >
      <SymbolView
        name="plus"
        size={Math.round((props.size === "large" ? 26 : 20) * scale)}
        weight="regular"
        tintColorClassName="accent-icon"
        type="monochrome"
      />
    </Pressable>
  );

  if (props.disabled) {
    return button;
  }

  return (
    <Menu
      accessible
      accessibilityLabel="Add attachment"
      accessibilityRole="button"
      actions={actions}
      onPressAction={({ nativeEvent }) => {
        if (nativeEvent.event === "photos") {
          void props.onPickMedia();
        } else if (nativeEvent.event === "camera") {
          void props.onTakePhoto();
        } else if (nativeEvent.event === "files") {
          void props.onPickFiles();
        } else if (nativeEvent.event === "media-studio") {
          props.onOpenMediaStudio?.();
        }
      }}
    >
      {button}
    </Menu>
  );
}
