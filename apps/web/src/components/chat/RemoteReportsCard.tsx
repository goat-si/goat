import { useState, useSyncExternalStore, type ReactNode } from "react";
import { EnvironmentId } from "@goat2/contracts";
import type { ThreadCard } from "@goat2/contracts-rs";
import {
  findRemoteReportSource,
  remoteReportNamesOtherMachine,
  remoteReportPreview,
  shortThreadIdLabel,
  type RemoteReport,
  type RemoteReportStatus,
} from "@goat2/client/remote-reports";
export { parseRemoteReports, type RemoteReportsMessage } from "@goat2/client/remote-reports";
import { useNavigate } from "~/npm-shims/tanstack-react-router.tsx";
import { cardsSubscribeOf } from "../../lib/cardsSubscribe.ts";
import { useWebT } from "../../i18n/index.ts";
import { useOptionalHostClient } from "../../host/HostProvider.tsx";
import { GOAT2_ENVIRONMENT_ID } from "../../environment.ts";
import { locateOutcome } from "./MarkdownThreadLink.tsx";
import { CROSS_THREAD_SURFACE, CrossThreadRow } from "../../timeline/CrossThreadRow.tsx";
import { toastManager } from "../ui/toast.tsx";
import ChatMarkdown from "../ChatMarkdown.tsx";
import { cn } from "../../lib/utils";
import { MESSAGE_HEADING_LEVEL } from "./TimelineRowParts.tsx";
import { findRevealRef } from "./markdownFindContext.ts";

type WebT = ReturnType<typeof useWebT>;

const EMPTY_CARDS: Readonly<Record<string, ThreadCard>> = {};
const NO_SUBSCRIBE = () => () => {};
const READ_EMPTY_CARDS = () => EMPTY_CARDS;

export const REMOTE_REPORT_STATUS_TONE: Record<RemoteReportStatus, { readonly dot: string; readonly text: string }> = {
  completed: { dot: "bg-success", text: "text-success" },
  progress: { dot: "bg-info motion-safe:animate-pulse", text: "text-info" },
  needs_input: { dot: "bg-warning", text: "text-warning" },
  failed: { dot: "bg-destructive", text: "text-destructive" },
  unknown: { dot: "bg-muted-foreground/60", text: "text-muted-foreground" },
};

export function remoteReportStatusLabel(t: WebT, report: Pick<RemoteReport, "status" | "statusText">): string {
  switch (report.status) {
    case "completed":
      return t("chat.remoteReport.status.completed");
    case "progress":
      return t("chat.remoteReport.status.progress");
    case "needs_input":
      return t("chat.remoteReport.status.needsInput");
    case "failed":
      return t("chat.remoteReport.status.failed");
    default:
      return report.statusText.trim() || t("chat.remoteReport.status.unknown");
  }
}

function knownMachineNames(cards: Readonly<Record<string, ThreadCard>>): string[] {
  return Object.values(cards).flatMap((card) => (card.machine ? [card.machine.name.trim() || card.machine.nodeId] : []));
}

function describeCard(card: ThreadCard) {
  return { threadId: card.id, machineName: card.machine ? card.machine.name.trim() || card.machine.nodeId : null };
}

export function RemoteReportsCards(props: {
  readonly reports: ReadonlyArray<RemoteReport>;
  readonly outside: string;
  readonly timestamp?: ReactNode;
  /** Find reads the DOM, so a folded report body stays mounted (hidden) while find is open. */
  readonly findActive?: boolean;
}) {
  return (
    <>
      <div className={cn(CROSS_THREAD_SURFACE, "divide-y divide-border/60")} data-remote-reports="">
        {props.reports.map((report, index) => (
          <RemoteReportCard
            key={`${report.threadId ?? "report"}:${report.sequence ?? index}:${index}`}
            report={report}
            timestamp={props.timestamp}
            findActive={props.findActive === true}
          />
        ))}
      </div>
      {props.outside ? (
        <div className="px-1 text-sm text-muted-foreground" data-thread-find-text="">
          <ChatMarkdown text={props.outside} cwd={undefined} parseRawHtml={false} lineBreaks headingLevelOffset={MESSAGE_HEADING_LEVEL} />
        </div>
      ) : null}
    </>
  );
}

function RemoteReportCard({ report, findActive, timestamp }: {
  readonly report: RemoteReport;
  readonly findActive: boolean;
  readonly timestamp: ReactNode;
}) {
  const t = useWebT();
  const navigate = useNavigate();
  const client = useOptionalHostClient();
  const [expanded, setExpanded] = useState(false);
  const revealRef = findRevealRef(() => setExpanded(true));
  const [locating, setLocating] = useState(false);
  const cards = useSyncExternalStore(
    client ? cardsSubscribeOf(client) : NO_SUBSCRIBE,
    client ? () => client.getSnapshot().state.cards : READ_EMPTY_CARDS,
    READ_EMPTY_CARDS,
  );
  const source = findRemoteReportSource(Object.values(cards), report, describeCard);
  const machine = report.machine ?? (source?.machine ? source.machine.name : null);
  const title =
    source?.title.trim() ||
    (report.threadId ? shortThreadIdLabel(report.threadId) : t("chat.remoteReport.untitled", { machine: machine ?? "" }).trim());
  const tone = REMOTE_REPORT_STATUS_TONE[report.status];
  const statusLabel = remoteReportStatusLabel(t, report);
  const preview = remoteReportPreview(report.body);
  const canOpen = source !== null || (report.threadId !== null && client !== null);

  const open = () => {
    if (source) {
      const environmentId = source.machine ? EnvironmentId.make(source.machine.nodeId) : GOAT2_ENVIRONMENT_ID;
      void navigate({ to: `/${encodeURIComponent(environmentId)}/${encodeURIComponent(source.id)}` });
      return;
    }
    if (!client || report.threadId === null || locating) return;
    // No card here: the host asks the machines it is linked to, over Pen 2 or a hub alike (MarkdownThreadLink).
    setLocating(true);
    void client.locateThread(report.threadId).then((answer) => {
      setLocating(false);
      const outcome = locateOutcome(answer);
      // The report names its machine: a thread with this id on another machine is not the report's.
      const location = answer.ok ? answer.value : null;
      const otherMachine =
        report.machine !== null &&
        ((location?.outcome === "remote" &&
          location.machine !== undefined &&
          location.machine !== null &&
          location.machine.name.trim().toLowerCase() !== report.machine.trim().toLowerCase()) ||
          (location?.outcome === "local" && remoteReportNamesOtherMachine(report, knownMachineNames(cards))));
      if (otherMachine) {
        toastManager.add({ type: "info", title: t("chat.threadNotFound") });
        return;
      }
      if (outcome.kind === "open") {
        void navigate({ to: `/${encodeURIComponent(outcome.environmentId)}/${encodeURIComponent(outcome.threadId)}` });
        return;
      }
      toastManager.add({
        type: outcome.kind === "error" ? "error" : "info",
        title: outcome.title,
        ...(outcome.description ? { description: outcome.description } : {}),
      });
    });
  };

  return (
    <section aria-label={t("chat.remoteReport.region", { title })} data-remote-report-status={report.status}>
      <CrossThreadRow
        bot={null}
        name={title}
        machine={machine}
        report={{ ...tone, locating }}
        preview={preview}
        status={statusLabel}
        expanded={expanded}
        onToggle={() => setExpanded((value) => !value)}
        onOpen={canOpen ? open : null}
        openDetail={[
          canOpen ? t("chat.remoteReport.openThread") : t("chat.crossThread.unavailable"),
          title, machine,
        ].filter(Boolean).join(" · ")}
        keepMounted={findActive}
        bodyRef={revealRef}
        footer={
          <div className="flex items-center justify-end gap-3 border-t border-border/60 px-3 py-1 text-xs text-muted-foreground">
            {report.observedByGoat ? <span className="me-auto">{t("chat.remoteReport.observed")}</span> : null}
            {timestamp}
          </div>
        }
      >
        <div data-thread-find-text="" data-remote-report-body="">
          <ChatMarkdown text={report.body} cwd={undefined} parseRawHtml={false} lineBreaks headingLevelOffset={MESSAGE_HEADING_LEVEL} />
        </div>
      </CrossThreadRow>
    </section>
  );
}
