import type { SafeGTFn } from "../../i18n/safeGT";
import type { NavigationTab } from "./navigation-tab-order";

export function localizedWorkspaceTabLabel(tab: NavigationTab, gt: SafeGTFn): string {
  switch (tab) {
    case "bots":
      return gt("Bots");
    case "threads":
      return gt("Threads");
    case "inbox":
      return gt("Inbox");
    case "library":
      return gt("Library");
  }
}
