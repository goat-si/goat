import { useState } from "react";
import { Pressable, TextInput, View } from "react-native";

import type { SearchFieldProps } from "./SearchField";
import { SymbolView } from "./AppSymbol";
import { useAndroidControlSizing } from "./useAndroidControlSizing";

export type { SearchFieldProps };

/**
 * Width threshold below which Android search fields drop the decorative leading magnifier and
 * tighten horizontal padding so narrow 204dp compact sidebars retain readable input width even
 * when `baseFontSize` scales icons up (e.g. 22px -> 1.375x).
 */
export const ANDROID_COMPACT_SEARCH_FIELD_WIDTH = 148;

export function SearchField({
  inputRef,
  autoFocus = true,
  accessibilityLabel,
  clearAccessibilityLabel,
  placeholder,
  value,
  onChangeText,
}: SearchFieldProps) {
  const { scale, mediumIconSize } = useAndroidControlSizing();
  const [compact, setCompact] = useState(false);
  const iconSize = compact ? Math.min(mediumIconSize, 18) : mediumIconSize;
  const clearHitSlop = Math.max(15, Math.ceil((48 - iconSize) / 2));
  const paddingHorizontal = compact ? 6 : 10.5 * scale;
  const gap = compact ? 4 : 7 * scale;

  return (
    <View
      onLayout={(event) => {
        const width = event.nativeEvent.layout.width;
        if (width <= 0) return;
        const nextCompact = width < ANDROID_COMPACT_SEARCH_FIELD_WIDTH;
        setCompact((previous) => (previous === nextCompact ? previous : nextCompact));
      }}
      className="min-w-0 flex-1 flex-row items-center rounded-full border border-input-border bg-input"
      style={{
        minHeight: Math.max(48, 42 * scale),
        gap,
        paddingHorizontal,
      }}
    >
      {compact ? null : (
        <SymbolView
          name="magnifyingglass"
          size={iconSize}
          tintColorClassName="accent-foreground-muted"
        />
      )}
      <TextInput
        ref={inputRef}
        accessibilityLabel={accessibilityLabel}
        autoFocus={autoFocus}
        autoCapitalize="none"
        autoCorrect={false}
        returnKeyType="search"
        placeholder={placeholder}
        placeholderTextColorClassName="accent-placeholder"
        selectionColorClassName="accent-focus/32"
        cursorColorClassName="accent-focus"
        selectionHandleColorClassName="accent-focus"
        underlineColorAndroid="transparent"
        className="min-w-0 flex-1 font-sans text-base text-foreground"
        style={{ paddingVertical: 7 * scale }}
        value={value}
        onChangeText={onChangeText}
      />
      {value.length > 0 ? (
        <Pressable
          accessibilityLabel={clearAccessibilityLabel}
          accessibilityRole="button"
          hitSlop={clearHitSlop}
          onPress={() => {
            onChangeText("");
            inputRef.current?.focus();
          }}
        >
          <SymbolView
            name="xmark.circle.fill"
            size={iconSize}
            tintColorClassName="accent-foreground-muted"
          />
        </Pressable>
      ) : null}
    </View>
  );
}
