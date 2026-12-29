// The details card of an open cloud session: where it runs, what it made and cost, and its machine's controls. A fact that the provider
// does not tell has no row. This machine has no folder of the session, so there is no Git state to load.
import type { ReactNode } from "react";
import { BotIcon, CircleAlertIcon, CircleCheckIcon, CircleDashedIcon, CircleStopIcon, ClockIcon, CloudIcon, CpuIcon, ExternalLinkIcon, FileDiffIcon, FolderGitIcon, GitBranchIcon, GitPullRequestArrowIcon, MoonIcon, RefreshCwIcon, SunIcon, TagIcon } from "../components/solar";
import { ThreadDetailsControl } from "../components/chat/ThreadDetailsControl";
import { ThreadDetailsSection } from "../components/chat/ThreadDetailsSection";
import { THREAD_DETAILS_PANEL_ICON_CLASS, THREAD_DETAILS_PANEL_LOCKED_ROW_CLASS } from "../components/chat/threadDetailsPanelStyles";
import type { ThreadDetailsDensity } from "../details/V1ThreadDetailsPopover.tsx";
import { HintTooltip } from "../HintTooltip.tsx";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { openExternalUrl } from "../surfaces.shell.ts";
import { CloudStateMark } from "./CloudStateMark.tsx";
import { dollars, shortTime } from "./cloudFormat.ts";
import { pageUrl } from "./cloudGate.ts";
import { cloudState, type CloudStep } from "./cloudLifecycle.ts";
import { cloudModelName } from "./cloudModelName.ts";
import type { OpenCloudThread } from "./useCloudThread.ts";
import "../i18n/groups/cloudAgents.ts";

const STEP_LABEL: Readonly<Record<Exclude<CloudStep, "raiseBudgetAndResume">, WebTranslationKey>> = {
  sleep: "cloudAgents.step.sleep", wake: "cloudAgents.step.wake", keepAwake: "cloudAgents.step.keepAwake", cancelKeepAwake: "cloudAgents.step.cancelKeepAwake", stop: "cloudAgents.step.stop",
};

const STEP_ICON = { sleep: MoonIcon, wake: SunIcon, keepAwake: SunIcon, cancelKeepAwake: MoonIcon, stop: CircleStopIcon } as const;

/** A session that asks or works has the list's own mark. Any other state has a quiet icon, as every other row. */
function StateIcon({ lifecycle }: { readonly lifecycle: string }) {
  const { tone } = cloudState(lifecycle);
  if (tone === "needs" || tone === "working") return <CloudStateMark lifecycle={lifecycle} />;
  const Icon = tone === "failed" ? CircleAlertIcon : lifecycle === "sleeping" ? MoonIcon : lifecycle === "pr_ready" ? CircleCheckIcon : CircleDashedIcon;
  return <Icon className={THREAD_DETAILS_PANEL_ICON_CLASS} />;
}

function Fact({ name, icon, text }: { readonly name: string; readonly icon: ReactNode; readonly text: string }) {
  return (
    <div className={"flex items-center " + THREAD_DETAILS_PANEL_LOCKED_ROW_CLASS} data-cloud-fact={name}>
      <span className="flex size-4 shrink-0 items-center justify-center">{icon}</span>
      <HintTooltip label={text}><span className="min-w-0 truncate">{text}</span></HintTooltip>
    </div>
  );
}

export function CloudThreadDetails({ thread, density, onStop }: { readonly thread: OpenCloudThread; readonly density: ThreadDetailsDensity; readonly onStop: () => void }) {
  const t = useWebT();
  const { session, provider, account, machine, can, busy, steps } = thread;
  const pullRequest = pageUrl(session.pullRequestUrl);
  const page = pageUrl(session.url);
  const spent = session.spentCents === undefined ? null : dollars(session.spentCents);
  const limit = session.maxCostCents === undefined ? null : dollars(session.maxCostCents);
  const { resources, diffStats } = session;
  const used = resources ? [
    resources.cpuPercent === undefined ? null : t("cloudAgents.session.cpu", { percent: resources.cpuPercent }),
    resources.memoryPercent === undefined ? null : t("cloudAgents.session.memory", { percent: resources.memoryPercent }),
    resources.diskPercent === undefined ? null : t("cloudAgents.session.disk", { percent: resources.diskPercent }),
  ].filter(Boolean).join(" · ") : "";
  const model = cloudModelName(session, can, t);
  const cost = spent && limit ? t("cloudAgents.session.costOf", { spent, limit }) : spent ?? t("cloudAgents.session.costLimit", { limit: limit ?? "" });
  const icon = THREAD_DETAILS_PANEL_ICON_CLASS;
  return (
    <div data-cloud-thread-details="">
      <ThreadDetailsSection headingId="cloud-details-environment" title={t("cloudAgents.details.environment")} separated={false} showHeading={false}>
        <Fact name="account" icon={<CloudIcon className={icon} />} text={[t("cloudAgents.sidebar.title"), provider.label, account, machine?.name].filter(Boolean).join(" · ")} />
        <Fact name="state" icon={<StateIcon lifecycle={session.lifecycle} />} text={t(session.lifecycle === "unknown" && session.sessionId !== undefined ? "cloudAgents.state.unknownMessage" : cloudState(session.lifecycle).label)} />
        {session.repository ? <Fact name="repository" icon={<FolderGitIcon className={icon} />} text={session.repository.replace(/^github\.com\//, "")} /> : null}
        {session.branch ? <Fact name="branch" icon={<GitBranchIcon className={icon} />} text={session.branch} /> : null}
        {pullRequest ? (
          <ThreadDetailsControl data-cloud-fact="pullRequest" onClick={() => void openExternalUrl(pullRequest)}>
            <GitPullRequestArrowIcon className={icon} /><span className="min-w-0 truncate">{pullRequest.replace(/^https:\/\/(github\.com\/)?/, "")}</span>
          </ThreadDetailsControl>
        ) : null}
        {diffStats ? <Fact name="changes" icon={<FileDiffIcon className={icon} />} text={t("cloudAgents.details.changes", { files: diffStats.filesChanged, added: diffStats.linesAdded, removed: diffStats.linesRemoved })} /> : null}
        {model && density !== "essential" ? <Fact name="model" icon={<BotIcon className={icon} />} text={model} /> : null}
        {(spent || limit) && density !== "essential" ? <Fact name="cost" icon={<TagIcon className={icon} />} text={t("cloudAgents.session.cost") + " " + cost} /> : null}
        {used && density === "full" ? <Fact name="machine" icon={<CpuIcon className={icon} />} text={used} /> : null}
        {density === "full" ? <Fact name="checked" icon={<ClockIcon className={icon} />} text={t("cloudAgents.session.checked") + " " + shortTime(session.updatedAt)} /> : null}
      </ThreadDetailsSection>
      <ThreadDetailsSection headingId="cloud-details-controls" title={t("cloudAgents.details.controls")} showHeading={false} separated={density === "full"}>
        {thread.checks ? (
          <ThreadDetailsControl data-cloud-check="" disabled={busy !== null} onClick={thread.check}>
            <RefreshCwIcon className={icon} />{t(busy === "check" ? "cloudAgents.session.checking" : "cloudAgents.session.check")}
          </ThreadDetailsControl>
        ) : null}
        {steps.map((step) => {
          if (step === "raiseBudgetAndResume") return null;
          const StepIcon = STEP_ICON[step];
          return <ThreadDetailsControl key={step} data-cloud-step={step} disabled={busy !== null} onClick={() => { if (step === "stop") onStop(); else void thread.act({ kind: step }); }}>
            <StepIcon className={icon} />{t(STEP_LABEL[step])}
          </ThreadDetailsControl>;
        })}
        {page ? (
          <ThreadDetailsControl data-cloud-page="" onClick={() => void openExternalUrl(page)}>
            <ExternalLinkIcon className={icon} /><span className="min-w-0 truncate">{t("cloudAgents.session.page", { provider: provider.label })}</span>
          </ThreadDetailsControl>
        ) : null}
      </ThreadDetailsSection>
    </div>
  );
}
