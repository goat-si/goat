import { useCallback, useRef, useState, type ReactNode } from "react";
import { Keyboard, type TextInputInstance, View } from "react-native";

import {
  AndroidHeaderIconButton,
  AndroidScreenHeader,
} from "../../components/ui/AndroidScreenHeader";
import { AndroidAnchoredMenu } from "../../components/ui/AndroidAnchoredMenu";
import { SearchField } from "../../components/ui/SearchField";
import { useToolbarLayout } from "../../components/ui/useToolbarLayout";
import { useSafeGT } from "../../i18n/safeGT";
import { useHardwareBack } from "../../lib/backHandler";

export function FilesHeader(props: {
  readonly projectName: string;
  readonly searchQuery: string;
  readonly onSearchQueryChange: (query: string) => void;
  readonly onRefresh: () => void;
  readonly onBack?: () => void;
  readonly leading?: ReactNode;
  /** New folder in the thread's workspace; absent when the connection cannot make one. */
  readonly onNewFolder?: () => void;
}) {
  const gt = useSafeGT();
  const { paddingTop, paddingBottom } = useToolbarLayout();
  const searchRef = useRef<TextInputInstance>(null);
  const [searchOpen, setSearchOpen] = useState(false);
  const searching = searchOpen || props.searchQuery.length > 0;
  const { onSearchQueryChange } = props;
  const closeSearch = useCallback(() => {
    onSearchQueryChange("");
    setSearchOpen(false);
    Keyboard.dismiss();
  }, [onSearchQueryChange]);

  useHardwareBack(searching, () => {
    closeSearch();
    return true;
  });

  return (
    <View>
      {}
      <View
        pointerEvents={searching ? "none" : "auto"}
        accessibilityElementsHidden={searching}
        importantForAccessibility={searching ? "no-hide-descendants" : "auto"}
        style={{ opacity: searching ? 0 : 1 }}
      >
        <AndroidScreenHeader
          title={gt("Files")}
          subtitle={props.projectName}
          hideBottomBorder
          onBack={props.onBack}
          leading={props.leading}
          actions={[
            {
              accessibilityLabel: gt("Search files"),
              icon: "magnifyingglass",
              onPress: () => setSearchOpen(true),
            },
          ]}
          trailing={
            <AndroidAnchoredMenu
              title={gt("File options")}
              actions={[
                ...(props.onNewFolder ? [{ id: "new-folder", title: gt("New folder") }] : []),
                { id: "refresh", title: gt("Refresh files") },
              ]}
              onPressAction={({ nativeEvent }) => {
                if (nativeEvent.event === "new-folder") props.onNewFolder?.();
                if (nativeEvent.event === "refresh") props.onRefresh();
              }}
            >
              {(open) => (
                <AndroidHeaderIconButton
                  accessibilityLabel={gt("File options")}
                  icon="ellipsis"
                  onPress={open}
                />
              )}
            </AndroidAnchoredMenu>
          }
        />
      </View>
      {searching ? (
        <View className="absolute inset-0 bg-header px-2" style={{ paddingTop, paddingBottom }}>
          <View className="flex-1 flex-row items-center gap-1">
            <AndroidHeaderIconButton
              accessibilityLabel={gt("Close file search")}
              icon="arrow.left"
              onPress={closeSearch}
            />
            <SearchField
              inputRef={searchRef}
              accessibilityLabel={gt("Search files")}
              clearAccessibilityLabel={gt("Clear file search")}
              placeholder={gt("Search files")}
              value={props.searchQuery}
              onChangeText={onSearchQueryChange}
            />
          </View>
        </View>
      ) : null}
    </View>
  );
}
