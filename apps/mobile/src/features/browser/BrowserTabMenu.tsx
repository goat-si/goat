import * as Dialog from "../../components/ui/Dialog";
import { useAtomValue } from "@effect/atom-react";
import type { MenuAction } from "@react-native-menu/menu";
import {
  DEFAULT_PREVIEW_ZOOM_FACTOR,
  type EnvironmentId,
  FILL_PREVIEW_VIEWPORT,
  PREVIEW_ZOOM_LEVELS,
  type PreviewAdjustInput,
  type PreviewSessionSnapshot,
  type PreviewViewportSetting,
} from "@goat2/contracts";
import { PREVIEW_VIEWPORT_PRESETS } from "@goat2/client/preview-viewport";
import { Platform } from "react-native";

import { AndroidAnchoredMenu } from "../../components/ui/AndroidAnchoredMenu";
import { ControlPill } from "../../components/ui/ControlPill";
import { Menu } from "../../components/ui/Menu";
import { useSafeGT } from "../../i18n/safeGT";
import { previewEnvironment } from "../../state/preview";
import { useEnvironmentIsGoat2Pen } from "../../state/session";
import { useAtomCommand } from "../../state/use-atom-command";
import { goat2LiveViewInputCommand } from "./useGoat2LiveView";

const APPEARANCES = [
  { id: "system", title: "System" },
  { id: "light", title: "Light" },
  { id: "dark", title: "Dark" },
] as const;

const VIEWPORTS = [
  { id: "fill", title: "Fit to screen", setting: FILL_PREVIEW_VIEWPORT },
  ...(["Phone", "Tablet", "Desktop"] as const).flatMap((category) => {
    const preset = PREVIEW_VIEWPORT_PRESETS.find((candidate) => candidate.category === category);
    if (!preset) return [];
    const setting: PreviewViewportSetting = {
      _tag: "preset",
      presetId: preset.id,
      width: preset.width,
      height: preset.height,
    };
    return [{ id: `preset:${preset.id}`, title: `${category} (${preset.label})`, setting }];
  }),
];

export function BrowserTabMenu({
  environmentId,
  tab,
  streaming,
  onPaste,
  onHardReload,
}: {
  readonly environmentId: EnvironmentId;
  readonly tab: PreviewSessionSnapshot;
  readonly streaming: boolean;
  readonly onPaste?: () => void;
  readonly onHardReload?: () => void;
}) {
  const gt = useSafeGT();
  const isGoat2 = useEnvironmentIsGoat2Pen(environmentId);
  const adjust = useAtomCommand(previewEnvironment.adjust, "browser tab change");
  const resize = useAtomCommand(previewEnvironment.resize, "browser viewport change");
  const close = useAtomCommand(previewEnvironment.close, "browser tab close");
  const sendGoat2Input = useAtomCommand(goat2LiveViewInputCommand, { reportFailure: false });
  const canClose = useAtomValue(previewEnvironment.close.permissionAtom(environmentId));
  const target = { threadId: tab.threadId as PreviewAdjustInput["threadId"], tabId: tab.tabId };
  const colorScheme = tab.colorScheme ?? "system";
  const zoomFactor = tab.zoomFactor ?? DEFAULT_PREVIEW_ZOOM_FACTOR;
  const zoomIndex = PREVIEW_ZOOM_LEVELS.indexOf(zoomFactor);
  const zoomTo = (step: -1 | 1) =>
    PREVIEW_ZOOM_LEVELS[
      Math.min(Math.max((zoomIndex < 0 ? 7 : zoomIndex) + step, 0), PREVIEW_ZOOM_LEVELS.length - 1)
    ] ?? DEFAULT_PREVIEW_ZOOM_FACTOR;
  const viewportId =
    tab.viewport === undefined || tab.viewport._tag === "fill"
      ? "fill"
      : tab.viewport._tag === "preset"
        ? `preset:${tab.viewport.presetId}`
        : "custom";

  const closeAction: MenuAction = {
    id: "close",
    title: "Close tab",
    image: "xmark",
    attributes: { destructive: true, disabled: !canClose },
  };
  const actions: MenuAction[] = [
    ...(onPaste ? [{ id: "paste", title: "Paste", image: "doc.on.clipboard" }] : []),
    { id: "hard-reload", title: "Hard reload", image: "arrow.clockwise.circle" },
    {
      id: "appearance",
      title: "Appearance",
      image: "circle.lefthalf.filled",
      subactions: APPEARANCES.map((option) => ({
        id: `appearance:${option.id}`,
        title: option.title,
        state: option.id === colorScheme ? "on" : "off",
      })),
    },
    {
      id: "zoom",
      title: `Zoom (${Math.round(zoomFactor * 100)}%)`,
      image: "plus.magnifyingglass",
      subactions: [
        { id: "zoom:in", title: "Zoom in", image: "plus.magnifyingglass" },
        { id: "zoom:out", title: "Zoom out", image: "minus.magnifyingglass" },
        { id: "zoom:reset", title: "Actual size", image: "1.magnifyingglass" },
      ],
    },
    {
      id: "viewport",
      title: "Viewport",
      image: "rectangle.and.arrow.up.right.and.arrow.down.left",
      subactions: VIEWPORTS.map((option) => ({
        id: `viewport:${option.id}`,
        title: option.title,
        state: option.id === viewportId ? "on" : "off",
      })),
    },
    {
      id: "site-data",
      title: "Site data",
      image: "trash",
      subactions: [
        { id: "clear:cookies", title: "Clear cookies", attributes: { destructive: true } },
        { id: "clear:cache", title: "Clear cache", attributes: { destructive: true } },
      ],
    },
    closeAction,
  ];

  const goat2Actions: MenuAction[] = [
    ...(onPaste ? [{ id: "paste", title: "Paste", image: "doc.on.clipboard" }] : []),
    { id: "hard-reload", title: "Hard reload", image: "arrow.clockwise.circle" },
  ];

  const run = async (change: Omit<PreviewAdjustInput, "threadId" | "tabId">) => {
    if (isGoat2) return;
    const result = await adjust({ environmentId, input: { ...target, ...change } });
    if (result._tag === "Failure") Dialog.alert("Could not change this browser tab");
  };

  const onAction = (id: string) => {
    if (isGoat2) {
      if (id === "paste") {
        onPaste?.();
        return;
      }
      if (id === "hard-reload") {
        if (onHardReload) {
          onHardReload();
        } else {
          void sendGoat2Input({
            environmentId,
            input: {
              threadId: tab.threadId,
              surface: "browser",
              tabId: tab.tabId,
              event: { type: "reload", ignoreCache: true },
            },
          });
        }
      }
      return;
    }
    if (id === "close") {
      void close({ environmentId, input: target }).then((result) => {
        if (result._tag === "Failure") Dialog.alert("Could not close this browser tab");
      });
      return;
    }
    if (id === "paste") return onPaste?.();
    if (id === "hard-reload") return void run({ hardReload: true });
    if (id === "zoom:in") return void run({ zoomFactor: zoomTo(1) });
    if (id === "zoom:out") return void run({ zoomFactor: zoomTo(-1) });
    if (id === "zoom:reset") return void run({ zoomFactor: DEFAULT_PREVIEW_ZOOM_FACTOR });
    if (id === "clear:cookies") return void run({ clear: "cookies" });
    if (id === "clear:cache") return void run({ clear: "cache" });
    if (id.startsWith("appearance:")) {
      const option = APPEARANCES.find((candidate) => `appearance:${candidate.id}` === id);
      if (option) void run({ colorScheme: option.id });
      return;
    }
    if (id.startsWith("viewport:")) {
      const option = VIEWPORTS.find((candidate) => `viewport:${candidate.id}` === id);
      if (!option) return;
      void resize({ environmentId, input: { ...target, viewport: option.setting } }).then(
        (result) => {
          if (result._tag === "Failure") Dialog.alert(gt("Could not change the viewport"));
        },
      );
    }
  };

  // Remount when streaming changes, so an open menu never keeps offering the other state's actions.
  const menuKey = `${isGoat2 ? "goat2" : "v1"}:${streaming ? "streaming" : "idle"}`;
  const menuActions = isGoat2 ? goat2Actions : streaming ? actions : [closeAction];
  const onPressAction = ({ nativeEvent }: { readonly nativeEvent: { readonly event: string } }) =>
    onAction(nativeEvent.event);
  if (Platform.OS === "android") {
    // On Android the pill is a Compose icon button, the one accessible button, so it opens the menu.
    return (
      <AndroidAnchoredMenu key={menuKey} actions={menuActions} onPressAction={onPressAction}>
        {(open) => (
          <ControlPill
            icon="ellipsis"
            accessibilityLabel={gt("Browser tab options")}
            onPress={open}
          />
        )}
      </AndroidAnchoredMenu>
    );
  }
  return (
    <Menu
      key={menuKey}
      accessible
      accessibilityLabel={gt("Browser tab options")}
      accessibilityRole="button"
      actions={menuActions}
      onPressAction={onPressAction}
    >
      <ControlPill icon="ellipsis" accessibilityLabel={gt("Browser tab options")} />
    </Menu>
  );
}
