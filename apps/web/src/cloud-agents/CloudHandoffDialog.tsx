// Local work to a cloud agent. A person sees every file before anything is written, then the steps run in order: push, check, start.
// Nothing starts after a step that failed, and trying again goes on where it stopped.
import { useEffect, useState } from "react";
import type { CloudAgentRepoTarget, CloudAgentRepoVisibility } from "@goat2/contracts-rs";
import { Button } from "../components/ui/button.tsx";
import { Dialog, DialogDescription, DialogFooter, DialogHeader, DialogPanel, DialogPopup, DialogTitle } from "../components/ui/dialog.tsx";
import { Select, SelectItem, SelectPopup, SelectTrigger, SelectValue } from "../components/ui/select.tsx";
import { Spinner } from "../components/ui/spinner.tsx";
import { Textarea } from "../components/ui/textarea.tsx";
import type { HostClient } from "../host/client.ts";
import { useWebT } from "../i18n/index.ts";
import { HandoffFiles } from "./HandoffFiles.tsx";
import { SwitchBack } from "./SwitchBack.tsx";
import { isAnotherStart } from "./cloudAgentClient.ts";
import { askGate } from "./cloudCheck.ts";
import { openCloudDialog, type HandoffRequest } from "./cloudDialogs.ts";
import type { GateView } from "./cloudGate.ts";
import { handoffBlock, handoffBranch, handoffId, HandoffRemoteError, pushHandoff, readHandoffPreview, safeSelection, type HandoffPreview } from "./cloudHandoff.ts";
import { loadCloudAccounts, useCloudAccounts } from "./cloudOverviews.ts";
import { cloudProviderMeta } from "./cloudProviders.ts";
import { forgetOpenStarts } from "./cloudStartKeys.ts";
import { linkCloudThread } from "./cloudThreadLinks.ts";
import { accountRows, canPickAccount, cloudTargetKey, defaultCloudTarget, findAccount, type CloudTarget } from "./cloudTargets.ts";
import { handoffPort } from "./handoffPort.ts";
import { promptBlock, startAndShow, startRequest } from "./startCloudAgent.ts";
import "../i18n/groups/cloudAgents.ts";

type Step = "idle" | "pushing" | "checking" | "starting" | "done";
/** What went wrong, and what the main button offers instead of a plain retry. */
interface Trouble { readonly message: string; readonly offer: "retry" | "anyway" | "another" }
interface Access { readonly key: string; readonly gate: GateView | null; readonly visibility: CloudAgentRepoVisibility | null; readonly message: string | null }

const COMMIT_TITLE_MAX = 60;

export function CloudHandoffDialog({ client, request }: { readonly client: HostClient; readonly request: HandoffRequest }) {
  const t = useWebT();
  const { checkout } = request;
  const accounts = useCloudAccounts(client);
  const [picked, setPicked] = useState<CloudTarget | null>(request.target);
  const target = picked ?? defaultCloudTarget(accounts);
  const account = target ? findAccount(accounts, target) : null;
  const [prompt, setPrompt] = useState(request.prompt);
  const [branch] = useState(() => handoffBranch(request.prompt || request.title, handoffId()));
  const [root, setRoot] = useState(checkout.cwd);
  const [preview, setPreview] = useState<HandoffPreview | null>(null);
  const [unread, setUnread] = useState<string | null>(null);
  const [reads, setReads] = useState(0);
  const [selected, setSelected] = useState<ReadonlySet<string>>(new Set());
  const [secrets, setSecrets] = useState(false);
  const [commits, setCommits] = useState(false);
  const [access, setAccess] = useState<Access | null>(null);
  const [step, setStep] = useState<Step>("idle");
  const [pushed, setPushed] = useState(false);
  const [moved, setMoved] = useState(false);
  const [trouble, setTrouble] = useState<Trouble | null>(null);
  const targetKey = target ? cloudTargetKey(target) : null;

  // ratchet-allow react-effect-hooks -- reads the folder once when the dialog opens and again on Try again; nothing is written.
  useEffect(() => {
    let live = true;
    let top = checkout.cwd;
    const port = handoffPort(client, checkout, () => top);
    void port.status().then(async (status) => {
      top = status.workingTree.rootPath ?? checkout.cwd;
      const next = await readHandoffPreview(status, port.list);
      if (!live) return;
      setRoot(top);
      setPreview(next);
      setSelected(safeSelection(next));
      setUnread(null);
    }).catch((error: unknown) => { if (live) setUnread(error instanceof Error ? error.message : t("cloudAgents.handoff.gitFailed")); });
    return () => { live = false; };
  }, [client, reads]);
  // ratchet-allow react-effect-hooks -- the accounts may not be loaded when the dialog opens from a thread.
  useEffect(() => { if (accounts.length === 0) void loadCloudAccounts(client, null); }, [client]);
  // ratchet-allow react-effect-hooks -- asks whether the shown account reaches the repository before anything can be pushed for it.
  useEffect(() => {
    if (!target || targetKey === null) return;
    let live = true;
    void askGate(client, target, checkout.remoteUrl ? { remoteUrl: checkout.remoteUrl } : {}, false).then((answer) => {
      if (live) setAccess(answer.ok ? { key: targetKey, gate: answer.value.gate, visibility: answer.value.visibility, message: null } : { key: targetKey, gate: null, visibility: null, message: answer.message });
    });
    return () => { live = false; };
  }, [client, targetKey]);

  const provider = cloudProviderMeta(target?.providerId ?? "").label;
  const busy = step === "pushing" || step === "checking" || step === "starting";
  const port = handoffPort(client, checkout, () => root);
  const known = access !== null && access.key === targetKey ? access : null;
  const reaches = known?.gate != null && known.gate.verdict !== "blocked";
  const block = preview ? handoffBlock(preview, selected, { secrets, commits }) : "commits";
  const wrongPrompt = prompt.trim() === "" ? null : promptBlock(prompt);
  const ready = target !== null && prompt.trim() !== "" && wrongPrompt === null && !busy;
  const close = () => { if (!busy) openCloudDialog(null); };

  const start = async (repo: CloudAgentRepoTarget, another: boolean) => {
    if (!target) return;
    const input = { target, prompt, repos: [repo], choices: request.choices };
    if (another) forgetOpenStarts();
    if (isAnotherStart(startRequest(client, input), target.machine)) {
      setStep("idle");
      return setTrouble({ message: t("cloudAgents.openStart.title") + " " + t("cloudAgents.openStart.help"), offer: "another" });
    }
    setStep("starting");
    const answer = await startAndShow(client, input);
    if (!answer.ok) {
      setStep("idle");
      return setTrouble({ message: answer.outcome === "refused" ? answer.message : t("cloudAgents.start.unknown"), offer: "retry" });
    }
    if (request.thread) linkCloudThread({ thread: request.thread, session: answer.value.id, machine: target.machine, provider: target.providerId, at: answer.value.createdAt });
    request.done(true);
    setStep("done");
  };

  const run = async (offer: Trouble["offer"]) => {
    if (!target) return;
    setTrouble(null);
    if (!pushed) {
      setStep("pushing");
      try {
        const line = (prompt.trim().split("\n")[0] ?? "").slice(0, COMMIT_TITLE_MAX);
        await pushHandoff(port, { branch, paths: selected, message: "Hand off to a cloud agent: " + line, remoteName: checkout.remoteName });
        setPushed(true);
        setMoved(true);
      } catch (error) {
        // The branch may exist although a later step failed.
        const now = await port.status().catch(() => null);
        setMoved(now?.refName === branch);
        setStep("idle");
        return setTrouble({
          message: error instanceof HandoffRemoteError ? t("cloudAgents.handoff.otherRemote", { remote: checkout.remoteName, actual: error.message }) : error instanceof Error ? error.message : t("cloudAgents.handoff.gitFailed"),
          offer: "retry",
        });
      }
    }
    setStep("checking");
    const repo = { ...(checkout.remoteUrl ? { remoteUrl: checkout.remoteUrl } : {}), branch };
    const answer = await askGate(client, target, repo, true);
    const verdict = answer.ok ? answer.value.gate.verdict : null;
    if (verdict !== "start" && !(verdict === "confirm" && offer === "anyway")) {
      setStep("idle");
      return setTrouble({ message: answer.ok ? t(answer.value.gate.title, { provider }) : answer.message, offer: verdict === "confirm" ? "anyway" : "retry" });
    }
    await start(repo, offer === "another");
  };

  const label = trouble?.offer === "anyway" ? t("cloudAgents.gate.startAnyway") : trouble?.offer === "another" ? t("cloudAgents.openStart.another")
    : pushed ? t("cloudAgents.handoff.startAgain") : trouble ? t("cloudAgents.handoff.tryAgain") : t("cloudAgents.handoff.push");
  const progress = { idle: null, done: null, pushing: t("cloudAgents.handoff.pushing"), checking: t("cloudAgents.handoff.checking"), starting: t("cloudAgents.handoff.starting", { provider }) }[step];
  const without = request.without && !pushed && !moved && request.target && targetKey === cloudTargetKey(request.target) ? request.without : null;
  const choices = accounts.flatMap(accountRows).filter((row) => canPickAccount(row.standing));
  const back = preview?.from && moved && !busy
    ? <SwitchBack from={preview.from} branch={branch} paths={[...selected]} checkout={port.checkout} onDone={() => setMoved(false)} /> : null;

  if (step === "done") {
    return (
      <Dialog open onOpenChange={(open) => { if (!open) close(); }}>
        <DialogPopup data-cloud-handoff="done">
          <DialogHeader>
            <DialogTitle>{t("cloudAgents.start.started", { provider })}</DialogTitle>
            <DialogDescription>{t(moved ? "cloudAgents.handoff.doneMoved" : "cloudAgents.handoff.done", { branch })}</DialogDescription>
          </DialogHeader>
          {back ? <DialogPanel>{back}</DialogPanel> : null}
          <DialogFooter><Button data-slot="dialog-action" onClick={close}>{t("cloudAgents.handoff.close")}</Button></DialogFooter>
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
          {request.thread !== null ? (
            <Textarea aria-label={t("cloudAgents.handoff.task")} placeholder={t("cloudAgents.handoff.taskPlaceholder")} value={prompt} disabled={busy} onChange={(event) => setPrompt(event.target.value)} data-cloud-handoff-task="" />
          ) : null}
          {wrongPrompt ? <p role="alert" className="text-(--signal-danger) text-xs">{wrongPrompt}</p> : null}
          <dl className="grid grid-cols-[auto_minmax(0,1fr)] items-center gap-x-4 gap-y-1.5 text-[13px]">
            <dt className="text-muted-foreground">{t("cloudAgents.handoff.account")}</dt>
            <dd className="min-w-0">
              <Select value={targetKey} disabled={busy || choices.length === 0} onValueChange={(key) => { const row = choices.find((entry) => entry.key === key); if (row) { setPicked(row.target); setTrouble(null); } }}>
                <SelectTrigger size="xs" variant="ghost" className="max-w-full" aria-label={t("cloudAgents.handoff.account")} data-cloud-handoff-account="">
                  <SelectValue>{account ? account.provider + " · " + account.account : t("cloudAgents.handoff.noAccount")}</SelectValue>
                </SelectTrigger>
                <SelectPopup align="start" alignItemWithTrigger={false}>
                  {choices.map((row) => <SelectItem key={row.key} value={row.key}>{row.provider + " · " + row.account}</SelectItem>)}
                </SelectPopup>
              </Select>
            </dd>
            <dt className="text-muted-foreground">{t("cloudAgents.handoff.branch")}</dt>
            <dd className="wrap-anywhere px-[calc(--spacing(2)-1px)] font-mono text-xs" data-cloud-handoff-branch="">{branch}</dd>
          </dl>
          {known && !reaches ? <p role="alert" data-cloud-handoff-access="" className="text-(--signal-danger) text-xs">{known.gate ? t(known.gate.title, { provider }) : known.message}</p> : null}
          {known?.visibility === "public" ? <p data-cloud-handoff-public="" className="font-semibold text-xs">{t("cloudAgents.handoff.public")}</p> : null}
          {preview ? (
            <HandoffFiles preview={preview} selected={selected} onSelect={setSelected} locked={busy || moved} secrets={secrets} onSecrets={setSecrets} commits={commits} onCommits={setCommits} />
          ) : unread === null ? (
            <p role="status" className="inline-flex items-center gap-1.5 text-muted-foreground text-xs"><Spinner aria-hidden="true" className="size-3" />{t("cloudAgents.handoff.reading")}</p>
          ) : (
            <p role="alert" className="flex items-center gap-2 text-xs">{unread}<Button size="xs" variant="outline" onClick={() => setReads(reads + 1)}>{t("cloudAgents.handoff.tryAgain")}</Button></p>
          )}
          <p className="text-muted-foreground text-xs leading-[17px]">{preview?.from ? t("cloudAgents.handoff.moves", { branch, from: preview.from }) : t("cloudAgents.handoff.movesDetached", { branch })}</p>
          {trouble ? <p role="alert" data-cloud-handoff-trouble={trouble.offer} className="wrap-anywhere text-(--signal-danger) text-xs">{trouble.message}</p> : null}
          {trouble ? back : null}
        </DialogPanel>
        <DialogFooter>
          {progress ? <span role="status" className="me-auto inline-flex items-center gap-1.5 text-muted-foreground text-xs"><Spinner aria-hidden="true" className="size-3" />{progress}</span> : null}
          <Button variant="ghost" disabled={busy} onClick={close}>{t("cloudAgents.handoff.cancel")}</Button>
          {without ? <Button variant="outline" disabled={!ready} data-cloud-handoff-without="" onClick={() => { setTrouble(null); void start(without, trouble?.offer === "another"); }}>{t("cloudAgents.handoff.without")}</Button> : null}
          <Button data-slot="dialog-action" data-cloud-handoff-push="" disabled={!ready || !reaches || (!pushed && block !== null)} onClick={() => void run(trouble?.offer ?? "retry")}>{label}</Button>
        </DialogFooter>
      </DialogPopup>
    </Dialog>
  );
}
