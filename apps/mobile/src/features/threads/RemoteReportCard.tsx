// The card a `<remote_reports>` delivery draws on the phone instead of its raw frame (owner 2026-12-10), matching the
// web card: the source thread's title (opens it, also on another machine), its machine, a status pill and a two-line
// preview; the clean report body opens on tap. Parsing is shared (@goat/client-runtime/remote-reports).
import { scopeThreadRef } from "@goat/client-runtime/environment";
import { decodeRemoteMachineThreadId } from "../../../../../packages/v1/client-runtime/src/goat2/remoteThreadIdentity";
import {
  findRemoteReportSource,
  remoteReportPreview,
  shortThreadIdLabel,
  type RemoteReport,
  type RemoteReportStatus,
} from "@goat/client-runtime/remote-reports";
import type { EnvironmentId, ThreadId } from "@goat/contracts";
import { ThreadId as ThreadIdSchema } from "@goat/contracts";
import type { EnvironmentThreadShell } from "@goat/client-runtime/state/models";
import * as Haptics from "expo-haptics";
import type { ReactNode } from "react";
import { Pressable, View, type ColorValue } from "react-native";

import { AppText as Text } from "../../components/ui/AppText";
import { SymbolView } from "../../components/ui/AppSymbol";
import { useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import { cn } from "../../lib/cn";
import { resolveMobileThreadLink } from "../../lib/mobileThreadLinks";
import { useQuietThreadShells } from "../../state/entities";
import { useEnvironmentPresentation } from "../../state/presentation";
import { ThreadDisclosureChevron } from "./thread-work-log";
import { useOpenLinkedThread } from "./useOpenLinkedThread";

/** Status accents in the thread list's own colors: a dot and the pill's text; the card itself stays neutral. */
export const REMOTE_REPORT_TONE: Record<RemoteReportStatus, { readonly dot: string; readonly text: string }> = {
  completed: { dot: "bg-adaptive-emerald-600-400", text: "text-adaptive-emerald-700-300" },
  progress: { dot: "bg-adaptive-sky-600-400", text: "text-adaptive-sky-600-400" },
  needs_input: { dot: "bg-adaptive-amber-600-400", text: "text-adaptive-amber-700-300" },
  failed: { dot: "bg-adaptive-rose-600-400", text: "text-adaptive-rose-700-300" },
  unknown: { dot: "bg-subtle-strong", text: "text-foreground-muted" },
};

export function remoteReportStatusText(gt: SafeGTFn, report: Pick<RemoteReport, "status" | "statusText">): string {
  switch (report.status) {
    case "completed":
      return gt("Completed");
    case "progress":
      return gt("In progress");
    case "needs_input":
      return gt("Needs input");
    case "failed":
      return gt("Failed");
    default:
      return report.statusText.trim() || gt("Report");
  }
}

function describeShell(shell: EnvironmentThreadShell) {
  return {
    threadId: decodeRemoteMachineThreadId(shell.id)?.threadId ?? shell.id,
    machineName: shell.source.remoteMachine?.name ?? null,
  };
}

/**
 * Where the card's title opens: the held source thread. A report that names no machine (the legacy line) may also open
 * the one held thread a chat link to its id resolves to. Anything else opens nothing: a report names its machine, and
 * a guess would open another machine's thread.
 */
export function remoteReportTarget(input: {
  readonly report: Pick<RemoteReport, "threadId" | "machine">;
  readonly shells: ReadonlyArray<EnvironmentThreadShell>;
  readonly environmentId: EnvironmentId;
  readonly contextThreadId: string | null;
  /** The report's environment's own machine name, when known. */
  readonly localMachineName?: string | null;
}): { readonly source: EnvironmentThreadShell | null; readonly target: { environmentId: string; threadId: string } | null } {
  // The report arrived in this environment: its source is a thread this environment holds or relays.
  const held = input.shells.filter((shell) => shell.environmentId === input.environmentId);
  const source = findRemoteReportSource(
    held,
    input.report,
    describeShell,
    input.localMachineName ? [input.localMachineName] : [],
  );
  if (source) return { source, target: { environmentId: String(source.environmentId), threadId: String(source.id) } };
  if (input.report.threadId === null || input.report.machine !== null) return { source: null, target: null };
  const resolved = resolveMobileThreadLink({
    environmentId: input.environmentId,
    threadId: ThreadIdSchema.make(input.report.threadId),
    contextThreadId: input.contextThreadId,
    refs: held.map((shell) => scopeThreadRef(shell.environmentId, shell.id)),
  });
  return {
    source: null,
    target:
      resolved.kind === "thread" && resolved.held
        ? { environmentId: String(resolved.ref.environmentId), threadId: String(resolved.ref.threadId) }
        : null,
  };
}

export function RemoteReportCard(props: {
  readonly environmentId: EnvironmentId;
  readonly contextThreadId: ThreadId | null;
  readonly report: RemoteReport;
  readonly expanded: boolean;
  readonly onToggle: () => void;
  readonly iconSubtleColor: ColorValue;
  readonly renderBody: (markdown: string) => ReactNode;
}) {
  const gt = useSafeGT();
  const shells = useQuietThreadShells();
  const localMachineName = useEnvironmentPresentation(props.environmentId).presentation?.entry.target.label ?? null;
  const openLinkedThread = useOpenLinkedThread();
  const { report } = props;
  const { source, target } = remoteReportTarget({
    report,
    shells,
    environmentId: props.environmentId,
    contextThreadId: props.contextThreadId,
    localMachineName,
  });
  const machine = report.machine ?? source?.source.remoteMachine?.name ?? null;
  const title =
    source?.title.trim() ||
    (report.threadId ? shortThreadIdLabel(report.threadId) : gt("Thread on {machine}", { machine: machine ?? "" }));
  const tone = REMOTE_REPORT_TONE[report.status];
  const statusText = remoteReportStatusText(gt, report);
  const preview = remoteReportPreview(report.body);
  const toggle = () => {
    void Haptics.selectionAsync();
    props.onToggle();
  };
  const open = target === null ? null : () => openLinkedThread(target);

  return (
    <View
      className="w-full min-w-0 rounded-[18px] border border-subtle bg-card"
      accessibilityLabel={gt("Report from {title}", { title })}
      testID={`remote-report-${report.status}`}
    >
      <View className="min-h-10 flex-row items-center gap-2 px-3.5 pt-2.5">
        <View className={cn("size-2 rounded-full", tone.dot)} />
        {open !== null ? (
          <Pressable
            accessibilityRole="link"
            accessibilityLabel={gt("Open {title}", { title })}
            hitSlop={6}
            onPress={open}
            className="min-w-0 shrink"
          >
            <Text numberOfLines={1} className="font-goat-semibold text-sm text-foreground">
              {title}
            </Text>
          </Pressable>
        ) : (
          <Text numberOfLines={1} className="min-w-0 shrink font-goat-semibold text-sm text-foreground">
            {title}
          </Text>
        )}
        {machine ? (
          <View className="rounded-full bg-subtle px-1.5 py-0.5">
            <Text numberOfLines={1} className="text-2xs text-foreground-muted">
              {machine}
            </Text>
          </View>
        ) : null}
        <View className="rounded-full bg-subtle px-1.5 py-0.5">
          <Text className={cn("font-goat-medium text-2xs", tone.text)}>{statusText}</Text>
        </View>
        <View className="flex-1" />
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={props.expanded ? gt("Hide report") : gt("Show report")}
          accessibilityState={{ expanded: props.expanded }}
          hitSlop={10}
          onPress={toggle}
          className="size-7 items-center justify-center"
        >
          <ThreadDisclosureChevron
            expanded={props.expanded}
            collapsedDirection="down"
            size={11}
            tintColor={props.iconSubtleColor}
          />
        </Pressable>
      </View>
      {props.expanded ? (
        <View className="gap-2 px-3.5 pt-1.5 pb-3">
          {report.body ? props.renderBody(report.body) : null}
          <View className="flex-row items-center gap-3">
            {report.observedByGoat ? (
              <Text className="text-xs text-foreground-muted">{gt("Observed by GOAT")}</Text>
            ) : null}
            {open !== null ? (
              <Pressable accessibilityRole="link" hitSlop={6} onPress={open} className="flex-row items-center gap-1">
                <Text className="font-goat-medium text-xs text-foreground-secondary">{gt("Open thread")}</Text>
                <SymbolView
                  name="arrow.up.right"
                  size={11}
                  weight="medium"
                  tintColor={props.iconSubtleColor}
                  type="monochrome"
                />
              </Pressable>
            ) : null}
          </View>
        </View>
      ) : preview ? (
        <Pressable accessibilityRole="button" accessibilityHint={gt("Show report")} onPress={toggle} className="px-3.5 pt-1 pb-3">
          <Text numberOfLines={2} className="text-sm text-foreground-secondary">
            {preview}
          </Text>
        </Pressable>
      ) : (
        <View className="pb-2.5" />
      )}
    </View>
  );
}
