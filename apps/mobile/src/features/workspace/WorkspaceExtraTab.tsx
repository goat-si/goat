import { NativeStackScreenOptions } from "../../native/StackHeader";
import { InboxTabScreen } from "./InboxTabScreen";
import { LibraryTabScreen } from "./LibraryTabScreen";
import { type NavigationTab } from "./navigation-tab-order";

export function WorkspaceExtraTab(props: {
  readonly tab: Exclude<NavigationTab, "bots" | "threads">;
  readonly onOpenAccountMenu?: () => void;
}) {
  const openMenu = props.onOpenAccountMenu ?? (() => {});
  return (
    <>
      <NativeStackScreenOptions options={{ headerSearchBarOptions: undefined }} />
      {props.tab === "inbox" ? (
        <InboxTabScreen onOpenAccountMenu={openMenu} />
      ) : (
        <LibraryTabScreen onOpenAccountMenu={openMenu} />
      )}
    </>
  );
}
