import type { EnvironmentId, PreviewSessionSnapshot } from "@goat2/contracts";
import { normalizePreviewUrl } from "@goat2/shared/preview";
import { useState } from "react";
import { TextInput, View } from "react-native";

import * as Dialog from "../../components/ui/Dialog";
import { ControlPill } from "../../components/ui/ControlPill";
import { useSafeGT } from "../../i18n/safeGT";
import { useEnvironmentServerConfig } from "../../state/entities";
import { BrowserTabMenu } from "./BrowserTabMenu";
import { browserTabUrl } from "./browserTabs";
import type { PreviewStreamRef } from "./PreviewStreamWebView";

/** The server browser preview's address row: history, address, reload or stop, and the tab menu. */
export function BrowserAddressBar({
  environmentId,
  tab,
  ready,
  streaming,
  onCommand,
  onPaste,
  paddingHorizontal,
}: {
  readonly environmentId: EnvironmentId;
  readonly tab: PreviewSessionSnapshot;
  readonly ready: boolean;
  readonly streaming: boolean;
  readonly onCommand: PreviewStreamRef["command"];
  readonly onPaste: () => void;
  /** Wider on a tablet, so the row keeps a centered readable width instead of spanning the window. */
  readonly paddingHorizontal?: number;
}) {
  const gt = useSafeGT();
  const url = browserTabUrl(tab);
  const [draft, setDraft] = useState<string | null>(null);
  const serverConfig = useEnvironmentServerConfig(environmentId);
  // Stop reaches the page only on servers that say so; older ones ignore it.
  const stoppable =
    tab.navStatus._tag === "Loading" &&
    serverConfig?.environment.capabilities.serverBrowserStopLoading === true;
  const submit = () => {
    const value = draft ?? url;
    setDraft(null);
    try {
      onCommand({ type: "navigate", url: normalizePreviewUrl(value) });
    } catch {
      Dialog.alert(gt("Could not open this address"), gt("Enter an http or https URL."));
    }
  };
  return (
    <View
      testID="browser-address-bar"
      className="flex-row items-center gap-1 px-2 pb-2"
      style={paddingHorizontal === undefined ? undefined : { paddingHorizontal }}
    >
      <ControlPill
        icon="chevron.left"
        accessibilityLabel={gt("Back")}
        disabled={!ready || !tab.canGoBack}
        onPress={() => onCommand({ type: "history", delta: -1 })}
      />
      <ControlPill
        icon="chevron.right"
        accessibilityLabel={gt("Forward")}
        disabled={!ready || !tab.canGoForward}
        onPress={() => onCommand({ type: "history", delta: 1 })}
      />
      <TextInput
        accessibilityLabel={gt("Address")}
        editable={ready}
        value={draft ?? url}
        onChangeText={setDraft}
        onBlur={() => setDraft(null)}
        onSubmitEditing={submit}
        placeholder={gt("Enter a URL")}
        placeholderTextColorClassName="accent-placeholder"
        autoCapitalize="none"
        autoCorrect={false}
        keyboardType="url"
        returnKeyType="go"
        selectTextOnFocus
        lineBreakModeIOS="tail"
        className="min-h-[44px] min-w-0 flex-1 rounded-full border border-input-border bg-input px-4 font-sans text-sm text-foreground"
      />
      <ControlPill
        icon={stoppable ? "xmark" : "arrow.clockwise"}
        accessibilityLabel={stoppable ? gt("Stop loading") : gt("Reload page")}
        disabled={!ready}
        onPress={() => onCommand(stoppable ? { type: "stopLoading" } : { type: "reload" })}
      />
      <BrowserTabMenu
        environmentId={environmentId}
        tab={tab}
        streaming={streaming}
        onPaste={ready ? onPaste : undefined}
      />
    </View>
  );
}
