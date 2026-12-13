import { AsyncResult } from "effect/reactivity";
import * as Dialog from "../../components/ui/Dialog";
import { useAtomRefresh } from "@effect/atom-react";
import { squashAtomCommandFailure } from "@goat2/client-runtime/state/runtime";
import { sourceControlClients } from "@goat2/client-runtime/source-control-clients";
import type {
  PullRequestAction,
  PullRequestDetail,
  PullRequestUpdateMethod,
} from "@goat2/contracts";
import { useRef, useState } from "react";
import { useSafeGT } from "../../i18n/safeGT";
import { composerPullRequests } from "../../state/pull-requests";
import { useAtomCommand } from "../../state/use-atom-command";
import { canPerformPullRequestAction, pullRequestActionLabel } from "./pullRequestActions";
import { pullRequestTarget, type PullRequestParams } from "./usePullRequestDiff";
import { usePullRequestPermissions } from "./usePullRequestPermissions";

export function usePullRequestAction(params: PullRequestParams, pr: PullRequestDetail | null) {
  const gt = useSafeGT();
  const target = pullRequestTarget(params);
  const permissions = usePullRequestPermissions(params, pr);
  const run = useAtomCommand(composerPullRequests.runAction, { reportFailure: false });
  const refreshActivity = useAtomRefresh(composerPullRequests.activity(target));
  const pending = useRef(false);
  const [busy, setBusy] = useState(false);
  const available = (action: PullRequestAction) =>
    pr !== null && !busy && permissions.canWrite && canPerformPullRequestAction(pr, action);
  const perform = async (action: PullRequestAction, updateMethod?: PullRequestUpdateMethod) => {
    if (pending.current || !available(action)) return;
    pending.current = true;
    setBusy(true);
    const response = await run({
      ...target,
      input: { ...target.input, action, ...(updateMethod ? { updateMethod } : {}) },
    });
    pending.current = false;
    setBusy(false);
    if (AsyncResult.isFailure(response)) {
      const cause = squashAtomCommandFailure(response);
      const isMergeRequest =
        sourceControlClients.get(pr?.provider).changeRequest.singular === "merge request";
      Dialog.alert(
        isMergeRequest
          ? gt("Couldn't update this merge request")
          : gt("Couldn't update this pull request"),
        cause instanceof Error ? cause.message : gt("Try again."),
      );
      return;
    }
    refreshActivity();
  };
  const confirm = (action: PullRequestAction, title: string, message: string) =>
    Dialog.alert(title, message, [
      { text: gt("Cancel"), style: "cancel" },
      {
        text: title,
        style: action === "close" || action === "delete-branch" ? "destructive" : "default",
        onPress: () => void perform(action),
      },
    ]);
  const confirmClose = () => {
    const terminology = sourceControlClients.get(pr?.provider).changeRequest;
    const isMergeRequest = terminology.singular === "merge request";
    confirm(
      "close",
      pullRequestActionLabel("close", terminology, gt),
      isMergeRequest
        ? gt("Close this merge request without merging its changes?")
        : gt("Close this pull request without merging its changes?"),
    );
  };
  return { available, perform, confirm, confirmClose, busy };
}
