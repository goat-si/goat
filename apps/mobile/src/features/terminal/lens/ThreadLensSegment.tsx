import type { MobileLens } from "@goat2/client";
import { Pressable, ScrollView, View } from "react-native";

import { AppText as Text } from "../../../components/ui/AppText";
import { SymbolView } from "../../../components/ui/AppSymbol";
import { useSafeGT } from "../../../i18n/safeGT";
import { useAppearancePreferences } from "../../settings/appearance/AppearancePreferencesProvider";

export const LENS_SEGMENT_HEIGHT = 32;
/** Space the segment row takes above the lens content. */
export const LENS_SEGMENT_ROW_HEIGHT = LENS_SEGMENT_HEIGHT + 12;

export interface LensPickerItem {
  readonly terminalId: string;
  readonly label: string;
  readonly ended: boolean;
}

/**
 * The thread's one-tap lens toggle (Part 7 MUX-4): a monochrome [chat | terminal] segment. On the terminal side with two
 * or more terminals, a 32pt Terminal Picker Pill lists them (long press: close or restart) with [+] for a new one.
 */
export function ThreadLensSegment(props: {
  readonly lens: MobileLens;
  readonly terminalCount: number;
  readonly onSelect: (lens: MobileLens) => void;
  readonly picker: {
    readonly visible: boolean;
    readonly items: ReadonlyArray<LensPickerItem>;
    readonly activeTerminalId: string | null;
    readonly canCreate: boolean;
    readonly onSelect: (terminalId: string) => void;
    readonly onCreate: () => void;
    readonly onLongPress: (terminalId: string) => void;
  };
}) {
  const gt = useSafeGT();
  const { themeVariables } = useAppearancePreferences();
  const ink = themeVariables["--color-foreground"];
  const surface = themeVariables["--color-card"];
  const border = themeVariables["--color-border"];
  const muted = themeVariables["--color-foreground-muted"];
  const segment = (lens: MobileLens) => {
    const selected = props.lens === lens;
    return (
      <Pressable
        key={lens}
        testID={"thread-lens-" + lens}
        accessibilityRole="tab"
        accessibilityState={{ selected }}
        accessibilityLabel={lens === "chat" ? gt("Chat") : gt("Terminal")}
        onPress={() => props.onSelect(lens)}
        hitSlop={6}
        style={{
          minWidth: 44,
          height: LENS_SEGMENT_HEIGHT - 4,
          paddingHorizontal: 10,
          flexDirection: "row",
          gap: 4,
          alignItems: "center",
          justifyContent: "center",
          borderRadius: (LENS_SEGMENT_HEIGHT - 4) / 2,
          backgroundColor: selected ? ink : "transparent",
        }}
      >
        <SymbolView
          name={lens === "chat" ? { ios: "bubble.left", android: "chat_bubble" } : { ios: "terminal", android: "terminal" }}
          size={15}
          tintColor={selected ? surface : ink}
          type="monochrome"
        />
        {lens === "terminal" && props.terminalCount > 0 ? (
          <Text
            testID="thread-lens-count"
            style={{ color: selected ? surface : muted, fontSize: 12, fontVariant: ["tabular-nums"] }}
          >
            {String(props.terminalCount)}
          </Text>
        ) : null}
      </Pressable>
    );
  };
  return (
    <View
      pointerEvents="box-none"
      style={{ height: LENS_SEGMENT_ROW_HEIGHT, flexDirection: "row", alignItems: "center", gap: 8, paddingHorizontal: 12 }}
    >
      <View
        accessibilityRole="tablist"
        accessibilityLabel={gt("Thread view")}
        style={{
          height: LENS_SEGMENT_HEIGHT,
          flexDirection: "row",
          alignItems: "center",
          padding: 2,
          borderRadius: LENS_SEGMENT_HEIGHT / 2,
          borderWidth: 1,
          borderColor: border,
          backgroundColor: surface,
        }}
      >
        {segment("chat")}
        {segment("terminal")}
      </View>
      {props.lens === "terminal" && props.picker.visible ? (
        <ScrollView
          horizontal
          showsHorizontalScrollIndicator={false}
          style={{ flex: 1 }}
          contentContainerStyle={{ alignItems: "center", gap: 4 }}
          accessibilityRole="tablist"
          accessibilityLabel={gt("Terminals")}
        >
          {props.picker.items.map((item) => {
            const selected = item.terminalId === props.picker.activeTerminalId;
            return (
              <Pressable
                key={item.terminalId}
                testID={"thread-lens-terminal-" + item.terminalId}
                accessibilityRole="tab"
                accessibilityState={{ selected }}
                accessibilityLabel={item.ended ? gt("{name}, exited", { name: item.label }) : item.label}
                accessibilityHint={gt("Long press to close or restart")}
                onPress={() => props.picker.onSelect(item.terminalId)}
                onLongPress={() => props.picker.onLongPress(item.terminalId)}
                style={{
                  height: LENS_SEGMENT_HEIGHT,
                  minWidth: 44,
                  maxWidth: 160,
                  paddingHorizontal: 12,
                  justifyContent: "center",
                  borderRadius: LENS_SEGMENT_HEIGHT / 2,
                  borderWidth: 1,
                  borderColor: selected ? ink : border,
                  backgroundColor: surface,
                }}
              >
                <Text numberOfLines={1} style={{ color: item.ended ? muted : ink, fontSize: 13 }}>
                  {item.label}
                </Text>
              </Pressable>
            );
          })}
          {props.picker.canCreate ? (
            <Pressable
              testID="thread-lens-new-terminal"
              accessibilityRole="button"
              accessibilityLabel={gt("New terminal")}
              onPress={props.picker.onCreate}
              style={{
                width: 44,
                height: LENS_SEGMENT_HEIGHT,
                alignItems: "center",
                justifyContent: "center",
                borderRadius: LENS_SEGMENT_HEIGHT / 2,
                borderWidth: 1,
                borderColor: border,
                backgroundColor: surface,
              }}
            >
              <SymbolView name="plus" size={14} tintColor={ink} type="monochrome" />
            </Pressable>
          ) : null}
        </ScrollView>
      ) : null}
    </View>
  );
}
