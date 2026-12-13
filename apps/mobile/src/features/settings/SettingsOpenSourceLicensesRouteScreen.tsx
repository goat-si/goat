import { tryOpenExternalUrl } from "../../lib/openExternalUrl";
import { NativeScrollView } from "../../native/NativeScrollViewMarker";
import { SearchField } from "../../components/ui/SearchField";
import { Toolbar } from "../../components/ui/Toolbar";
import { ScreenScrollView as ScrollView } from "../../components/ui/ScreenScrollView";
import { LegendList } from "@legendapp/list/react-native";
import { type StaticScreenProps, useNavigation } from "@react-navigation/native";
import {
  filterThirdPartyLicenseEntries,
  findThirdPartyLicenseEntry,
  thirdPartyLicenseEntryKey,
  type ThirdPartyLicenseEntry,
} from "@goat2/client/third-party-licenses";
import { useCallback, useMemo, useRef, useState } from "react";
import { Platform, Pressable, type TextInputInstance, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { ListRow } from "../../components/ui/ListRow";
import { SettingsScreen } from "./components/SettingsScreen";
import { NativeStackScreenOptions } from "../../native/StackHeader";
import {
  createNativeMailSearchToolbarItem,
  NATIVE_MAIL_SEARCH_TOOLBAR_CONTENT_INSET,
} from "../layout/native-mail-search-toolbar";
import { useNativeMailSearchToolbar } from "../../native/use-native-mail-search-toolbar";

import { useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import { getMobileThirdPartyLicenses } from "./mobileThirdPartyLicenses";

function localizedLicenseBundle(bundle: string, gt: SafeGTFn): string {
  switch (bundle) {
    case "android":
      return gt("Android");
    case "assets":
      return gt("Assets");
    case "desktop":
      return gt("Desktop");
    case "device-tools":
      return gt("Device tools");
    case "ios":
      return gt("iOS");
    case "mobile":
      return gt("Mobile");
    case "server":
      return gt("Server");
    case "web":
      return gt("Web");
    default:
      return bundle;
  }
}

function formatLocalizedLicenseBundles(bundles: ReadonlyArray<string>, gt: SafeGTFn): string {
  return bundles.map((bundle) => localizedLicenseBundle(bundle, gt)).join(", ");
}

function useMobileThirdPartyLicenses() {
  return useMemo(() => {
    try {
      return getMobileThirdPartyLicenses();
    } catch {
      return null;
    }
  }, []);
}

function LicenseRow(props: {
  readonly entry: ThirdPartyLicenseEntry;
  readonly onPress: () => void;
}) {
  return (
    <View className="border-b border-border">
      <ListRow
        label={props.entry.name}
        description={[props.entry.version, props.entry.license].filter(Boolean).join(" · ")}
        onPress={props.onPress}
      />
    </View>
  );
}

export function SettingsOpenSourceLicensesRouteScreen() {
  const gt = useSafeGT();
  const searchRef = useRef<TextInputInstance>(null);
  const navigation = useNavigation();
  const insets = useSafeAreaInsets();
  const [query, setQuery] = useState("");
  const usesNativeMailSearchToolbar = useNativeMailSearchToolbar();
  const manifest = useMobileThirdPartyLicenses();
  const entries = manifest?.entries ?? [];
  const filteredEntries = useMemo(
    () => filterThirdPartyLicenseEntries(entries, query),
    [entries, query],
  );
  const renderItem = useCallback(
    ({ item }: { readonly item: ThirdPartyLicenseEntry }) => (
      <LicenseRow
        entry={item}
        onPress={() =>
          navigation.navigate("SettingsOpenSourceLicense", {
            entryKey: thirdPartyLicenseEntryKey(item),
          })
        }
      />
    ),
    [navigation],
  );
  const screenTitle = gt("Open source licenses");
  const searchPackagesPlaceholder = gt("Search packages");

  if (!manifest) {
    return (
      <SettingsScreen title={screenTitle}>
        <View className="flex-1 items-center justify-center px-6">
          <Text className="text-center text-base text-foreground-muted">
            {gt("License notices are unavailable in this build.")}
          </Text>
        </View>
      </SettingsScreen>
    );
  }

  return (
    <SettingsScreen title={screenTitle}>
      {Platform.OS === "ios" ? (
        <NativeStackScreenOptions
          optionsVersion={[usesNativeMailSearchToolbar, searchPackagesPlaceholder]}
          options={{
            unstable_headerToolbarItems: usesNativeMailSearchToolbar
              ? () => [
                  createNativeMailSearchToolbarItem({
                    onSearchTextChange: setQuery,
                    placeholder: searchPackagesPlaceholder,
                    searchTextChangeId: "open-source-licenses-search-text",
                    showsSearchDismissButton: true,
                  }),
                ]
              : undefined,
            headerSearchBarOptions: usesNativeMailSearchToolbar
              ? undefined
              : {
                  allowToolbarIntegration: true,
                  autoCapitalize: "none",
                  hideNavigationBar: false,
                  hideWhenScrolling: false,
                  obscureBackground: false,
                  onCancelButtonPress: () => setQuery(""),
                  onChangeText: (event) => setQuery(event.nativeEvent.text),
                  placeholder: searchPackagesPlaceholder,
                },
          }}
        />
      ) : null}
      {Platform.OS === "ios" && !usesNativeMailSearchToolbar ? (
        <Toolbar placement="bottom">
          <Toolbar.SearchBarSlot />
        </Toolbar>
      ) : null}

      <LegendList
        renderScrollComponent={Platform.OS === "ios" ? NativeScrollView : undefined}
        className="flex-1"
        contentContainerStyle={{
          paddingBottom: usesNativeMailSearchToolbar
            ? NATIVE_MAIL_SEARCH_TOOLBAR_CONTENT_INSET + 18
            : Platform.OS === "ios"
              ? 18
              : Math.max(insets.bottom, 18) + 18,
        }}
        contentInsetAdjustmentBehavior="automatic"
        data={filteredEntries}
        estimatedItemSize={78}
        keyboardDismissMode="on-drag"
        keyboardShouldPersistTaps="handled"
        keyExtractor={thirdPartyLicenseEntryKey}
        ListEmptyComponent={
          <View className="items-center px-6 py-12">
            <Text className="text-center text-base text-foreground-muted">
              {gt("No licenses match that search.")}
            </Text>
          </View>
        }
        ListHeaderComponent={
          Platform.OS !== "ios" ? (
            <View className="px-5 pt-4 pb-5">
              <SearchField
                inputRef={searchRef}
                autoFocus={false}
                accessibilityLabel={gt("Search open-source licenses")}
                clearAccessibilityLabel={gt("Clear package search")}
                onChangeText={setQuery}
                placeholder={searchPackagesPlaceholder}
                value={query}
              />
            </View>
          ) : null
        }
        renderItem={renderItem}
        showsVerticalScrollIndicator={false}
      />
    </SettingsScreen>
  );
}

type LicenseDetailProps = StaticScreenProps<{ readonly entryKey: string }>;

export function SettingsOpenSourceLicenseRouteScreen({ route }: LicenseDetailProps) {
  const gt = useSafeGT();
  const insets = useSafeAreaInsets();
  const manifest = useMobileThirdPartyLicenses();
  const entry = manifest
    ? findThirdPartyLicenseEntry(manifest.entries, route.params.entryKey)
    : undefined;
  const sourceUrl = entry?.sourceUrl?.match(/^https?:\/\//) ? entry.sourceUrl : null;
  const detailTitle = gt("License notice");

  if (!entry) {
    return (
      <SettingsScreen title={detailTitle}>
        <View className="flex-1 items-center justify-center px-6">
          <Text className="text-center text-base text-foreground-muted">
            {gt("This license notice is unavailable.")}
          </Text>
        </View>
      </SettingsScreen>
    );
  }

  return (
    <SettingsScreen title={detailTitle}>
      <ScrollView
        className="flex-1"
        contentInsetAdjustmentBehavior="automatic"
        contentContainerClassName="gap-5 px-5 pt-4"
        contentContainerStyle={{ paddingBottom: Math.max(insets.bottom, 18) + 18 }}
        showsVerticalScrollIndicator={false}
      >
        <View className="gap-2 px-1">
          <Text className="text-2xl font-goat-semibold text-foreground">{entry.name}</Text>
          <Text className="text-base leading-normal text-foreground-muted">
            {[entry.version, entry.license, formatLocalizedLicenseBundles(entry.bundles, gt)]
              .filter((value): value is string => Boolean(value))
              .join(" · ")}
          </Text>
          {sourceUrl ? (
            <Pressable
              accessibilityHint={gt("Opens the project website")}
              accessibilityRole="link"
              onPress={() => void tryOpenExternalUrl(sourceUrl)}
              className="min-h-12 flex-row items-center gap-2 self-start py-2 active:opacity-60"
            >
              <Text className="font-goat-medium text-primary-text">{gt("Project source")}</Text>
              <SymbolView
                name="arrow.up.right"
                size={16}
                tintColorClassName={"accent-primary-text"}
                type="monochrome"
                weight="semibold"
              />
            </Pressable>
          ) : null}
        </View>

        <View className="overflow-hidden rounded-[24px] border-continuous bg-grouped-card p-4">
          <Text selectable className="font-mono text-base leading-normal text-foreground">
            {entry.noticeText}
          </Text>
        </View>
      </ScrollView>
    </SettingsScreen>
  );
}
