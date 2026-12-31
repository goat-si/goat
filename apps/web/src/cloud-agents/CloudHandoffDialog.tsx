// Local work to a cloud agent. A person sees every file before anything is written, then the steps run in order: push, check, start.
// Nothing starts after a step that failed, and trying again goes on where it stopped.
import { useState } from "react";
import type { CloudAgentRepoTarget } from "@goat2/contracts-rs";
import { Button } from "../components/ui/button.tsx";
import { Dialog, DialogDescription, DialogFooter, DialogHeader, DialogPanel, DialogPopup, DialogTitle } from "../components/ui/dialog.tsx";
import { Select, SelectItem, SelectPopup, SelectTrigger, SelectValue } from "../components/ui/select.tsx";
import { Spinner } from "../components/ui/spinner.tsx";
import { Textarea } from "../components/ui/textarea.tsx";
import type { HostClient } from "../host/client.ts";
import { mightContainSecret } from "../composer/composerSecretDetector.ts";
import { useTextSecretCheck } from "../composer/useTextSecretCheck.tsx";
import { useWebT } from "../i18n/index.ts";
import { HandoffFiles } from "./HandoffFiles.tsx";
import { SwitchBack, type HandedOver } from "./SwitchBack.tsx";
import { isAnotherStart } from "./cloudAgentClient.ts";
import { askGate } from "./cloudCheck.ts";
import type { GateView } from "./cloudGate.ts";
import { closeCloudHandoff, handoffStarted, type HandoffRequest } from "./cloudHandoffState.ts";
import { handoffBlock, handoffBranch, handoffId, HandoffChangedError, HandoffMissedError, HandoffRemoteError, pushAgain, pushHandoff, readHandoffPreview, resumeAfter, safeSelection, type HandoffResume } from "./cloudHandoff.ts";
import { loadCloudAccounts, readCloudAccounts, useCloudAccounts } from "./cloudOverviews.ts";
import { useCloudRead } from "./cloudReads.ts";
import { cloudProviderMeta } from "./cloudProviders.ts";
import { forgetOpenStarts } from "./cloudStartKeys.ts";
import { choiceGone, currentChoices, limitLost, type CloudChoices } from "./cloudSpawn.ts";
import { accountRows, canPickAccount, capabilitiesOf, cloudTargetKey, defaultCloudTarget, findAccount, sameCloudTarget, type CloudTarget } from "./cloudTargets.ts";
import { handoffPort } from "./handoffPort.ts";
import { oneAtATime } from "./oneAtATime.ts";
import { choiceGoneMessage, limitMessage, promptBlock, startAndKeep, startRequest } from "./startCloudAgent.ts";
import type { CloudSessionRef } from "../ui-state/uiState.ts";
import { openCloudSession } from "./openCloudSession.ts";
import { keptPlace, useKeptText } from "../ui-state/keptText.ts";
import "../i18n/groups/cloudAgents.ts";

type Step = "idle" | "pushing" | "checking" | "starting" | "done";
interface Trouble { readonly message: string; readonly offer: "retry" | "anyway" | "another" }

const COMMIT_TITLE_MAX = 60;
const NO_PATHS: ReadonlySet<string> = new Set();

/** A branch name is public with the push, so it is never made from a text that may hold a key. */
const branchText = ({ prompt, title }: HandoffRequest) => [prompt, title].find((text) => text !== "" && !mightContainSecret(text)) ?? "";

function pushLabel(t: ReturnType<typeof useWebT>, offer: Trouble["offer"] | undefined, pushed: boolean): string {
  if (offer === "anyway") return t("cloudAgents.gate.startAnyway");
  if (offer === "another") return t("cloudAgents.openStart.another");
  if (pushed) return t("cloudAgents.handoff.startAgain");
  return t(offer ? "cloudAgents.handoff.tryAgain" : "cloudAgents.handoff.push");
}

function NoAccess({ gate, message, provider, busy, onAsk }: { readonly gate: GateView | null; readonly message: string | null; readonly provider: string; readonly busy: boolean; readonly onAsk: () => void }) {
  const t = useWebT();
  return (
    <div className="flex items-center gap-2">
      <p role="alert" data-cloud-handoff-access="" className="text-(--signal-danger) text-xs">{gate ? t(gate.title, { provider }) : message}</p>
      <Button size="xs" variant="outline" disabled={busy} data-cloud-handoff-ask="" onClick={onAsk}>{t("cloudAgents.gate.checkAgain")}</Button>
    </div>
  );
}

export function CloudHandoffDialog({ client, request }: { readonly client: HostClient; readonly request: HandoffRequest }) {
  const t = useWebT();
  const { checkout } = request;
  const accounts = useCloudAccounts(client);
  const [picked, setPicked] = useState<CloudTarget | null>(request.target);
  // An account can have reached its limit since the accounts were last read. Code proposes one only after reading them now, and only of this machine.
  const proposed = useCloudRead(request, "accounts", async () => {
    await loadCloudAccounts(client, null);
    return defaultCloudTarget(readCloudAccounts(client).filter((entry) => entry.machine === null && entry.status === "ready"));
  });
  const target = picked ?? (proposed.done ? proposed.value : null);
  const account = target ? findAccount(accounts, target) : null;
  // Kept with the text it began from: another text in the composer starts another task.
  const [keptPrompt, setPrompt] = useKeptText<string>(keptPlace("cloud-handoff", request.thread, checkout.cwd, request.prompt));
  const prompt = keptPrompt ?? request.prompt;
  const newBranch = () => handoffBranch(branchText(request), handoffId());
  const [branch, setBranch] = useState(newBranch);
  const [reads, setReads] = useState(0);
  // null: the files that are safe to send, as the dialog proposes them.
  const [chosen, setChosen] = useState<ReadonlySet<string> | null>(null);
  /** Files a person left out, and files Git does not take. A new look does not propose them again. */
  const [leftOut, setLeftOut] = useState<ReadonlySet<string>>(NO_PATHS);
  /** The commit is made and only its push is missing. The list is locked then. null: the list as it is shown. */
  const [resume, setResume] = useState<HandoffResume | null>(null);
  const [secrets, setSecrets] = useState(false);
  const [commits, setCommits] = useState(false);
  const [step, setStep] = useState<Step>("idle");
  const [pushed, setPushed] = useState(false);
  /** The handoff branch the folder is on. null: it did not move, or was switched back. */
  const [at, setAt] = useState<string | null>(null);
  /** One step at a time: a push and a switch back must never meet in the folder. */
  const [alone] = useState(oneAtATime);
  const [switching, setSwitching] = useState(false);
  /** The branch the folder came from, the files that were handed over and where they are now. */
  const [home, setHome] = useState<string | null>(null);
  const [handed, setHanded] = useState<{ readonly paths: ReadonlyArray<string>; readonly kept: HandedOver }>({ paths: [], kept: "folder" });
  const [asked, setAsked] = useState<CloudChoices>(request.choices);
  /** The person accepted that the access could not be verified. */
  const [unverified, setUnverified] = useState(false);
  const [asks, setAsks] = useState(0);
  const [trouble, setTrouble] = useState<Trouble | null>(null);
  const [session, setSession] = useState<CloudSessionRef | null>(null);
  const targetKey = target ? cloudTargetKey(target) : null;

  // The folder, once when the dialog opens and again on Try again. Nothing is written.
  const folder = useCloudRead(request, "folder:" + reads, async () => {
    let top = checkout.cwd;
    const reader = handoffPort(client, checkout, () => top);
    const status = await reader.status();
    top = status.workingTree.rootPath ?? checkout.cwd;
    return { root: top, preview: await readHandoffPreview(status, reader.list, checkout.remoteName) };
  });
  const read = folder.done ? folder.value : null;
  const root = read?.root ?? checkout.cwd;
  const preview = read?.preview ?? null;
  const unread = !folder.done || read ? null : folder.error instanceof Error ? folder.error.message : t("cloudAgents.handoff.gitFailed");
  const selected = chosen ?? (preview ? new Set([...safeSelection(preview)].filter((path) => !leftOut.has(path))) : NO_PATHS);
  // Whether the shown account reaches the repository, before anything can be pushed for it.
  const access = useCloudRead(target ? request : null, "access:" + targetKey + ":" + asks, async () =>
    target ? askGate(client, target, checkout.remoteUrl ? { remoteUrl: checkout.remoteUrl } : {}, false) : null);

  const provider = cloudProviderMeta(target?.providerId ?? "").label;
  const busy = step === "pushing" || step === "checking" || step === "starting";
  const port = handoffPort(client, checkout, () => root);
  const answered = access.done ? access.value : null;
  const known = !answered ? null : answered.ok ? { gate: answered.value.gate, visibility: answered.value.visibility, message: null } : { gate: null, visibility: null, message: answered.message };
  const reaches = known?.gate != null && known.gate.verdict !== "blocked";
  // The commit that waits for its push holds only what was confirmed for it.
  const block = resume ? null : preview ? handoffBlock(preview, selected, { secrets, commits }) : "commits";
  const wrongPrompt = prompt.trim() === "" ? null : promptBlock(prompt);
  // The model was chosen from one account's list. Another account runs its provider's default, and the dialog says so.
  const made: CloudChoices = sameCloudTarget(target, request.target) ? asked : { ...asked, model: null, effort: null };
  const offered = target ? capabilitiesOf(accounts, target) : null;
  const model = made.model === null ? t("cloudAgents.option.defaultModel", { provider: cloudProviderMeta(target?.providerId ?? "").label })
    : [offered?.models.find((entry) => entry.id === made.model)?.label ?? made.model, made.effort].filter(Boolean).join(" · ");
  const overLimit = target !== null && limitLost(made, offered);
  const ready = target !== null && !overLimit && prompt.trim() !== "" && wrongPrompt === null && !busy && !switching;
  const close = () => { if (!busy && !switching) closeCloudHandoff(); };

  /** Stops before a step for a model or an effort that is gone, and shows what is left. Trying again is a choice then. */
  const stopForGoneChoice = (): boolean => {
    const can = target ? capabilitiesOf(readCloudAccounts(client), target) : null;
    if (!target || !choiceGone(made, can)) return false;
    const { model: left, effort } = currentChoices(made, can);
    setAsked({ ...made, model: left, effort });
    setStep("idle");
    setTrouble({ message: choiceGoneMessage(target), offer: "retry" });
    return true;
  };

  const start = async (repo: CloudAgentRepoTarget, another: boolean) => {
    if (!target || stopForGoneChoice()) return;
    const input = { target, prompt, repos: [repo], choices: made };
    if (another) forgetOpenStarts();
    if (isAnotherStart(startRequest(client, input), target.machine)) {
      setStep("idle");
      return setTrouble({ message: t("cloudAgents.openStart.title") + " " + t("cloudAgents.openStart.help"), offer: "another" });
    }
    setStep("starting");
    const answer = await startAndKeep(client, input);
    if (!answer.ok) {
      setStep("idle");
      return setTrouble({ message: answer.outcome === "refused" ? answer.message : t("cloudAgents.start.unknown"), offer: "retry" });
    }
    handoffStarted(request, request.thread ? { thread: request.thread, session: answer.value.id, machine: target.machine, provider: target.providerId, at: answer.value.createdAt } : null);
    setPrompt(undefined);
    setSession({ id: answer.value.id, machine: target.machine });
    setStep("done");
  };

  const run = (offer: Trouble["offer"]) => alone(async () => {
    if (!target || !preview || stopForGoneChoice()) return;
    const anyway = unverified || offer === "anyway";
    setUnverified(anyway);
    setTrouble(null);
    if (!pushed) {
      setStep("pushing");
      if (at === null) setHome(preview.from);
      const paths = resume ? handed.paths : [...new Set([...handed.paths, ...selected])];
      try {
        const line = (prompt.trim().split("\n")[0] ?? "").slice(0, COMMIT_TITLE_MAX);
        if (resume) await pushAgain(port, resume, checkout.remoteName);
        else await pushHandoff(port, { seen: preview, paths: selected, branch, message: "Hand off to a cloud agent: " + line, remoteName: checkout.remoteName });
        setResume(null);
        setHanded({ paths, kept: "remote" });
        setPushed(true);
        setAt(branch);
      } catch (error) {
        // The branch may exist although a later step failed.
        const now = await port.status().then((status) => readHandoffPreview(status, port.list, checkout.remoteName)).catch(() => null);
        const here = now?.from ?? null;
        setAt(here !== null && (here === branch || here === at) ? here : null);
        const missed = error instanceof HandoffMissedError ? error.paths : [];
        const open = now?.files.some((file) => paths.includes(file.path)) ?? true;
        const landed = missed.length > 0 || (error instanceof HandoffRemoteError && error.landed);
        setHanded({ paths: paths.filter((path) => !missed.includes(path)), kept: landed ? "remote" : open ? "folder" : "local" });
        setStep("idle");
        const next = here === branch ? resumeAfter(error, branch) : null;
        setResume(next);
        // The step was refused before it touched the folder. The list still holds, and a person can change it.
        const untouched = now !== null && here === preview.from && here !== branch && !resume && !(error instanceof HandoffChangedError);
        if (!next && !untouched) {
          // What was chosen and confirmed was for another folder than this one, or nobody knows what else is in it by now.
          if (resume || !now || here === branch) setBranch(newBranch());
          const unticked = preview.files.filter((file) => !file.unlisted).map((file) => file.path);
          setLeftOut(new Set([...[...leftOut, ...unticked].filter((path) => !selected.has(path)), ...missed]));
          setChosen(null);
          setSecrets(false);
          setCommits(false);
          setReads(reads + 1);
        }
        if (missed.length > 0) return setTrouble({ message: t("cloudAgents.handoff.missed"), offer: "retry" });
        if (error instanceof HandoffChangedError) return setTrouble({ message: t("cloudAgents.handoff.changed"), offer: "retry" });
        const why = error instanceof HandoffRemoteError ? t("cloudAgents.handoff.otherRemote", { remote: checkout.remoteName, actual: error.message }) : error instanceof Error ? error.message : t("cloudAgents.handoff.gitFailed");
        return setTrouble({ message: next || untouched ? why : why + " " + t("cloudAgents.handoff.lookAgain"), offer: "retry" });
      }
    }
    setStep("checking");
    const repo = { ...(checkout.remoteUrl ? { remoteUrl: checkout.remoteUrl } : {}), branch };
    const answer = await askGate(client, target, repo, true);
    const verdict = answer.ok ? answer.value.gate.verdict : null;
    if (verdict !== "start" && !(verdict === "confirm" && anyway)) {
      setStep("idle");
      return setTrouble({ message: answer.ok ? t(answer.value.gate.title, { provider }) : answer.message, offer: verdict === "confirm" ? "anyway" : "retry" });
    }
    await start(repo, offer === "another");
  });
  const switchBack = async (to: string) => {
    const ran = await alone(() => {
      setSwitching(true);
      return port.checkout(to).finally(() => setSwitching(false));
    });
    if (!ran) throw new Error(t("cloudAgents.handoff.gitFailed"));
  };

  const progress = { idle: null, done: null, pushing: t("cloudAgents.handoff.pushing"), checking: t("cloudAgents.handoff.checking"), starting: t("cloudAgents.handoff.starting", { provider }) }[step];
  const without = request.without && !pushed && at === null && request.target && targetKey === cloudTargetKey(request.target) ? request.without : null;
  // The first line of the task is also the message of the commit that is pushed, so a key is asked about before the push.
  const canPush = ready && reaches && preview !== null && (pushed || block === null);
  const { bar, box, write, send } = useTextSecretCheck<CloudAgentRepoTarget | null>({ text: prompt, setText: setPrompt, canSend: (repo) => (repo ? ready && repo === without : canPush), destination: null, send: (repo) => {
    void (repo ? alone(async () => { setTrouble(null); await start(repo, trouble?.offer === "another"); }) : run(trouble?.offer ?? "retry"));
  } });
  const choices = accounts.flatMap(accountRows).filter((row) => canPickAccount(row.standing));
  // Without the push, going back ends this handoff: its branch exists already. The task text stays in the composer.
  const back = home !== null && at !== null && !busy
    ? <SwitchBack from={home} branch={at} paths={handed.paths} kept={handed.kept} disabled={busy} checkout={switchBack} onDone={() => { if (pushed) setAt(null); else closeCloudHandoff(); }} /> : null;

  if (step === "done") {
    return (
      <Dialog open onOpenChange={(open) => { if (!open) close(); }}>
        <DialogPopup data-cloud-handoff="done">
          <DialogHeader>
            <DialogTitle>{t("cloudAgents.start.started", { provider })}</DialogTitle>
            <DialogDescription>{t(at !== null ? "cloudAgents.handoff.doneMoved" : "cloudAgents.handoff.done", { branch })}</DialogDescription>
          </DialogHeader>
          {back ? <DialogPanel>{back}</DialogPanel> : null}
          <DialogFooter>
            <Button variant="outline" onClick={close}>{t("cloudAgents.handoff.close")}</Button>
            {session ? <Button data-slot="dialog-action" data-cloud-open-session="" onClick={() => { close(); openCloudSession(session); }}>{t("cloudAgents.session.open")}</Button> : null}
          </DialogFooter>
        </DialogPopup>
      </Dialog>
    );
  }
  return (
    <Dialog open onOpenChange={(open) => { if (!open) close(); }}>
      <DialogPopup className="max-w-xl" data-cloud-handoff={step}>
        <DialogHeader>
          <DialogTitle>{t("cloudAgents.handoff.title")}</DialogTitle>
          <DialogDescription>{t("cloudAgents.handoff.help")}</DialogDescription>
        </DialogHeader>
        <DialogPanel>
          {bar}
          {request.thread !== null ? (
            <Textarea aria-label={t("cloudAgents.handoff.task")} placeholder={t("cloudAgents.handoff.taskPlaceholder")} ref={box} value={prompt} disabled={busy} onChange={(event) => write(event.target.value)} data-cloud-handoff-task="" />
          ) : null}
          {wrongPrompt ? <p role="alert" className="text-(--signal-danger) text-xs">{wrongPrompt}</p> : null}
          <dl className="grid grid-cols-[auto_minmax(0,1fr)] items-center gap-x-4 gap-y-1.5 text-[13px]">
            <dt className="text-muted-foreground">{t("cloudAgents.handoff.account")}</dt>
            <dd className="min-w-0">
              <Select value={targetKey} disabled={busy || choices.length === 0} onValueChange={(key) => { const row = choices.find((entry) => entry.key === key); if (row) { setPicked(row.target); setUnverified(false); setTrouble(null); } }}>
                <SelectTrigger size="xs" variant="ghost" className="max-w-full" aria-label={t("cloudAgents.handoff.account")} data-cloud-handoff-account="">
                  <SelectValue>{account ? account.provider + " · " + account.account : t(proposed.done ? "cloudAgents.handoff.noAccount" : "cloudAgents.session.checking")}</SelectValue>
                </SelectTrigger>
                <SelectPopup align="start" alignItemWithTrigger={false}>
                  {choices.map((row) => <SelectItem key={row.key} value={row.key}>{row.provider + " · " + row.account}</SelectItem>)}
                </SelectPopup>
              </Select>
            </dd>
            <dt className="text-muted-foreground">{t("cloudAgents.handoff.branch")}</dt>
            <dd className="wrap-anywhere px-[calc(--spacing(2)-1px)] font-mono text-xs" data-cloud-handoff-branch="">{branch}</dd>
            {target && request.choices.model !== null ? <>
              <dt className="text-muted-foreground">{t("cloudAgents.option.model")}</dt>
              <dd className="wrap-anywhere px-[calc(--spacing(2)-1px)] text-xs" data-cloud-handoff-model="">{model}</dd>
            </> : null}
            {request.choices.limit.trim() !== "" ? <>
              <dt className="text-muted-foreground">{t("cloudAgents.limit.label")}</dt>
              <dd className="px-[calc(--spacing(2)-1px)] text-xs tabular-nums" data-cloud-handoff-limit="">{request.choices.limit.trim()}</dd>
            </> : null}
          </dl>
          {overLimit && target ? <p role="alert" data-cloud-limit-lost="" className="text-(--signal-danger) text-xs">{limitMessage(target)}</p> : null}
          {known && !reaches ? <NoAccess gate={known.gate} message={known.message} provider={provider} busy={busy} onAsk={() => setAsks(asks + 1)} /> : null}
          {known?.visibility === "public" ? <p data-cloud-handoff-public="" className="font-semibold text-xs">{t("cloudAgents.handoff.public")}</p> : null}
          {preview ? (
            <HandoffFiles preview={preview} selected={selected} onSelect={setChosen} locked={busy || switching || resume !== null} secrets={secrets} onSecrets={setSecrets} commits={commits} onCommits={setCommits} />
          ) : unread === null ? (
            <p role="status" className="inline-flex items-center gap-1.5 text-muted-foreground text-xs"><Spinner aria-hidden="true" className="size-3" />{t("cloudAgents.handoff.reading")}</p>
          ) : (
            <p role="alert" className="flex items-center gap-2 text-xs">{unread}<Button size="xs" variant="outline" onClick={() => setReads(reads + 1)}>{t("cloudAgents.handoff.tryAgain")}</Button></p>
          )}
          {at !== null ? null : <p className="text-muted-foreground text-xs leading-[17px]">{preview?.from ? t("cloudAgents.handoff.moves", { branch, from: preview.from }) : t("cloudAgents.handoff.movesDetached", { branch })}</p>}
          {trouble ? <p role="alert" data-cloud-handoff-trouble={trouble.offer} className="wrap-anywhere text-(--signal-danger) text-xs">{trouble.message}</p> : null}
          {trouble ? back : null}
        </DialogPanel>
        <DialogFooter>
          {progress ? <span role="status" className="me-auto inline-flex items-center gap-1.5 text-muted-foreground text-xs"><Spinner aria-hidden="true" className="size-3" />{progress}</span> : null}
          <Button variant="ghost" disabled={busy || switching} onClick={() => { setPrompt(undefined); close(); }}>{t("cloudAgents.handoff.cancel")}</Button>
          {without ? <Button variant="outline" disabled={!ready} data-cloud-handoff-without="" onClick={() => send(without)}>{t("cloudAgents.handoff.without")}</Button> : null}
          <Button data-slot="dialog-action" data-cloud-handoff-push="" disabled={!canPush} onClick={() => send(null)}>{pushLabel(t, trouble?.offer, pushed)}</Button>
        </DialogFooter>
      </DialogPopup>
    </Dialog>
  );
}
