import { CommonActions } from "@react-navigation/native";
import { rootNavigationRef } from "../../lib/rootNavigation";
import { changeLiveCall, type LiveTarget } from "../../state/liveCall";

/**
 * Opens a thread from a card, a preview or the Type control. The call collapses to its pill and
 * keeps running; a thread call then follows the opened thread through the composer's focus rule.
 * False: navigation is not ready, so the sheet stays where it is.
 */
export function openLiveThread(target: Pick<LiveTarget, "environmentId" | "threadId">): boolean {
  const navigation = rootNavigationRef.current;
  if (!navigation?.isReady()) return false;
  changeLiveCall({ expanded: false });
  navigation.dispatch(
    CommonActions.navigate("Thread", {
      environmentId: String(target.environmentId),
      threadId: String(target.threadId),
    }),
  );
  return true;
}
