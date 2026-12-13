import type { EnvironmentId, ThreadId } from "@goat2/contracts";
import { lazy, Suspense, useState } from "react";
import { Modal, Pressable, View, type ColorValue } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { SymbolView } from "../../components/ui/AppSymbol";
import { useSafeGT } from "../../i18n/safeGT";
import { useUniwindTheme } from "../../lib/useUniwindTheme";

const Preview = lazy(async () => ({
  default: (await import("../files/FileMarkdownPreview")).FileMarkdownPreview,
}));

interface ResponseProps {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly text: string;
}

export function AssistantReader(props: ResponseProps & { readonly onClose: () => void }) {
  const gt = useSafeGT();
  const theme = useUniwindTheme();
  const insets = useSafeAreaInsets();
  return (
    <Modal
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
        <Suspense fallback={<AppActivityIndicator />}>
          <Preview
            captured
            cwd=""
            relativePath=""
            environmentId={props.environmentId}
            threadId={props.threadId}
            markdown={props.text}
          />
        </Suspense>
      </View>
    </Modal>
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
