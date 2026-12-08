import { webT } from "../../../../i18n/index.ts";
import type { HostClient } from "../../../../host/client.ts";
import type { CommandBody, CommandError } from "../../../../host/wire.ts";

export async function dispatchIssueWrite(client: HostClient, input: Omit<CommandBody<"issue_write">, "type">, readError: (error: CommandError | undefined, fallback: string) => Error) {
  const mutation = input.input.kind !== "capabilities" && input.input.kind !== "candidates";
  let result: Awaited<ReturnType<HostClient["issueWrite"]>>;
  try { result = await client.issueWrite(input); }
  catch (error) {
    if (mutation) throw Object.assign(new Error(webT("pullRequestPanel.issueUnknown")), { code: "unknown_outcome", reason: "unknown_outcome" });
    throw error;
  }
  if (!result.ok) throw readError(result.error, webT("pullRequestPanel.issueWriteFailed"));
  if (!result.value?.issueWrite) {
    if (mutation) throw Object.assign(new Error(webT("pullRequestPanel.issueUnknown")), { code: "unknown_outcome", reason: "unknown_outcome" });
    throw new Error(webT("pullRequestPanel.issueLoadFailed"));
  }
  return result.value.issueWrite;
}
