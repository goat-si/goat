import {
  botArtifactName,
  botArtifactSizeLabel,
  botArtifactsFailure,
} from "@goat2/client-runtime/goatBot";
import type { EnvironmentId } from "@goat2/contracts";
import { useEffect, useState } from "react";
import { Pressable, Text, TextInput, View } from "react-native";
import { useSafeGT } from "../../i18n/safeGT";
import { useNowMinuteMs } from "../../lib/clock";
import { channelEnvironment } from "../../state/channels";
import { useEnvironmentQuery } from "../../state/query";
import { useBotFileOpener } from "./MobileBotFileViewer";
import {
  filterMobileLibraryFiles,
  MOBILE_LIBRARY_FILTERS,
  MOBILE_LIBRARY_PAGE,
  mobileLibraryGroups,
  type MobileLibraryFilter,
} from "./mobileBotLibraryView";
import { MobileBotPanelEmpty } from "./MobileBotPanelEmpty";
import {
  classifyLibraryFileIcon,
  MobileBotActionChip,
  MobileBotMetaChip,
  MobileBotSvgIcon,
  type MobileBotSvgIconName,
} from "./MobileBotSvgChips";

const FILTER_ICON: Readonly<Record<MobileLibraryFilter, MobileBotSvgIconName>> = {
  all: "layers",
  media: "image",
  files: "file-text",
};

/**
 * Files GOAT Bot's workers saved, searchable, by kind and by day. An image opens here; other files
 * go to the share sheet. A copy handed to another app stays for it and is swept from the cache
 * later; any other copy is deleted. Nothing is read until the Library tab is open.
 */
export function MobileBotLibrary(props: {
  readonly environmentId: EnvironmentId | null;
  readonly connected: boolean;
  readonly supported: boolean;
  readonly botName?: string;
  /** The Library tab is open in a shown sheet; false reads nothing. */
  readonly active?: boolean;
}) {
  const { environmentId, connected, supported } = props;
  const gt = useSafeGT();
  const botName = props.botName ?? "GOAT Bot";
  const readable = environmentId !== null && connected && supported && props.active !== false;
  const files = useEnvironmentQuery(
    readable ? channelEnvironment.listBotArtifacts({ environmentId, input: {} }) : null,
  );
  const refresh = files.refresh;
  // oxlint-disable-next-line goat/react-effect-budget -- Workers save files on the server at any time; read the folder again each time the tab opens.
  useEffect(() => {
    if (readable) refresh();
  }, [readable, refresh]);
  const nowMs = useNowMinuteMs();
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<MobileLibraryFilter>("all");
  const [limit, setLimit] = useState(MOBILE_LIBRARY_PAGE);
  const { open, opening, messages, viewer } = useBotFileOpener(environmentId, botName);
  // The Library lists the computer's whole artifacts folder: every bot's workers save there.
  const scopeCopy = gt("Files every bot saved on this computer. They aren't kept apart per bot.");
  if (!connected)
    return (
      <Text className="text-foreground-muted">
        {gt("Files are unavailable while {botName} is offline.", { botName })}
      </Text>
    );
  if (!supported)
    return <Text className="text-foreground-muted">{gt("Files need a newer GOAT server.")}</Text>;
  const failure = files.cause === null ? null : botArtifactsFailure(files.cause, botName);
  if (failure !== null)
    return (
      <View className="gap-1">
        <Text className="text-danger-foreground">{failure.message}</Text>
        {failure.retry ? (
          <Pressable
            accessibilityRole="button"
            onPress={refresh}
            className="min-h-[44px] min-w-[44px] justify-center px-2"
          >
            <Text className="text-foreground">{gt("Try again")}</Text>
          </Pressable>
        ) : null}
      </View>
    );
  if (files.data === null) return <Text className="text-foreground-muted">{gt("Loading files…")}</Text>;
  const listed = files.data.artifacts;
  if (listed.length === 0)
    return (
      <View className="py-1">
        <MobileBotPanelEmpty
          title={gt("No files yet")}
          next={gt("Files {botName} saves will appear here.", { botName })}
        />
        <Text className="text-sm text-foreground-muted">{scopeCopy}</Text>
      </View>
    );
  const matching = filterMobileLibraryFiles(listed, filter, query);
  const { groups, hidden } = mobileLibraryGroups(matching, nowMs, limit);
  return (
    <View className="gap-2 py-2">
      <TextInput
        accessibilityLabel={gt("Search {botName}'s files", { botName })}
        placeholder={gt("Search files")}
        placeholderTextColorClassName="accent-placeholder"
        value={query}
        onChangeText={(text) => {
          setQuery(text);
          setLimit(MOBILE_LIBRARY_PAGE);
        }}
        maxLength={256}
        autoCorrect={false}
        autoCapitalize="none"
        returnKeyType="search"
        clearButtonMode="while-editing"
        className="min-h-[44px] rounded-lg border border-border-subtle px-3 py-2 text-base text-foreground"
      />
      <View accessibilityRole="tablist" className="flex-row gap-1.5">
        {MOBILE_LIBRARY_FILTERS.map((pill) => {
          const selected = filter === pill.id;
          return (
            <Pressable
              key={pill.id}
              accessibilityRole="tab"
              accessibilityState={{ selected }}
              onPress={() => {
                setFilter(pill.id);
                setLimit(MOBILE_LIBRARY_PAGE);
              }}
              className={
                selected
                  ? "min-h-[44px] flex-row items-center justify-center gap-1.5 rounded-full border border-border bg-goat-bot-message px-3.5"
                  : "min-h-[44px] flex-row items-center justify-center gap-1.5 rounded-full border border-border-subtle px-3.5"
              }
            >
              <MobileBotSvgIcon
                name={FILTER_ICON[pill.id]}
                size={14}
                colorClassName={selected ? "accent-icon" : "accent-icon-muted"}
              />
              <Text className={selected ? "font-medium text-foreground" : "text-foreground-muted"}>
                {pill.label}
              </Text>
            </Pressable>
          );
        })}
      </View>
      <Text className="text-sm text-foreground-muted">{scopeCopy}</Text>
      {files.data.truncated ? (
        <Text className="text-sm text-foreground-muted">
          {gt("Showing the newest {count} files only. Older files aren't listed.", { count: listed.length })}
        </Text>
      ) : null}
      {matching.length === 0 ? (
        <Text className="py-2 text-foreground-muted">
          {query.trim() === ""
            ? gt("No files of this kind yet.")
            : gt("No files match “{query}”.", { query: query.trim() })}
        </Text>
      ) : null}
      {/* Headings and rows are siblings, so a row that moves to another heading at midnight
          stays the same element and keeps focus. */}
      <View className="gap-1">
        {groups.flatMap((group) => [
          <View key={`heading:${group.key}`} className="pt-2">
            <Text accessibilityRole="header" className="text-xs font-medium text-foreground-muted">
              {group.label}
            </Text>
          </View>,
          ...group.files.map((file) => {
            const name = botArtifactName(file.relativePath);
            const folder = file.relativePath.slice(0, -name.length).replace(/\/$/, "");
            const fileIcon = classifyLibraryFileIcon(file.relativePath);
            const metaLine = [folder, botArtifactSizeLabel(file.size)].filter(Boolean).join(" · ");
            return (
              <View key={file.relativePath} className="border-b border-border py-1.5">
                <Pressable
                  accessibilityRole="button"
                  accessibilityLabel={gt("Open {name}", { name })}
                  disabled={opening !== null}
                  onPress={() => void open(file)}
                  className="min-h-[44px] flex-row items-center gap-2.5"
                >
                  <MobileBotSvgIcon
                    name={fileIcon}
                    size={16}
                    colorClassName="accent-icon-muted"
                    testID={`library-file-icon-${fileIcon}`}
                  />
                  <View className="min-w-0 flex-1 gap-0.5">
                    <Text className="text-foreground">{name}</Text>
                    <View className="flex-row flex-wrap items-center gap-1.5">
                      <Text className="text-xs text-foreground-muted">{metaLine}</Text>
                      {opening === file.relativePath ? (
                        <MobileBotMetaChip label={gt("Opening…")} />
                      ) : null}
                    </View>
                  </View>
                </Pressable>
                {messages[file.relativePath] ? (
                  <Text className="text-danger-foreground">{messages[file.relativePath]}</Text>
                ) : null}
              </View>
            );
          }),
        ])}
      </View>
      {hidden > 0 ? (
        <MobileBotActionChip
          label={gt("Show more ({count})", { count: hidden })}
          onPress={() => setLimit((current) => current + MOBILE_LIBRARY_PAGE)}
        />
      ) : null}
      {viewer}
    </View>
  );
}
