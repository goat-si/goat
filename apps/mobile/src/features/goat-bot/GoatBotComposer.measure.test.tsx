import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

// What the composer tells the coding composer's editor hook about the text it holds. The hook keeps
// one row while the text fits the row's slot, by its height and its own width.
type Size = { width: number; height: number };
const seen = vi.hoisted(() => ({
  sizes: [] as Size[],
  input: null as null | ((size: Size) => void),
  text: null as null | ((width: number) => void),
}));
vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Pressable: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  TextInput: (props: {
    onContentSizeChange?: (event: { nativeEvent: { contentSize: Size } }) => void;
  }) => {
    seen.input = (contentSize) => props.onContentSizeChange?.({ nativeEvent: { contentSize } });
    return <textarea aria-label="Message GOAT Bot" />;
  },
  Text: (props: {
    children?: ReactNode;
    onLayout?: (event: { nativeEvent: { layout: { width: number } } }) => void;
  }) => {
    if (props.onLayout)
      seen.text = (width) => props.onLayout?.({ nativeEvent: { layout: { width } } });
    return <span>{props.children}</span>;
  },
}));
vi.mock("react-native-reanimated", () => {
  const chain = { duration: () => chain };
  return {
    default: { View: ({ children }: { children?: ReactNode }) => <div>{children}</div> },
    FadeOut: chain,
  };
});
vi.mock("../../components/ComposerToolbar", () => ({ ComposerActionButton: () => null }));
vi.mock("../threads/ComposerSurface", () => ({
  ComposerSurface: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
}));
vi.mock("../threads/composerVisualConstants", () => ({ COMPOSER_ATTACHMENT_ENTERING: undefined }));
vi.mock("../threads/useCompactComposerEditor", () => ({
  useCompactComposerEditor: () => ({
    isExpanded: false,
    isWide: false,
    containerStyle: {},
    editorStyle: {},
    onRowLayout: () => {},
    onEditorLayout: () => {},
    editorProps: {
      contentInsetVertical: 7,
      scrollEnabled: false,
      onContentSizeChange: (size: Size) => seen.sizes.push(size),
    },
  }),
}));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({ themeVariables: {} }),
}));
vi.mock("../settings/appearance/useScaledTextRole", () => ({
  useComposerTextRole: () => ({ fontSize: 16, lineHeight: 22 }),
}));
vi.mock("../../lib/mobileTheme", () => ({ themeColorWithAlpha: () => "#000" }));
vi.mock("./GoatBotComposerAttachments", () => ({ GoatBotAttachmentStrip: () => null }));
vi.mock("./GoatBotModelPill", () => ({ GoatBotModelPill: () => null }));

import { GoatBotComposer } from "./GoatBotComposer";

it("tells the editor the text's own width, never the native input's frame, so a short line stays in the row", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const root = createRoot(document.createElement("div"));
  await act(async () =>
    root.render(
      <GoatBotComposer
        title="GOAT Bot"
        inputRef={{ current: null }}
        text="Hi"
        onChangeText={() => {}}
        editable
        canSend
        onSend={() => {}}
        plus={null}
        modelMenu={null}
        attachments={[]}
        environmentId={null}
        onRemoveAttachment={() => {}}
        paddingStyle={undefined}
      />,
    ),
  );
  // iOS reports a multiline input's content as wide as the input itself, wider than the slot.
  await act(async () => seen.input?.({ width: 300, height: 22 }));
  await act(async () => seen.text?.(18));
  expect(seen.sizes.at(-1)).toEqual({ width: 18, height: 22 });
  expect(seen.sizes.some((size) => size.width === 300)).toBe(false);
  await act(async () => root.unmount());
});
