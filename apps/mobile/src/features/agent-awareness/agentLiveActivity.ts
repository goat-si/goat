import type { LiveActivity, LiveActivityDismissalPolicy } from "expo-widgets";
import type { AgentActivityProps } from "../../widgets/AgentActivity";

export function supportsLocalAgentLiveActivity(): boolean {
  return false;
}

export function dismissEndedAgentLiveActivities(): void {}

export function getAgentLiveActivities(): Array<LiveActivity<AgentActivityProps>> {
  return [];
}

export function startAgentLiveActivity(
  _props: AgentActivityProps,
  _staleDate?: Date,
): LiveActivity<AgentActivityProps> | null {
  return null;
}

export async function updateAgentLiveActivity(
  _activity: LiveActivity<AgentActivityProps>,
  _props: AgentActivityProps,
  _staleDate?: Date,
): Promise<void> {}

export async function endAgentLiveActivity(
  _activity: LiveActivity<AgentActivityProps>,
  _dismissalPolicy?: LiveActivityDismissalPolicy,
): Promise<void> {}
