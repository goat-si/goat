// One external job in the main pane: what waits for the person, what runs, what came out of it, then what is finished. A job is a
// group of threads and has no conversation of its own, so there is no composer here. Its own chunk (jobSlots.tsx).
import { useState, type ReactNode } from "react";
import { goatBotPreviewText } from "@goat2/client/goat-bot-preview-text";
import type { ExternalJobActionFailure, ThreadCard } from "@goat2/contracts-rs";
import "../bot-home/botHome.css";
import { WorkerAnswerDock } from "../bot-home/WorkerAnswerDock.tsx";
import { artifactPanelTab } from "../artifacts/navigation.ts";
import { RelativeTimeLabel } from "../components/RelativeTimeLabel.tsx";
import { FileTextIcon, GitPullRequestArrowIcon } from "../components/solar/index.tsx";
import { Button } from "../components/ui/button.tsx";
import { useLocalMachineName } from "../fleet/fleetSnapshot.ts";
import { useOpenPrLink } from "../forge/openPullRequestLink.ts";
import { useHostSelector, useThread } from "../host/HostProvider.tsx";
import { threadKey } from "../host/threadIdentity.ts";
import "../i18n/groups/externalJobs.ts";
import { useWebT } from "../i18n/index.ts";
import { openArtifactInThreadPanel } from "../rightPanel/artifactPanel.ts";
import { rightPanelThreadRef } from "../rightPanel/rightPanelControls.ts";
import { JobClientIcon } from "./JobClientIcon.tsx";
import { archiveJob, machineNameOf, readJobThreadsNow, reasonOf, stopJob, type JobOutcome } from "./jobActions.ts";
import { loadJob, loadMoreThreads, useJobs, useJobsServed, useJobThreads, type JobsHost } from "./jobsStore.ts";
import { hasFinished, jobCardId, workingThreads, type ExternalJob, type JobArtifact, type JobPullRequest } from "./model.ts";

export interface JobMissionControlProps {
  readonly client: JobsHost;
  readonly jobId: string;
  readonly projectName: string | null;
  readonly onOpenThread: (key: string) => void;
  readonly onNewChat: () => void;
}

const keyOf = (card: ThreadCard) => threadKey(card.id, card.machine);
const sameCards = (a: ReadonlyArray<ThreadCard>, b: ReadonlyArray<ThreadCard>) => a.length === b.length && a.every((card, i) => card === b[i]);
/** The threads as they are now: the answer that listed them ages while the page is open. */
const useLiveCards = (cards: ReadonlyArray<ThreadCard>) => useHostSelector((s) => cards.map((card) => s.state.cards[keyOf(card)] ?? card), sameCards);
const waits = (card: ThreadCard) => card.needsYou !== null || card.status === "needs_you";
const works = (card: ThreadCard) => !waits(card) && (card.activeRunId != null || card.status === "running" || card.status === "queued");

function Section({ name, label, count, children }: { readonly name: string; readonly label: string; readonly count?: number; readonly children: ReactNode }) {
  return (
    <section data-job-section={name} aria-label={label} className="flex min-w-0 flex-col gap-2">
      <h2 className="flex items-baseline gap-1.5 font-medium text-muted-foreground text-xs">{label}{count === undefined ? null : <span className="font-normal tabular-nums">{count}</span>}</h2>
      {children}
    </section>
  );
}

const TILE = "flex min-w-0 flex-col gap-1 rounded-(--radius-card) bg-(--surface-code-well) p-3";
/** The open answer is a raised card itself, so what holds it is not one. */
const ANSWERING = "flex min-w-0 flex-col gap-1";
const LINK = "cursor-pointer outline-none focus-visible:ring-2 focus-visible:ring-ring";

function Place({ card }: { readonly card: ThreadCard }) {
  const t = useWebT();
  const here = useLocalMachineName();
  return <span className="min-w-0 truncate text-muted-foreground text-xs">{card.machine?.name || here || t("externalJobs.thisComputer")}</span>;
}

function AnswerDock({ card, onOpen }: { readonly card: ThreadCard; readonly onOpen: () => void }) {
  const key = keyOf(card);
  const thread = useThread(key, card.machine);
  return <WorkerAnswerDock key={key} card={card} threadId={key} thread={thread} loading={!thread.caughtUp} onOpen={onOpen} />;
}

/** Only an open answer reads its thread, so a job with many questions does not load all of them. */
function NeedsYouTile({ card, answering, onAnswer, onOpen }: { readonly card: ThreadCard; readonly answering: boolean; readonly onAnswer: () => void; readonly onOpen: () => void }) {
  const t = useWebT();
  const summary = card.needsYou?.summary || card.latestAnswerExcerpt;
  return (
    <li data-job-needs-you={keyOf(card)} className={answering ? ANSWERING : TILE}>
      <div className="flex min-w-0 items-center gap-2">
        <span dir="auto" className="min-w-0 flex-1 truncate font-medium text-foreground text-sm">{card.title}</span>
        <Button variant="ghost-muted" size="compact" aria-expanded={answering} aria-label={t(answering ? "externalJobs.closeAnswer" : "externalJobs.answer") + ": " + card.title} onClick={onAnswer}>{t(answering ? "externalJobs.closeAnswer" : "externalJobs.answer")}</Button>
        <Button variant="ghost-muted" size="compact" aria-label={t("externalJobs.openThread") + ": " + card.title} onClick={onOpen}>{t("externalJobs.openThread")}</Button>
      </div>
      <Place card={card} />
      {answering ? <div className="pt-1"><AnswerDock card={card} onOpen={onOpen} /></div>
        : summary ? <p dir="auto" className="line-clamp-2 text-foreground text-sm">{goatBotPreviewText(summary)}</p> : null}
    </li>
  );
}

function RunningTile({ card, onOpen }: { readonly card: ThreadCard; readonly onOpen: () => void }) {
  const t = useWebT();
  return (
    <li data-job-running={keyOf(card)} className="min-w-0 list-none">
      <button type="button" onClick={onOpen} className={TILE + " " + LINK + " w-full text-left hover:bg-accent"}>
        <span dir="auto" className="w-full truncate font-medium text-foreground text-sm">{card.title}</span>
        <Place card={card} />
        <span dir="auto" className="w-full truncate text-foreground text-xs">{goatBotPreviewText(card.latestAnswerExcerpt) || t("externalJobs.working")}</span>
      </button>
    </li>
  );
}

const CHIP = LINK + " inline-flex h-7 max-w-full items-center gap-1.5 rounded-(--radius-control) bg-(--surface-code-well) px-2 text-foreground text-xs hover:bg-accent";

function Outputs({ jobId, pullRequests, artifacts }: { readonly jobId: string; readonly pullRequests: ReadonlyArray<JobPullRequest>; readonly artifacts: ReadonlyArray<JobArtifact> }) {
  const t = useWebT();
  const panel = jobCardId(jobId);
  const openPullRequest = useOpenPrLink(rightPanelThreadRef(panel));
  if (pullRequests.length + artifacts.length === 0) return null;
  return (
    <Section name="outputs" label={t("externalJobs.outputs")} count={pullRequests.length + artifacts.length}>
      <div className="flex flex-wrap gap-1.5">
        {pullRequests.map(({ pullRequest: pr }) => (
          <button key={pr.url} type="button" data-job-pull-request={pr.number} aria-label={"#" + pr.number + " " + pr.title} onClick={(event) => { openPullRequest(event, pr.url); }} className={CHIP}>
            <GitPullRequestArrowIcon aria-hidden className="size-3.5 shrink-0" /><span className="shrink-0 tabular-nums">#{pr.number}</span><span dir="auto" className="min-w-0 truncate">{pr.title}</span>
          </button>
        ))}
        {artifacts.map((artifact) => (
          <button key={artifact.artifactId} type="button" data-job-artifact={artifact.artifactId} aria-label={t("externalJobs.artifact", { title: artifact.title })}
            onClick={() => openArtifactInThreadPanel(panel, artifactPanelTab(artifact))} className={CHIP}>
            <FileTextIcon aria-hidden className="size-3.5 shrink-0" /><span dir="auto" className="min-w-0 truncate">{artifact.title}</span>
          </button>
        ))}
      </div>
    </Section>
  );
}

/** The threads an action did not reach. The host may hold no card of a thread on a machine that is away: then the machine names it. */
function FailedThreads({ failed, onOpenThread }: { readonly failed: ReadonlyArray<ExternalJobActionFailure>; readonly onOpenThread: (key: string) => void }) {
  const t = useWebT();
  const here = useLocalMachineName() || t("externalJobs.thisComputer");
  const keys = failed.map(({ threadId, machine }) => threadKey(threadId, machine));
  const titles = useHostSelector((s) => keys.map((key) => s.state.cards[key]?.title ?? null), (a, b) => a.length === b.length && a.every((title, i) => title === b[i]));
  return (
    <ul className="flex max-h-40 flex-col gap-1 overflow-y-auto">
      {failed.map(({ machine, message }, i) => {
        const [key, title] = [keys[i] ?? "", titles[i] ?? null];
        return (
          <li key={key} data-job-failed-thread={key} className="flex min-w-0 flex-wrap items-baseline gap-x-2 text-xs">
            {title === null ? <span className="text-foreground">{t("externalJobs.threadOn", { machine: machineNameOf(machine) ?? here })}</span>
              : <button type="button" dir="auto" onClick={() => onOpenThread(key)} className={LINK + " max-w-full truncate rounded-(--radius-control) text-left text-foreground hover:underline"}>{title}</button>}
            <span className="min-w-0 text-muted-foreground">{[title === null ? null : machineNameOf(machine), reasonOf(message)].filter(Boolean).join(" · ")}</span>
          </li>
        );
      })}
    </ul>
  );
}

function Header({ client, job, projectName, onOpenThread }: { readonly client: JobsHost; readonly job: ExternalJob; readonly projectName: string | null; readonly onOpenThread: (key: string) => void }) {
  const t = useWebT();
  const [busy, setBusy] = useState(false);
  /** What the last action could not do. It stays here, beside the button to press again. */
  const [problem, setProblem] = useState<JobOutcome | null>(null);
  /** The last stop left threads out: Stop stays to try again, also when no other thread runs. */
  const [unstopped, setUnstopped] = useState(false);
  const { counts } = job;
  const act = (run: () => Promise<JobOutcome>, stopping = false) => {
    setBusy(true);
    setProblem(null);
    void run().then((outcome) => { setProblem(outcome.message === null ? null : outcome); setUnstopped((before) => (stopping ? outcome.failed.length > 0 || (before && !outcome.ok) : before)); }).finally(() => setBusy(false));
  };
  const working = workingThreads(counts);
  const status = [
    working > 0 ? t("sidebar.launch.dot.running", { count: working }) : null,
    counts.needsYou > 0 ? t(counts.needsYou === 1 ? "sidebar.launch.dot.needsYouOne" : "sidebar.launch.dot.needsYouOther", { count: counts.needsYou }) : null,
    counts.done > 0 ? t("sidebar.launch.dot.done", { count: counts.done }) : null,
    counts.failed > 0 ? t("externalJobs.failedCount", { count: counts.failed }) : null,
    counts.unavailable > 0 ? t("externalJobs.unavailable", { count: counts.unavailable }) : null,
  ].filter((part) => part !== null).join(" · ");
  return (
    <header data-job-header="" className="flex min-w-0 flex-wrap items-start gap-x-4 gap-y-3">
      <div className="flex min-w-0 flex-1 basis-72 flex-col gap-1">
        <h1 data-panel-title="" tabIndex={-1} className="flex min-w-0 items-center gap-2 font-semibold text-base text-foreground"><JobClientIcon client={job.client} className="size-4 shrink-0" /><span dir="auto" className="min-w-0 truncate">{job.title}</span></h1>
        <p className="truncate text-muted-foreground text-xs">{[t("externalJobs.origin", { client: job.client.label }), projectName, job.branch].filter(Boolean).join(" · ")}</p>
        <p data-job-status="" role="status" className="text-foreground text-sm tabular-nums">{status}</p>
        {problem === null ? null : (
          <div className="flex min-w-0 flex-col gap-1 pt-1">
            <p data-job-problem="" role="alert" className="text-foreground text-sm">{problem.message}</p>
            {problem.failed.length > 0 ? <FailedThreads failed={problem.failed} onOpenThread={onOpenThread} /> : null}
          </div>
        )}
      </div>
      <div className="flex shrink-0 items-center gap-2">
        <Button variant="outline" size="compact" data-job-mark-read="" disabled={busy || counts.unread === 0} onClick={() => act(() => readJobThreadsNow(client, job.id))}>{t("externalJobs.markRead")}</Button>
        {hasFinished(job) && !unstopped
          ? <Button variant="outline" size="compact" data-job-archive="" disabled={busy} onClick={() => act(() => archiveJob(client, job))}>{t(job.archived ? "externalJobs.unarchive" : "externalJobs.archive")}</Button>
          : <Button variant="outline" size="compact" data-job-stop="" disabled={busy || (counts.running === 0 && !unstopped)} onClick={() => act(() => stopJob(client, job, unstopped), true)}>{t("externalJobs.stop")}</Button>}
      </div>
    </header>
  );
}

function Notice({ state, title, help, children }: { readonly state: string; readonly title: string; readonly help?: string; readonly children: ReactNode }) {
  return (
    <div data-job-state={state} role="status" className="m-auto flex max-w-sm flex-col items-center gap-2 p-6 text-center">
      <p className="font-medium text-foreground text-sm">{title}</p>
      {help ? <p className="text-muted-foreground text-sm">{help}</p> : null}
      <div className="pt-1">{children}</div>
    </div>
  );
}

export function JobMissionControl({ client, jobId, projectName, onOpenThread, onNewChat }: JobMissionControlProps) {
  const t = useWebT();
  const served = useJobsServed(client);
  const listed = useJobs(client).active.find((job) => job.id === jobId);
  const at = useJobThreads(client, jobId);
  const active = useLiveCards(at.detail?.active ?? NO_CARDS);
  /** The question that is open. It stays open until it is answered, also when a newer one comes in. null: the person closed it. */
  const [answering, setAnswering] = useState<string | null | undefined>(undefined);
  const newChat = <Button variant="outline" size="compact" onClick={onNewChat}>{t("externalJobs.newChat")}</Button>;
  if (served === false) return <Notice state="unsupported" title={t("externalJobs.unsupported.title")} help={t("externalJobs.unsupported.help")}>{newChat}</Notice>;
  if (at.missing) return <Notice state="missing" title={t("externalJobs.missing.title")} help={t("externalJobs.missing.help")}>{newChat}</Notice>;
  const job = listed ?? at.detail?.job;
  if (!job || !at.detail) {
    return at.error === null
      ? <div data-job-state="loading" role="status" className="m-auto text-muted-foreground text-sm">{t("externalJobs.loadingJob")}</div>
      : <Notice state="failed" title={t("externalJobs.failed")} help={at.error}><Button variant="outline" size="compact" onClick={() => void loadJob(client, jobId)}>{t("externalJobs.retry")}</Button></Notice>;
  }
  const asking = active.filter(waits);
  const running = active.filter(works);
  const open = answering === null || asking.some((card) => keyOf(card) === answering) ? answering : asking[0] ? keyOf(asking[0]) : undefined;
  if (open !== answering) setAnswering(open);
  return (
    <div data-job-mission-control={jobId} data-worker-frame="" className="min-h-0 flex-1 overflow-y-auto">
      <div className="mx-auto flex w-full max-w-3xl flex-col gap-7 px-6 pt-6 pb-10">
        <Header key={jobId} client={client} job={job} projectName={projectName} onOpenThread={onOpenThread} />
        {asking.length > 0 ? (
          <Section name="needs-you" label={t("externalJobs.needsYou")} count={asking.length}>
            <ul className="flex flex-col gap-2">
              {asking.map((card) => <NeedsYouTile key={keyOf(card)} card={card} answering={open === keyOf(card)} onAnswer={() => setAnswering(open === keyOf(card) ? null : keyOf(card))} onOpen={() => onOpenThread(keyOf(card))} />)}
            </ul>
          </Section>
        ) : null}
        {running.length > 0 ? (
          <Section name="running" label={t("externalJobs.runningNow")} count={running.length}>
            <ul className="grid gap-2 sm:grid-cols-2">{running.map((card) => <RunningTile key={keyOf(card)} card={card} onOpen={() => onOpenThread(keyOf(card))} />)}</ul>
          </Section>
        ) : null}
        {at.detail.activeTruncated ? <p className="text-muted-foreground text-xs">{t("externalJobs.activeTruncated")}</p> : null}
        <Outputs jobId={jobId} pullRequests={at.detail.pullRequests} artifacts={at.detail.artifacts} />
        {at.completed.length > 0 ? (
          <Section name="completed" label={t("externalJobs.completed")} count={job.counts.done + job.counts.failed}>
            <ul className="-mx-2 flex flex-col gap-px">
              {at.completed.map((card) => (
                <li key={keyOf(card)} className="list-none">
                  <button type="button" data-job-completed={keyOf(card)} onClick={() => onOpenThread(keyOf(card))} className={LINK + " flex h-8 w-full min-w-0 items-center gap-3 rounded-(--radius-control) px-2 text-left hover:bg-accent"}>
                    <span dir="auto" className="min-w-0 truncate text-foreground text-sm">{card.title}</span>
                    {card.unread ? <span data-job-unread="" role="img" aria-label={t("sidebar.sections.status.done")} className="size-1.5 shrink-0 rounded-full bg-(--signal-unread)" /> : null}
                    <span className="flex-1" />
                    {card.status === "failed" ? <span data-job-failed="" className="shrink-0 text-error-foreground text-xs">{t("sidebar.sections.status.failed")}</span> : null}
                    {card.machine ? <span className="max-w-[30%] shrink-0 truncate text-muted-foreground text-xs">{card.machine.name}</span> : null}
                    <span className="shrink-0 text-muted-foreground text-xs tabular-nums"><RelativeTimeLabel timestamp={card.lastActivityAt ?? card.updatedAt} /></span>
                  </button>
                </li>
              ))}
            </ul>
            {at.next !== null || at.error !== null ? (
              <div className="flex items-center gap-2">
                <Button variant="outline" size="compact" data-job-more="" disabled={at.loading} onClick={() => void loadMoreThreads(client, jobId)}>{t(at.loading ? "externalJobs.loading" : at.error !== null ? "externalJobs.retry" : "externalJobs.more")}</Button>
                {at.error !== null ? <span role="alert" className="text-muted-foreground text-xs">{at.error}</span> : null}
              </div>
            ) : null}
          </Section>
        ) : null}
      </div>
    </div>
  );
}
const NO_CARDS: ReadonlyArray<ThreadCard> = [];
