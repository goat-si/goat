import { tryOpenExternalUrl } from "../../lib/openExternalUrl";
import * as Dialog from "../../components/ui/Dialog";
import { RegistryContext, useAtomValue } from "@effect/atom-react";
import { StackActions, useNavigation } from "@react-navigation/native";
import {
  executeAtomQuery,
  settlePromise,
  squashAtomCommandFailure,
} from "@goat2/client-runtime/state/runtime";
import type { EnvironmentId, PullRequestAction } from "@goat2/contracts";
import { Atom, AsyncResult } from "effect/reactivity";
import { use, useRef, useState } from "react";
import { Platform } from "react-native";
import type { MenuProps } from "../../components/ui/Menu.types";
import { useSafeGT } from "../../i18n/safeGT";
import { composerPullRequests } from "../../state/pull-requests";
import { useAtomCommand } from "../../state/use-atom-command";
import {
  canPerformPullRequestAction,
  openOnProviderLabel,
  pullRequestActionLabel,
} from "./pullRequestActions";
import { sourceControlClients } from "@goat2/client-runtime/source-control-clients";
import { scopedPullRequestListKey, type EnvironmentPullRequestListEntry } from "./pullRequestList";
import { copyPullRequestLink, sharePullRequestLink } from "./pullRequestLink";
import { pullRequestTarget } from "./usePullRequestDiff";
import { useSelectWorkspaceDetail } from "../workspace/useSelectWorkspaceDetail";

export function usePullRequestListActions(
  environmentIds: readonly EnvironmentId[],
  onChanged: (
    entry: EnvironmentPullRequestListEntry,
    patch: Partial<EnvironmentPullRequestListEntry>,
  ) => void,
  options?: { readonly pushed?: boolean },
) {
  const gt = useSafeGT();
  const registry = use(RegistryContext);
  const navigation = useNavigation();
  const selectDetail = useSelectWorkspaceDetail();
  const permissionKey = JSON.stringify(environmentIds);
  const permissionAtom = (() => {
    const ids: readonly EnvironmentId[] = JSON.parse(permissionKey);
    return Atom.make(
      (get) => new Set(ids.filter((id) => get(composerPullRequests.runAction.permissionAtom(id)))),
    );
  })();
  const writableEnvironments = useAtomValue(permissionAtom);
  const run = useAtomCommand(composerPullRequests.runAction, { reportFailure: false });
  const pending = useRef(false);
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const params = (entry: EnvironmentPullRequestListEntry) => ({
    environmentId: String(entry.environmentId),
    projectId: String(entry.projectId),
    host: entry.host,
    repository: entry.repository,
    number: entry.number,
    initialSummary: entry,
  });
  const perform = async (
    entry: EnvironmentPullRequestListEntry,
    action: PullRequestAction | "request-review",
  ) => {
    const { environmentId } = entry;
    const terminology = sourceControlClients.get(entry.provider).changeRequest;
    if (pending.current) return;
    pending.current = true;
    setBusyKey(scopedPullRequestListKey(entry));
    const result = await settlePromise(async () => {
      const target = pullRequestTarget(params(entry));
      // List rows do not subscribe to expensive detail reads.
      const response = await executeAtomQuery(registry, composerPullRequests.detail(target), {
        refresh: true,
        reportFailure: false,
      });
      if (response._tag === "Failure") throw squashAtomCommandFailure(response);
      const pr = response.value;
      if (action === "request-review") {
        if (
          !registry.get(composerPullRequests.requestReviewers.permissionAtom(environmentId)) ||
          pr.state !== "open" ||
          !pr.capabilities.reviewers.request ||
          !pr.viewerPermissions.requestReviewers
        )
          throw new Error(`Review requests aren't available for this ${terminology.singular}.`);
        if (Platform.OS === "android") {
          if (options?.pushed) {
            navigation.dispatch(StackActions.push("PullRequest", params(entry)));
            navigation.navigate("PullRequestReviewers", params(entry));
          } else {
            selectDetail(
              { name: "PullRequest", params: params(entry) },
              { name: "PullRequestReviewers", params: params(entry) },
            );
          }
        } else navigation.navigate("PullRequestReviewers", params(entry));
        return;
      }
      if (
        !registry.get(composerPullRequests.runAction.permissionAtom(environmentId)) ||
        !canPerformPullRequestAction(pr, action)
      )
        throw new Error(`This action isn't available for this ${terminology.singular}.`);
      const result = await run({ ...target, input: { ...target.input, action } });
      if (result._tag === "Failure") throw squashAtomCommandFailure(result);
      if (result.value !== undefined) return;
      onChanged(
        entry,
        action === "close"
          ? { state: "closed" }
          : action === "reopen"
            ? { state: "open" }
            : { isDraft: action === "draft" },
      );
    });
    pending.current = false;
    setBusyKey(null);
    if (AsyncResult.isFailure(result)) {
      const cause = squashAtomCommandFailure(result);
      Dialog.alert(
        `Couldn't update this ${terminology.singular}`,
        cause instanceof Error ? cause.message : "Try again.",
      );
    }
  };
  const select = (entry: EnvironmentPullRequestListEntry, action: string) => {
    if (action === "open") {
      if (options?.pushed) {
        navigation.dispatch(StackActions.push("PullRequest", params(entry)));
      } else {
        selectDetail({ name: "PullRequest", params: params(entry) });
      }
      return;
    }
    if (action === "request-review") {
      void perform(entry, action);
      return;
    }
    if (action === "copy") {
      copyPullRequestLink(entry);
      return;
    }
    if (action === "provider") {
      void tryOpenExternalUrl(entry.url);
      return;
    }
    if (action === "share") {
      sharePullRequestLink(entry);
      return;
    }
    const supported = (["close", "reopen", "ready", "draft"] as const).find(
      (value) => value === action,
    );
    if (!supported) return;
    const label = pullRequestActionLabel(
      supported,
      sourceControlClients.get(entry.provider).changeRequest,
      gt,
    );
    Dialog.alert(gt("{action}?", { action: label }), `#${entry.number} · ${entry.title}`, [
      { text: gt("Cancel"), style: "cancel" },
      {
        text: label,
        style: supported === "close" ? "destructive" : "default",
        onPress: () => void perform(entry, supported),
      },
    ]);
  };
  const actions = (entry: EnvironmentPullRequestListEntry): MenuProps["actions"] => {
    const terminology = sourceControlClients.get(entry.provider).changeRequest;
    const isMergeRequest = terminology.singular === "merge request";
    return [
      {
        id: "open",
        title: isMergeRequest ? gt("Open merge request") : gt("Open pull request"),
        image: Platform.OS === "ios" ? "arrow.up.right" : "open_in_new",
      },
      ...(writableEnvironments.has(entry.environmentId) && entry.state === "open"
        ? [
            {
              id: "request-review",
              title: gt("Request review"),
              image: Platform.OS === "ios" ? "person.badge.plus" : "person_add",
            },
            {
              id: entry.isDraft ? "ready" : "draft",
              title: entry.isDraft ? gt("Mark ready for review") : gt("Convert to draft"),
              image: Platform.OS === "ios" ? "pencil" : "edit",
            },
            {
              id: "close",
              title: pullRequestActionLabel("close", terminology, gt),
              image: Platform.OS === "ios" ? "xmark" : "close",
              attributes: { destructive: true },
            },
          ]
        : writableEnvironments.has(entry.environmentId) && entry.state === "closed"
          ? [
              {
                id: "reopen",
                title: pullRequestActionLabel("reopen", terminology, gt),
                image: Platform.OS === "ios" ? "arrow.clockwise" : "refresh",
              },
            ]
          : []),
      {
        id: "share",
        title: gt("Share…"),
        image: Platform.OS === "ios" ? "square.and.arrow.up" : "share",
      },
      { id: "copy", title: gt("Copy link"), image: Platform.OS === "ios" ? "link" : "link" },
      {
        id: "provider",
        title: openOnProviderLabel(entry.provider, gt),
        image: Platform.OS === "ios" ? "safari" : "open_in_browser",
      },
    ];
  };
  return { actions, select, busyKey };
}
