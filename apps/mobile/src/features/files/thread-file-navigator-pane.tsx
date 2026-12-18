import { resolveFilesystemReadAccess } from "@goat2/client-runtime/state/filesystem";
import { environmentSession } from "../../state/session";
import type { EnvironmentId } from "@goat2/contracts";
import { SymbolView } from "../../components/ui/AppSymbol";
import { ScreenContent } from "../../components/ui/ScreenContent";
import {
  useCallback,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ComponentProps,
} from "react";
import { Platform, Pressable, View, type NativeSyntheticEvent } from "react-native";
import {
  Screen,
  ScreenStack,
  ScreenStackHeaderConfig,
  ScreenStackHeaderSearchBarView,
  SearchBar,
  type SearchBarCommands,
} from "react-native-screens";

import { AppText as Text, AppTextInput as TextInput } from "../../components/ui/AppText";
import { FilesHeader } from "./FilesHeader";
import { useSafeGT } from "../../i18n/safeGT";
import { nativeHeaderScrollEdgeEffects } from "../../native/StackHeader";
import { NATIVE_LIQUID_GLASS_SUPPORTED } from "../../native/native-glass";
import { useUniwindTheme } from "../../lib/useUniwindTheme";
import { useEnvironmentQuery } from "../../state/query";
import { useEnvironmentPresentation } from "../../state/presentation";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import { FileTreeBrowser } from "./FileTreeBrowser";
import { NativeInspectorContent } from "../../native/NativeInspectorContent";
import { useFileTreeEntries } from "./useFileTreeEntries";
import { useWorkspaceNewFolder } from "./useWorkspaceNewFolder";
import { preloadWorkspaceFileContents } from "./preload-workspace-file";
import { useAdaptiveWorkspaceLayout } from "../layout/AdaptiveWorkspaceLayout";

export function ThreadFileNavigatorPane(props: {
  readonly cwd: string;
  readonly rootDirectoryPath?: string;
  readonly threadId?: string | null;
  readonly environmentId: EnvironmentId;
  readonly headerInset: number;
  readonly projectName: string;
  readonly selectedPath: string | null;
  readonly onSelectFile: (path: string) => void;
}) {
  const gt = useSafeGT();
  const workspaceKey = JSON.stringify([
    props.environmentId,
    props.cwd,
    props.rootDirectoryPath ?? "",
    props.threadId ?? null,
  ]);
  // The pane stays mounted across thread switches; a query only filters the workspace it was typed in.
  const [search, setSearch] = useState({ workspaceKey, query: "" });
  const searchQuery = search.workspaceKey === workspaceKey ? search.query : "";
  const setSearchQuery = (query: string) => setSearch({ workspaceKey, query });
  const searchBarRef = useRef<SearchBarCommands>(null);
  const nativeSearchText = useRef(searchQuery);
  // oxlint-disable-next-line goat/react-effect-budget -- the native search bar keeps its own text; a query cleared by a workspace switch has to be pushed into it
  useLayoutEffect(() => {
    if (searchQuery === nativeSearchText.current) return;
    nativeSearchText.current = searchQuery;
    searchBarRef.current?.setText(searchQuery);
  }, [searchQuery]);
  const reportNativeSearchText = (text: string) => {
    nativeSearchText.current = text;
    setSearchQuery(text);
  };
  const { toggleAuxiliaryPane } = useAdaptiveWorkspaceLayout();
  const { themeAppearance: highlightTheme } = useAppearancePreferences();
  const theme = useUniwindTheme();
  const foregroundColor = theme["--color-foreground"];
  const sheetColor = theme["--color-sheet"];
  const headerScrollEdgeEffects = nativeHeaderScrollEdgeEffects(Platform.OS, Platform.Version);
  const fileAccessSession = useEnvironmentQuery(
    environmentSession.sessionStateAtom(props.environmentId),
  );
  const fileEnvironment = useEnvironmentPresentation(props.environmentId);
  const fileAccess = resolveFilesystemReadAccess({
    isCatalogReady: fileEnvironment.isReady,
    connection: fileEnvironment.presentation?.connection ?? null,
    session: fileAccessSession.data,
    sessionError: fileAccessSession.error,
  });
  const { canReadFiles } = fileAccess;
  const entriesQuery = useFileTreeEntries({
    environmentId: props.environmentId,
    cwd: canReadFiles ? props.cwd : null,
    ...(props.rootDirectoryPath ? { rootDirectoryPath: props.rootDirectoryPath } : {}),
    searchQuery,
    threadId: props.threadId,
  });
  // The open file marks the tree, except right after New folder selected the folder it made.
  const treeSelection = entriesQuery.selectedPath;
  const selectedPath = entriesQuery.entries.some(
    (entry) => entry.kind === "directory" && entry.path === treeSelection,
  )
    ? treeSelection
    : (props.selectedPath ?? treeSelection);
  // New folder works on the thread's workspace tree; a folder opened on its own (rootDirectoryPath) has none.
  const newFolder = useWorkspaceNewFolder({
    environmentId: props.environmentId,
    cwd: canReadFiles && !props.rootDirectoryPath ? props.cwd : null,
    threadId: props.threadId ?? null,
    location: props.projectName,
    tree: { ...entriesQuery, selectedPath },
  });
  const openNewFolder = newFolder.open;
  const handlePreviewFile = useCallback(
    (relativePath: string) => {
      preloadWorkspaceFileContents({
        cwd: props.cwd,
        threadId: props.threadId,
        environmentId: props.environmentId,
        relativePath,
        theme: highlightTheme,
      });
    },
    [highlightTheme, props.cwd, props.environmentId, props.threadId],
  );
  const nativeHeaderRightBarButtonItems = useMemo(
    () =>
      [
        ...(openNewFolder
          ? [
              {
                accessibilityLabel: gt("New folder"),
                icon: { name: "folder.badge.plus", type: "sfSymbol" as const },
                identifier: "thread-file-navigator-new-folder",
                onPress: openNewFolder,
                sharesBackground: false,
                tintColor: foregroundColor,
                type: "button" as const,
              },
            ]
          : []),
        {
          accessibilityLabel: "Close files",
          icon: { name: "xmark", type: "sfSymbol" as const },
          identifier: "thread-file-navigator-close",
          onPress: toggleAuxiliaryPane,
          sharesBackground: false,
          tintColor: foregroundColor,
          type: "button" as const,
        },
      ] as ComponentProps<typeof ScreenStackHeaderConfig>["headerRightBarButtonItems"],
    [foregroundColor, gt, openNewFolder, toggleAuxiliaryPane],
  );

  const fileTree = (
    <FileTreeBrowser
      key={workspaceKey}
      revealSelection={entriesQuery.revealSelection}
      expandedPaths={entriesQuery.expandedPaths}
      setExpandedPaths={entriesQuery.setExpandedPaths}
      entries={entriesQuery.entries}
      loadingDirectories={entriesQuery.loadingDirectories}
      onLoadDirectory={entriesQuery.loadDirectory}
      error={
        canReadFiles
          ? entriesQuery.error
          : fileAccess.isPending
            ? null
            : (fileAccess.error ?? "This connection cannot read host files.")
      }
      isPending={fileAccess.isPending || entriesQuery.isPending}
      isRefreshing={entriesQuery.isRefreshing}
      searchQuery={searchQuery}
      searchResultPaths={entriesQuery.searchResultPaths}
      searchTruncated={entriesQuery.searchTruncated}
      selectedPath={selectedPath}
      onPreviewFile={handlePreviewFile}
      onRefresh={entriesQuery.refresh}
      onSelectFile={(path) => {
        entriesQuery.selectPath(path);
        props.onSelectFile(path);
      }}
    />
  );

  if (Platform.OS === "ios") {
    return (
      <View className="flex-1 border-l border-border bg-sheet">
        <ScreenStack style={{ flex: 1 }}>
          <Screen
            activityState={2}
            enabled
            isNativeStack
            screenId="thread-file-navigator-native"
            scrollEdgeEffects={headerScrollEdgeEffects}
            style={{ backgroundColor: sheetColor, flex: 1 }}
          >
            <NativeInspectorContent>{fileTree}</NativeInspectorContent>
            <ScreenStackHeaderConfig
              backgroundColor={NATIVE_LIQUID_GLASS_SUPPORTED ? "rgba(0,0,0,0)" : sheetColor}
              color={foregroundColor}
              headerRightBarButtonItems={nativeHeaderRightBarButtonItems}
              hideBackButton
              hideShadow={!NATIVE_LIQUID_GLASS_SUPPORTED}
              navigationItemStyle="editor"
              subtitle={props.projectName}
              title="Files"
              titleColor={foregroundColor}
              titleFontSize={17}
              titleFontWeight="600"
              translucent={NATIVE_LIQUID_GLASS_SUPPORTED}
            >
              <ScreenStackHeaderSearchBarView>
                <SearchBar
                  ref={searchBarRef}
                  allowToolbarIntegration
                  autoCapitalize="none"
                  barTintColor={sheetColor}
                  hideNavigationBar={false}
                  hideWhenScrolling={false}
                  obscureBackground={false}
                  onCancelButtonPress={() => {
                    reportNativeSearchText("");
                  }}
                  onChangeText={(event: NativeSyntheticEvent<{ readonly text?: string }>) => {
                    reportNativeSearchText(event.nativeEvent.text ?? "");
                  }}
                  placement="integratedButton"
                  placeholder="Search files"
                  textColor={foregroundColor}
                  tintColor={foregroundColor}
                />
              </ScreenStackHeaderSearchBarView>
            </ScreenStackHeaderConfig>
          </Screen>
        </ScreenStack>
        {newFolder.sheet}
      </View>
    );
  }

  return (
    <View
      className={
        Platform.OS === "android" ? "flex-1 bg-header" : "flex-1 border-l border-border bg-sheet"
      }
    >
      <View
        className="ios:border-b ios:border-border android:bg-header"
        style={{ paddingTop: Platform.OS === "android" ? 0 : props.headerInset }}
      >
        {Platform.OS === "android" ? (
          <FilesHeader
            projectName={props.projectName}
            searchQuery={searchQuery}
            onSearchQueryChange={setSearchQuery}
            onRefresh={entriesQuery.refresh}
            onNewFolder={openNewFolder ?? undefined}
          />
        ) : (
          <View className="h-12 flex-row items-center gap-2 px-3">
            <View className="min-w-0 flex-1">
              <Text className="text-sm font-goat-bold text-foreground">Files</Text>
              <Text className="text-xs text-foreground-muted" numberOfLines={1}>
                {props.projectName}
              </Text>
            </View>
            {openNewFolder ? (
              <Pressable
                accessibilityRole="button"
                accessibilityLabel={gt("New folder")}
                hitSlop={8}
                className="h-8 w-8 items-center justify-center rounded-full active:bg-subtle"
                onPress={openNewFolder}
              >
                <SymbolView
                  name="folder.badge.plus"
                  size={14}
                  tintColorClassName="accent-icon-muted"
                  type="monochrome"
                />
              </Pressable>
            ) : null}
            <Pressable
              accessibilityRole="button"
              accessibilityLabel="Refresh files"
              hitSlop={8}
              className="h-8 w-8 items-center justify-center rounded-full active:bg-subtle"
              onPress={entriesQuery.refresh}
            >
              <SymbolView
                name="arrow.clockwise"
                size={14}
                tintColorClassName="accent-icon-muted"
                type="monochrome"
              />
            </Pressable>
          </View>
        )}
        {Platform.OS !== "android" ? (
          <View className="flex-row items-center gap-2 border-t border-border px-3 py-2">
            <SymbolView
              name="magnifyingglass"
              size={15}
              tintColorClassName="accent-icon-muted"
              type="monochrome"
            />
            <TextInput
              accessibilityLabel="Search files"
              autoCapitalize="none"
              autoCorrect={false}
              clearButtonMode="while-editing"
              className="min-h-10 flex-1 rounded-xl py-2 text-sm"
              placeholder="Search files"
              value={searchQuery}
              onChangeText={setSearchQuery}
            />
          </View>
        ) : null}
      </View>
      <ScreenContent insetHorizontal>{fileTree}</ScreenContent>
      {newFolder.sheet}
    </View>
  );
}
