// The card a `<remote_reports>` delivery draws instead of its raw frame (owner 2026-12-10): one row per report with the
// source thread's title (opens it), its machine, a status pill and a short preview; the clean report body opens below.
// Parsing is shared with the phone (@goat/client-runtime/remote-reports).
import { useState, useSyncExternalStore } from "react";
import { EnvironmentId } from "@goat/contracts";
import type { ThreadCard } from "@goat2/contracts-rs";
import {
  findRemoteReportSource,
  remoteReportNamesOtherMachine,
  remoteReportPreview,
  shortThreadIdLabel,
  type RemoteReport,
  type RemoteReportStatus,
} from "@goat/client-runtime/remote-reports";
export { parseRemoteReports, type RemoteReportsMessage } from "@goat/client-runtime/remote-reports";
import { useNavigate } from "@tanstack/react-router";
import { useWebT } from "../../../../i18n/index.ts";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { GOAT2_ENVIRONMENT_ID } from "../../goat2/environment.ts";
import { locateOutcome } from "./MarkdownThreadLink.tsx";
import { ArrowUpRightIcon, ChevronDownIcon } from "../../../components/solar";
import { toastManager } from "../../../components/ui/toast.tsx";
import ChatMarkdown from "../../../components/ChatMarkdown.tsx";
import { cn } from "../../../lib/utils";
import { MESSAGE_HEADING_LEVEL } from "../../../components/chat/TimelineRowParts.tsx";
import { findRevealRef } from "../../../components/chat/markdownFindContext.ts";

type WebT = ReturnType<typeof useWebT>;

const EMPTY_CARDS: Readonly<Record<string, ThreadCard>> = {};
const NO_SUBSCRIBE = () => () => {};
const READ_EMPTY_CARDS = () => EMPTY_CARDS;

/** Status accents: a dot and a quiet pill in the semantic signal colors; nothing else on the card is colored. */
export const REMOTE_REPORT_STATUS_TONE: Record<RemoteReportStatus, { readonly dot: string; readonly pill: string }> = {
  completed: { dot: "bg-success", pill: "bg-success/10 text-success" },
  progress: { dot: "bg-info motion-safe:animate-pulse", pill: "bg-info/10 text-info" },
  needs_input: { dot: "bg-warning", pill: "bg-warning/12 text-warning" },
  failed: { dot: "bg-destructive", pill: "bg-destructive/10 text-destructive" },
  unknown: { dot: "bg-muted-foreground/60", pill: "bg-muted text-muted-foreground" },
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

/** The machines this client knows as other than its own: those its remote cards run on. */
function knownMachineNames(cards: Readonly<Record<string, ThreadCard>>): string[] {
  return Object.values(cards).flatMap((card) => (card.machine ? [card.machine.name.trim() || card.machine.nodeId] : []));
}

function describeCard(card: ThreadCard) {
  return { threadId: card.id, machineName: card.machine ? card.machine.name.trim() || card.machine.nodeId : null };
}

export function RemoteReportsCards(props: {
  readonly reports: ReadonlyArray<RemoteReport>;
  readonly outside: string;
  /** Find reads the DOM, so a folded report body stays mounted (hidden) while find is open. */
  readonly findActive?: boolean;
}) {
  return (
    <div className="flex w-full min-w-0 flex-col gap-1.5" data-remote-reports="">
      {props.reports.map((report, index) => (
        <RemoteReportCard
          key={`${report.threadId ?? "report"}:${report.sequence ?? index}:${index}`}
          report={report}
          findActive={props.findActive === true}
        />
      ))}
      {props.outside ? (
        <div className="px-1 text-sm text-muted-foreground">
          <ChatMarkdown text={props.outside} cwd={undefined} parseRawHtml={false} lineBreaks headingLevelOffset={MESSAGE_HEADING_LEVEL} />
        </div>
      ) : null}
    </div>
  );
}

function RemoteReportCard({ report, findActive }: { readonly report: RemoteReport; readonly findActive: boolean }) {
  const t = useWebT();
  const navigate = useNavigate();
  const client = useOptionalHostClient();
  const [expanded, setExpanded] = useState(false);
  const revealRef = findRevealRef(() => setExpanded(true));
  const [locating, setLocating] = useState(false);
  const cards = useSyncExternalStore(
    client ? client.subscribe : NO_SUBSCRIBE,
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
    <section
      aria-label={t("chat.remoteReport.region", { title })}
      data-remote-report-status={report.status}
      className="min-w-0 rounded-2xl border border-border/60 bg-muted/45 text-sm text-foreground"
    >
      <div className="flex min-w-0 items-center gap-2 px-3 pt-2.5">
        <span aria-hidden className={cn("size-2 shrink-0 rounded-full", tone.dot)} />
        {canOpen ? (
          <button
            type="button"
            onClick={open}
            aria-busy={locating || undefined}
            data-remote-report-open=""
            className="min-w-0 truncate rounded-sm text-left font-medium hover:underline focus-visible:outline-2 focus-visible:outline-ring"
          >
            {title}
          </button>
        ) : (
          <span className="min-w-0 truncate font-medium">{title}</span>
        )}
        {machine ? (
          <span
            data-remote-report-machine=""
            className="shrink-0 rounded-full border border-border/70 bg-background/60 px-1.5 py-px text-2xs text-muted-foreground"
          >
            {machine}
          </span>
        ) : null}
        <span className={cn("shrink-0 rounded-full px-1.5 py-px text-2xs font-medium", tone.pill)} data-remote-report-pill="">
          {statusLabel}
        </span>
        <span className="flex-1" />
        <button
          type="button"
          aria-expanded={expanded}
          aria-label={expanded ? t("chat.remoteReport.hide") : t("chat.remoteReport.show")}
          data-scroll-anchor-ignore
          onClick={() => setExpanded((value) => !value)}
          className="-me-1 flex size-6 shrink-0 items-center justify-center rounded-md text-muted-foreground hover:bg-background/70 focus-visible:outline-2 focus-visible:outline-ring"
        >
          <ChevronDownIcon className={cn("size-3.5 transition-transform duration-150", expanded && "rotate-180")} />
        </button>
      </div>
      {expanded || findActive ? (
        <div
          ref={revealRef}
          hidden={!expanded}
          className={cn("px-3 pt-1.5 pb-3", !findActive && "max-h-[28rem] overflow-auto")}
          data-remote-report-body=""
        >
          {report.body ? (
            <ChatMarkdown text={report.body} cwd={undefined} parseRawHtml={false} lineBreaks headingLevelOffset={MESSAGE_HEADING_LEVEL} />
          ) : null}
          <div className="mt-2 flex items-center gap-3 text-xs text-muted-foreground">
            {report.observedByGoat ? <span>{t("chat.remoteReport.observed")}</span> : null}
            {canOpen ? (
              <button
                type="button"
                onClick={open}
                className="inline-flex items-center gap-1 font-medium text-foreground/80 hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring"
              >
                {t("chat.remoteReport.openThread")}
                <ArrowUpRightIcon className="size-3.5" />
              </button>
            ) : null}
          </div>
        </div>
      ) : null}
      {expanded ? null : preview ? (
        <button
          type="button"
          onClick={() => setExpanded(true)}
          data-scroll-anchor-ignore
          className="block w-full px-3 pt-1 pb-2.5 text-left text-muted-foreground focus-visible:outline-2 focus-visible:outline-ring"
        >
          <span className="line-clamp-2">{preview}</span>
        </button>
      ) : (
        <div className="pb-2.5" />
      )}
    </section>
  );
}
