import { useState } from "react";
import { Pressable, TextInput, View } from "react-native";

import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";
import { parseLiveViewAddress } from "./liveViewAddress";

/**
 * Address field and Go for a paired phone that may steer the live browser. It starts empty: the
 * live view never shows the page's own URL or title. Host refusals reach the person through the
 * live view's error line, so only local validation is shown here.
 */
export function LiveViewAddressBar({
  enabled,
  onOpen,
}: {
  readonly enabled: boolean;
  readonly onOpen: (url: string) => Promise<{ readonly ok: boolean }>;
}) {
  const gt = useSafeGT();
  const [draft, setDraft] = useState("");
  const [invalid, setInvalid] = useState<string | null>(null);
  const [opening, setOpening] = useState(false);
  const canSubmit = enabled && !opening && draft.trim().length > 0;

  const submit = () => {
    if (!canSubmit) return;
    const address = parseLiveViewAddress(draft);
    if (!address.ok) {
      setInvalid(
        address.reason === "too_long"
          ? gt("This address is too long.")
          : address.reason === "unsupported"
            ? gt("Enter an http or https URL.")
            : null,
      );
      return;
    }
    setInvalid(null);
    setDraft(address.url);
    setOpening(true);
    void onOpen(address.url)
      .catch(() => ({ ok: false }))
      .finally(() => setOpening(false));
  };

  return (
    <View className="gap-1">
      <View className="flex-row items-center gap-2">
        <TextInput
          testID="goat2-live-view-address"
          accessibilityLabel={gt("Address")}
          editable={enabled && !opening}
          value={draft}
          onChangeText={(value) => {
            setDraft(value);
            if (invalid !== null) setInvalid(null);
          }}
          onSubmitEditing={submit}
          placeholder={gt("Enter a URL")}
          placeholderTextColorClassName="accent-placeholder"
          autoCapitalize="none"
          autoCorrect={false}
          spellCheck={false}
          keyboardType="url"
          textContentType="URL"
          returnKeyType="go"
          enterKeyHint="go"
          clearButtonMode="while-editing"
          selectTextOnFocus
          className="min-h-[44px] min-w-0 flex-1 rounded-full border border-input-border bg-input px-4 py-2 font-sans text-sm text-foreground"
        />
        <Pressable
          testID="goat2-live-view-address-go"
          accessibilityRole="button"
          accessibilityLabel={gt("Go")}
          accessibilityState={{ disabled: !canSubmit, busy: opening }}
          disabled={!canSubmit}
          onPress={submit}
          className="min-h-[44px] min-w-[56px] items-center justify-center rounded-full border border-border bg-subtle px-4 py-2 active:opacity-80 disabled:opacity-45"
        >
          {opening ? (
            <AppActivityIndicator size="small" />
          ) : (
            <Text className="font-goat-semibold text-xs text-foreground">{gt("Go")}</Text>
          )}
        </Pressable>
      </View>
      {invalid !== null ? (
        <Text
          testID="goat2-live-view-address-error"
          accessibilityRole="alert"
          className="px-4 text-xs text-danger-foreground"
        >
          {invalid}
        </Text>
      ) : null}
    </View>
  );
}
