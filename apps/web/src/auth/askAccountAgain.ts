// A person's click on Retry while the app waits for its first account answer. It is a question of its own beside the
// read's schedule (cloudAccountClient.ts): it takes none of the schedule's attempts and moves no end, and one that never
// comes back stops nothing. Only once the host has answered, or when no further try is due (the schedule's own question
// may hang), the account is read as usual.
import { fetchCloudAccountStatus } from "./cloudAccountApi.ts";
import { accountRetryDue, getCloudAccountHttpBridge, refreshCloudAccountStatus } from "./cloudAccountClient.ts";

export async function askAccountAgain(): Promise<void> {
  const { config, fetchImpl } = getCloudAccountHttpBridge();
  if (!config) return;
  const answered = await fetchCloudAccountStatus(config, fetchImpl).then(() => true, () => false);
  const now = getCloudAccountHttpBridge().config;
  // Another host process since: its own read is under way.
  if (now?.baseUrl !== config.baseUrl || now.token !== config.token) return;
  if (answered || !accountRetryDue()) await refreshCloudAccountStatus({ silent: true, immediate: true });
}
