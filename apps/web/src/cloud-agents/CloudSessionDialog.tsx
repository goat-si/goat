// One cloud session: where it is, what it cost, and the steps that fit its state. Opening it shows what this machine knows. Only a
// button that says so starts a machine or raises a cost.
import { useState, useSyncExternalStore, type ReactNode } from "react";
import type { CloudAgentControl, CloudAgentSessionState, MachineRef } from "@goat2/contracts-rs";
import { ProviderGlyph } from "@goat2/provider-icons";
import { Button } from "../components/ui/button.tsx";
import { Dialog, DialogDescription, DialogFooter, DialogHeader, DialogPanel, DialogPopup, DialogTitle } from "../components/ui/dialog.tsx";
import { Input } from "../components/ui/input.tsx";
import { Textarea } from "../components/ui/textarea.tsx";
import type { HostClient } from "../host/client.ts";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { openExternalUrl } from "../surfaces.shell.ts";
import { CloudStateMark } from "./CloudStateMark.tsx";
import { controlCloudSession, readCloudSession, type CloudFailure } from "./cloudAgentClient.ts";
import { openCloudDialog } from "./cloudDialogs.ts";
import { dollars, shortTime } from "./cloudFormat.ts";
import { pageUrl } from "./cloudGate.ts";
import { cloudState, cloudSteps, type CloudStep } from "./cloudLifecycle.ts";
import { loadCloudAccounts, useCloudAccounts } from "./cloudOverviews.ts";
import { cloudProviderMeta, knownCloudProvider } from "./cloudProviders.ts";
import { useCloudRead } from "./cloudReads.ts";
import { keepCloudSession, readCloudSessions, subscribeCloudSessions } from "./cloudSessions.ts";
import { limitCents } from "./cloudSpawn.ts";
import { capabilitiesOf, findAccount } from "./cloudTargets.ts";
import { keptPlace, unlessChanged, useKeptText } from "../ui-state/keptText.ts";
import "../i18n/groups/cloudAgents.ts";

const STEP_LABEL: Readonly<Record<CloudStep, WebTranslationKey>> = {
  sleep: "cloudAgents.step.sleep", wake: "cloudAgents.step.wake", keepAwake: "cloudAgents.step.keepAwake", cancelKeepAwake: "cloudAgents.step.cancelKeepAwake",
  raiseBudgetAndResume: "cloudAgents.step.raise", stop: "cloudAgents.step.stop",
};

function Fact({ label, children }: { readonly label: string; readonly children: ReactNode }) {
  return <><dt className="text-muted-foreground">{label}</dt><dd className="wrap-anywhere min-w-0">{children}</dd></>;
}

function LinkButton({ url, children }: { readonly url: string; readonly children: ReactNode }) {
  return <button type="button" onClick={() => void openExternalUrl(url)} className="cursor-pointer rounded-xs text-left underline underline-offset-2 outline-none focus-visible:ring-2 focus-visible:ring-ring">{children}</button>;
}

function Facts({ session, account, machine }: { readonly session: CloudAgentSessionState; readonly account: string; readonly machine: MachineRef | null }) {
  const t = useWebT();
  const pullRequest = pageUrl(session.pullRequestUrl);
  const { resources } = session;
  const spent = session.spentCents === undefined ? null : dollars(session.spentCents);
  const limit = session.maxCostCents === undefined ? null : dollars(session.maxCostCents);
  const used = resources ? [
    resources.cpuPercent === undefined ? null : t("cloudAgents.session.cpu", { percent: resources.cpuPercent }),
    resources.memoryPercent === undefined ? null : t("cloudAgents.session.memory", { percent: resources.memoryPercent }),
    resources.diskPercent === undefined ? null : t("cloudAgents.session.disk", { percent: resources.diskPercent }),
  ].filter(Boolean).join(" · ") : "";
  return (
    <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-1.5 text-[13px]" data-cloud-session-facts="">
      <Fact label={t("cloudAgents.session.account")}>{[account, machine?.name].filter(Boolean).join(" · ")}</Fact>
      {session.repository ? <Fact label={t("cloudAgents.session.repository")}>{[session.repository, session.branch].filter(Boolean).join(" · ")}</Fact> : null}
      {pullRequest ? <Fact label={t("cloudAgents.session.pullRequest")}><LinkButton url={pullRequest}>{pullRequest.replace(/^https:\/\//, "")}</LinkButton></Fact> : null}
      {spent || limit ? <Fact label={t("cloudAgents.session.cost")}>{spent && limit ? t("cloudAgents.session.costOf", { spent, limit }) : spent ?? t("cloudAgents.session.costLimit", { limit: limit ?? "" })}</Fact> : null}
      {used ? <Fact label={t("cloudAgents.session.usage")}>{used}</Fact> : null}
      <Fact label={t("cloudAgents.session.checked")}>{shortTime(session.updatedAt)}</Fact>
    </dl>
  );
}

export function CloudSessionDialog({ client, id, machine }: { readonly client: HostClient; readonly id: string; readonly machine: MachineRef | null }) {
  const t = useWebT();
  const accounts = useCloudAccounts(client);
  const [subscribe] = useState(() => (listener: () => void) => subscribeCloudSessions(client, listener));
  const rows = useSyncExternalStore(subscribe, () => readCloudSessions(client));
  const session = rows.find((row) => row.session.id === id && (row.machine?.nodeId ?? null) === (machine?.nodeId ?? null))?.session ?? null;
  const [busy, setBusy] = useState<string | null>(null);
  // undefined: nothing was pressed yet, so a first read that failed shows.
  const [pressed, setPressed] = useState<CloudFailure | null | undefined>(undefined);
  const [text = "", setText] = useKeptText<string>(keptPlace("cloud-message", machine?.nodeId, id));
  const [limit, setLimit] = useState("");
  const [stopping, setStopping] = useState(false);

  // What the host knows about this session: no refresh, so no provider is asked and nothing wakes.
  const opened = useCloudRead(client, "session:" + (machine?.nodeId ?? "") + ":" + id, async () => {
    void loadCloudAccounts(client, machine);
    const answer = await readCloudSession(client, id, machine, false);
    if (answer.ok) keepCloudSession(client, machine, answer.value);
    return answer;
  });
  const failure = pressed !== undefined ? pressed : opened.done && opened.value && !opened.value.ok ? opened.value : null;

  const close = () => openCloudDialog(null);
  const work = async (name: string, step: () => ReturnType<typeof readCloudSession>) => {
    setBusy(name);
    setPressed(null);
    const answer = await step();
    setBusy(null);
    if (answer.ok) keepCloudSession(client, machine, answer.value);
    else setPressed(answer);
    return answer.ok;
  };
  const act = (control: CloudAgentControl) => work(control.kind, () => controlCloudSession(client, id, control, machine));
  const check = () => void work("check", () => readCloudSession(client, id, machine, true));

  if (!session) {
    return (
      <Dialog open onOpenChange={(open) => { if (!open) close(); }}>
        <DialogPopup data-cloud-session-dialog="">
          <DialogHeader>
            <DialogTitle>{t(opened.done ? "cloudAgents.session.missing" : "cloudAgents.session.checking")}</DialogTitle>
            {failure ? <DialogDescription>{failure.message}</DialogDescription> : null}
          </DialogHeader>
        </DialogPopup>
      </Dialog>
    );
  }
  const { label: provider, driver } = cloudProviderMeta(session.providerId);
  const providerId = knownCloudProvider(session.providerId);
  const target = providerId ? { providerId, providerInstanceId: session.providerInstanceId, machine } : null;
  const account = target ? findAccount(accounts, target)?.account : undefined;
  const { steps, message } = cloudSteps(session, target ? capabilitiesOf(accounts, target) : null);
  // A provider can sleep in other states too. Its refusal says so, and only a person sends again.
  const wakes = message === "wake" || (message !== null && failure?.reason === "would_wake");
  const cents = limitCents(limit);
  const higher = typeof cents === "number" && cents > (session.maxCostCents ?? 0);
  const page = pageUrl(session.url);
  const send = async () => { if (await act({ kind: "send", text, ...(wakes ? { allowWake: true } : {}) })) setText(unlessChanged(text)); };
  const press = (step: CloudStep) => {
    if (step === "stop") setStopping(true);
    else if (step !== "raiseBudgetAndResume") void act({ kind: step });
  };
  return (
    <Dialog open onOpenChange={(open) => { if (!open) close(); }}>
      <DialogPopup className="max-w-xl" data-cloud-session-dialog={session.lifecycle}>
        <DialogHeader>
          <DialogTitle className="flex min-w-0 items-center gap-2 pe-8">
            <ProviderGlyph driver={driver} size={16} />
            <span dir="auto" className="min-w-0 truncate">{session.title || t("cloudAgents.session.untitled", { provider })}</span>
          </DialogTitle>
          <DialogDescription className="flex items-center gap-1.5" data-cloud-session-state="">
            <CloudStateMark lifecycle={session.lifecycle} />
            {t(cloudState(session.lifecycle).label)}
          </DialogDescription>
        </DialogHeader>
        <DialogPanel>
          <Facts session={session} account={provider + " · " + (account ?? session.providerInstanceId)} machine={machine} />
          {session.message ? <p className="wrap-anywhere text-[13px] leading-[19px]">{session.message}</p> : null}
          {session.lifecycle === "unknown" ? <p className="text-[13px] leading-[19px]">{t("cloudAgents.session.unknownHelp", { provider })}</p> : null}
          {steps.includes("raiseBudgetAndResume") ? (
            <div className="flex flex-wrap items-center gap-2" data-cloud-raise="">
              <Input size="compact" className="w-32" inputMode="decimal" value={limit} aria-label={t("cloudAgents.step.newLimit")} placeholder={t("cloudAgents.step.newLimit")} onChange={(event) => setLimit(event.target.value)} />
              <Button size="sm" data-cloud-step="raiseBudgetAndResume" disabled={!higher || busy !== null} onClick={() => { if (typeof cents === "number") void act({ kind: "raiseBudgetAndResume", maxCostCents: cents }); }}>
                {t("cloudAgents.step.raise")}
              </Button>
              {limit.trim() !== "" && !higher ? <p role="alert" className="w-full text-(--signal-danger) text-xs">{t("cloudAgents.step.higher")}</p> : null}
            </div>
          ) : null}
          {message !== null ? (
            <div className="flex flex-col items-end gap-2">
              <Textarea aria-label={t("cloudAgents.session.message")} placeholder={t("cloudAgents.session.message")} value={text} onChange={(event) => setText(event.target.value)} data-cloud-message="" />
              <Button size="sm" data-cloud-step={wakes ? "wakeAndSend" : "send"} disabled={text.trim() === "" || busy !== null} onClick={() => void send()}>
                {t(wakes ? "cloudAgents.step.wakeAndSend" : failure && failure.outcome !== "refused" && busy === null ? "cloudAgents.step.sendAgain" : "cloudAgents.step.send")}
              </Button>
            </div>
          ) : null}
          {failure ? <p role="alert" data-cloud-session-failure={failure.outcome} className="wrap-anywhere text-(--signal-danger) text-xs">
            {failure.reason === "would_wake" ? t("cloudAgents.session.wouldWake") : failure.message}
          </p> : null}
        </DialogPanel>
        <DialogFooter className="sm:flex-wrap sm:justify-start">
          {stopping ? <>
            <span className="self-center text-[13px]">{t("cloudAgents.step.stopAsk")}</span>
            <Button size="sm" variant="destructive" data-cloud-step="stopConfirm" disabled={busy !== null} onClick={() => { setStopping(false); void act({ kind: "stop" }); }}>{t("cloudAgents.step.stop")}</Button>
            <Button size="sm" variant="ghost" onClick={() => setStopping(false)}>{t("cloudAgents.step.keepRunning")}</Button>
          </> : <>
            {steps.filter((step) => step !== "raiseBudgetAndResume").map((step) => (
              <Button key={step} size="sm" variant="outline" data-cloud-step={step} disabled={busy !== null} onClick={() => press(step)}>{t(STEP_LABEL[step])}</Button>
            ))}
            <Button size="sm" variant="ghost" data-cloud-check="" disabled={busy !== null || session.sessionId === undefined} onClick={check}>{t(busy === "check" ? "cloudAgents.session.checking" : "cloudAgents.session.check")}</Button>
            {page ? <Button size="sm" variant="ghost" className="sm:ms-auto" onClick={() => void openExternalUrl(page)}>{t("cloudAgents.session.page", { provider })}</Button> : null}
          </>}
        </DialogFooter>
      </DialogPopup>
    </Dialog>
  );
}
