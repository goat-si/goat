import type { EnvironmentId } from "@goat2/contracts";
import { lazy, Suspense, useState } from "react";
import { Pressable, ScrollView, View, type ColorValue } from "react-native";
import { AdaptiveSheetContainer } from "../../components/ui/AdaptiveSheetContainer";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { SymbolView } from "../../components/ui/AppSymbol";
import { useSafeGT } from "../../i18n/safeGT";
import { useUniwindTheme } from "../../lib/useUniwindTheme";
import { tryOpenEnvironmentUrl } from "../../lib/openEnvironmentUrl";
import { useMarkdownStyles } from "./threadMarkdownStyles";

// Use the file viewer's native Markdown renderer without bringing workspace
// file resolution or frontmatter masking into an assistant response.
const Preview = lazy(async () => ({
  default: (await import("../../native/SelectableMarkdownText")).SelectableMarkdownText,
}));

interface ResponseProps {
  readonly environmentId: EnvironmentId;
  readonly text: string;
}

export function AssistantReader(props: ResponseProps & { readonly onClose: () => void }) {
  const gt = useSafeGT();
  const theme = useUniwindTheme();
  const insets = useSafeAreaInsets();
  const { assistant } = useMarkdownStyles(theme);
  return (
    <AdaptiveSheetContainer
      kind="document"
      className="flex-1 bg-sheet"
      visible
      presentationStyle="fullScreen"
      animationType="slide"
      onRequestClose={props.onClose}
    >
      <View
        className="flex-1 bg-sheet"
        style={{
          paddingTop: insets.top,
          paddingBottom: insets.bottom,
          paddingLeft: insets.left,
          paddingRight: insets.right,
        }}
      >
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={gt("Close")}
          className="me-2 size-12 items-center justify-center self-end active:opacity-60"
          onPress={props.onClose}
        >
          <SymbolView name="xmark" size={20} tintColor={theme["--color-icon"]} />
        </Pressable>
        <ScrollView className="flex-1" contentContainerClassName="px-5 pb-6">
          <Suspense fallback={<AppActivityIndicator />}>
            <Preview
              markdown={props.text}
              textStyle={assistant.nativeTextStyle}
              preserveSoftBreaks
              onLinkPress={(href) => void tryOpenEnvironmentUrl(props.environmentId, href, "markdown-link")}
            />
          </Suspense>
        </ScrollView>
      </View>
    </AdaptiveSheetContainer>
  );
}

export function ReadResponseButton(
  props: ResponseProps & {
    readonly tintColor: ColorValue;
    readonly buttonSize: number;
    readonly iconSize: number;
  },
) {
  const gt = useSafeGT();
  const [open, setOpen] = useState(false);
  return (
    <>
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={gt("Read", { $context: "Open response reader" })}
        hitSlop={8}
        className="items-center justify-center active:opacity-60"
        style={{ width: props.buttonSize, height: props.buttonSize }}
        onPress={() => setOpen(true)}
      >
        <SymbolView name="book" size={props.iconSize} tintColor={props.tintColor} />
      </Pressable>
      {open ? <AssistantReader {...props} onClose={() => setOpen(false)} /> : null}
    </>
  );
}
