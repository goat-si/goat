import { goatBotAccent, sameBotColor } from "@goat2/client-runtime/goatBot";
import { COLORS } from "@goat2/bot-face/shapes";
import { Pressable, Text, View } from "react-native";

import { SymbolView } from "../../components/ui/AppSymbol";
import { useSafeGT } from "../../i18n/safeGT";

const OPTIONS: ReadonlyArray<{ readonly name: string; readonly value: string | null }> = [
  { name: "Neutral", value: null },
  ...Object.values(COLORS).map(({ label, hex }) => ({ name: label, value: hex })),
];

/**
 * A member bot's colour as named swatches, the same palette web offers. A check mark marks the
 * chosen one, so it never reads by colour alone.
 */
export function MobileBotColorField(props: {
  readonly value: string | null;
  readonly onChange: (value: string | null) => void;
  readonly disabled?: boolean;
}) {
  const gt = useSafeGT();
  const labels: Record<string, string> = {
    Neutral: gt("Neutral"), Zinc: gt("Zinc"), Slate: gt("Slate"), Stone: gt("Stone"),
    Clay: gt("Clay"), Ember: gt("Ember"), Wheat: gt("Wheat"), Moss: gt("Moss"),
    Glacier: gt("Glacier"), Goat: gt("Goat"), Dusk: gt("Dusk"), Heather: gt("Heather"),
  };
  return (
    <View className="gap-2">
      <Text className="text-foreground">{gt("Color")}</Text>
      <View
        accessibilityRole="radiogroup"
        accessibilityLabel={gt("Bot color")}
        className="flex-row flex-wrap gap-1"
      >
        {OPTIONS.map((option) => {
          const checked = sameBotColor(option.value, props.value);
          const accent =
            option.value === null ? null : goatBotAccent({ role: "member", color: option.value });
          return (
            <Pressable
              key={option.name}
              accessibilityRole="radio"
              accessibilityLabel={labels[option.name] ?? option.name}
              accessibilityState={{ checked, disabled: props.disabled === true }}
              disabled={props.disabled}
              onPress={() => props.onChange(option.value)}
              className="h-11 w-11 items-center justify-center"
            >
              <View
                className={`h-8 w-8 items-center justify-center rounded-full border ${checked ? "border-2 border-foreground" : "border-border"} ${accent ? "" : "bg-goat-person-message"}`}
                style={accent ? { backgroundColor: accent.background } : undefined}
              >
                {checked ? (
                  <SymbolView
                    name="checkmark"
                    size={14}
                    {...(accent
                      ? { tintColor: accent.foreground }
                      : { tintColorClassName: "accent-goat-person-message-foreground" })}
                  />
                ) : null}
              </View>
            </Pressable>
          );
        })}
      </View>
    </View>
  );
}
