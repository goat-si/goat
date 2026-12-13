import { isGoatConnectPushAvailable } from "@goat2/client/goat-connect";
import { runAtomCommand } from "@goat2/client-runtime/state/runtime";
import { isApprovalRequestNoLongerOpen } from "@goat2/client-runtime/state/thread-requests";
import { EnvironmentId, ProjectId, RuntimeRequestId, ThreadId } from "@goat2/contracts";
import { randomUUID } from "expo-crypto";
import { AsyncResult, Atom, type AtomRegistry } from "effect/reactivity";
import { AppState, Platform } from "react-native";

import { mobilePreferencesAtom } from "../../state/preferences";
import { connectedEnvironmentIdsAtom } from "../../state/presentation";
import { environmentProjects } from "../../state/projects";
import { serverEnvironment } from "../../state/server";
import { steadyNavigationThreadShellsAtom, threadEnvironment } from "../../state/threads";
import { createWatchCompanionBridge } from "../watch/watchCompanionBridge";
import { WatchApprovalClosedError } from "../watch";
import { isLowPowerModeEnabled } from "../../connection/background-ergonomics";
import { supportsAppleWatchCompanion, supportsLocalLiveActivity } from "./capabilities";
import { getSharedPenLiveActivityBridge } from "./penLiveActivityBridge";
import { getAgentLiveActivities } from "./agentLiveActivity";
import {
  collectLocalAgentActivityInput,
  startLocalAgentActivity,
  type LocalAgentActivityInput,
} from "./localAgentActivityRuntime";

const localAgentActivitySourceAtom = Atom.make((get): LocalAgentActivityInput => {
  const preferences = get(mobilePreferencesAtom);
  return collectLocalAgentActivityInput({
    shells: get(steadyNavigationThreadShellsAtom),
    connectedEnvironmentIds: get(connectedEnvironmentIdsAtom),
    projectTitle: (environmentId, projectId) =>
      get(
        environmentProjects.projectAtom({
          environmentId: EnvironmentId.make(environmentId),
          projectId: ProjectId.make(projectId),
        }),
      )?.title ?? "",
    decisionFeed: (environmentId) =>
      get(serverEnvironment.decisionFeed(EnvironmentId.make(environmentId))),
    // Unknown until the person's preferences have loaded: a card they turned off never flashes on, and a
    // card already on screen is not ended before the preference is known.
    liveActivitiesEnabled: AsyncResult.isSuccess(preferences)
      ? preferences.value.liveActivitiesEnabled !== false
      : null,
    nowMs: Date.now(),
  });
}).pipe(Atom.withLabel("mobile-local-agent-activity"));

/**
 * Starts the app session's Live Activity and Watch feed (Part 9 P9-3). The card is this runtime's only on a
 * build where GOAT Connect push does not drive it; the Watch bridge only on iOS builds that may pair a Watch.
 */
export function startAppLocalAgentActivity(registry: AtomRegistry.AtomRegistry): () => void {
  return startLocalAgentActivity({
    registry,
    source: localAgentActivitySourceAtom,
    liveActivity: getSharedPenLiveActivityBridge(),
    liveActivitySupported: () =>
      Platform.OS === "ios" && supportsLocalLiveActivity() && !isGoatConnectPushAvailable(),
    hasLiveActivity: () => getAgentLiveActivities().length > 0,
    createWatch: (onApprovalDecision) =>
      Platform.OS === "ios" && supportsAppleWatchCompanion()
        ? createWatchCompanionBridge({ onApprovalDecision, isLowPowerMode: isLowPowerModeEnabled })
        : null,
    respondToApproval: async (ref, decision) => {
      const result = await runAtomCommand(
        registry,
        threadEnvironment.respondToApproval,
        {
          environmentId: EnvironmentId.make(ref.environmentId),
          input: {
            threadId: ThreadId.make(ref.threadId),
            requestId: RuntimeRequestId.make(ref.requestId),
            decision,
          },
        },
        { label: "Watch approval" },
      );
      if (result._tag === "Success") return;
      // First reply wins: a request settled elsewhere is final for the Watch too, never sent again.
      if (isApprovalRequestNoLongerOpen(result)) throw new WatchApprovalClosedError();
      throw new Error("The machine did not take the Watch's answer.");
    },
    appState: {
      subscribe: (listener) => {
        const subscription = AppState.addEventListener("change", listener);
        return () => subscription.remove();
      },
    },
    now: Date.now,
    newToken: randomUUID,
  });
}
