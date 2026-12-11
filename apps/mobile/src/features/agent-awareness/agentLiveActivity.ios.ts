import { requireOptionalNativeModule } from "expo";
import type { LiveActivity, LiveActivityDismissalPolicy } from "expo-widgets";
import AgentActivity, { type AgentActivityProps } from "../../widgets/AgentActivity";

export function supportsLocalAgentLiveActivity(): boolean {
  return requireOptionalNativeModule("ExpoWidgets") !== null;
}

export function dismissEndedAgentLiveActivities() {
  AgentActivity.dismissEnded();
}

export function getAgentLiveActivities() {
  return AgentActivity.getInstances();
}

export function startAgentLiveActivity(props: AgentActivityProps, staleDate?: Date) {
  return AgentActivity.start(props, undefined, staleDate);
}

export function updateAgentLiveActivity(
  activity: LiveActivity<AgentActivityProps>,
  props: AgentActivityProps,
  staleDate?: Date,
) {
  return activity.update(props, staleDate);
}

export function endAgentLiveActivity(
  activity: LiveActivity<AgentActivityProps>,
  dismissalPolicy?: LiveActivityDismissalPolicy,
) {
  return activity.end(dismissalPolicy);
}
