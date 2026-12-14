import type { MenuAction } from "@react-native-menu/menu";
import { Platform, Pressable } from "react-native";

import { useAndroidControlSizing } from "../../components/ui/useAndroidControlSizing";
import { SymbolView } from "../../components/ui/AppSymbol";
import { Menu } from "../../components/ui/Menu";
import { useSafeGT } from "../../i18n/safeGT";

/**
 * Runs a + menu choice. The menu calls back from native code, where an error that escapes (thrown or
 * rejected) can reach React Native's fatal handler and close a release build.
 */
function runMenuAction(action: () => Promise<void> | void): void {
  const report = (error: unknown) => console.warn("[composer] attachment action failed", error);
  try {
    void Promise.resolve(action()).catch(report);
  } catch (error) {
    report(error);
  }
}

export function ComposerAttachmentButton(props: {
  readonly disabled?: boolean;
  readonly size?: "regular" | "large";
  readonly persistence?: import("./threadPersistence").PersistenceToggle | undefined;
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
  if (props.persistence) {
    listed.push({
      id: "persistence",
      title: gt("Persistence mode"),
      subtitle: gt("Keeps working on longer tasks in this thread. May use more time and tokens."),
      image: "repeat",
      state: props.persistence.enabled ? "on" : "off",
      attributes: { disabled: props.persistence.disabled },
    });
  }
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
        if (nativeEvent.event === "persistence") {
          if (props.persistence && !props.persistence.disabled) runMenuAction(props.persistence.toggle);
        } else if (nativeEvent.event === "photos") {
          runMenuAction(props.onPickMedia);
        } else if (nativeEvent.event === "camera") {
          runMenuAction(props.onTakePhoto);
        } else if (nativeEvent.event === "files") {
          runMenuAction(props.onPickFiles);
        } else if (nativeEvent.event === "media-studio") {
          const open = props.onOpenMediaStudio;
          if (open) runMenuAction(open);
        }
      }}
    >
      {button}
    </Menu>
  );
}
