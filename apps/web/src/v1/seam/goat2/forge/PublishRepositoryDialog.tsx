// Adapted from GOAT 1 PublishRepositoryDialog.tsx @ 916b5ccc1b2.
import { useEffect, useRef, useState } from "react";
import { newId } from "../../../../host/client.ts";
import type { ForgeProviderStatus, MachineRef, PendingRepositoryPublish, PublishRepositoryResult } from "@goat2/contracts-rs";
import type { ForgePort } from "./forgePort.ts";
import { Button } from "../../../components/ui/button";
import { Dialog } from "../../../components/ui/dialog";
import { Input } from "../../../components/ui/input";
import { WizardPopup, WizardHeader, WizardSteps, WizardPanel, WizardFooter } from "../../../components/ui/wizard";

// Outside the component: React Compiler does not compile try/finally.
async function publishRepository(c: {
  readonly port: ForgePort; readonly cwd: string; readonly threadId: string | null; readonly machine: MachineRef | undefined;
  readonly account: string | null | undefined; readonly repository: string; readonly visibility: "private" | "public";
  readonly remoteName: string; readonly protocol: "auto" | "ssh" | "https"; readonly pendingRef: { current: boolean };
  readonly onPublished: () => void; readonly setPending: (pending: boolean) => void; readonly setAttempted: (attempted: boolean) => void;
  readonly setAttemptAccount: (account: string | null) => void; readonly setRepository: (repository: string | null) => void;
  readonly setError: (error: string | null) => void; readonly setResult: (result: PublishRepositoryResult | null) => void;
  readonly setStep: (step: number) => void;
}) {
  const { port, cwd, threadId, machine, account, repository, visibility, remoteName, protocol, pendingRef, onPublished, setPending, setAttempted, setAttemptAccount, setRepository, setError, setResult, setStep } = c;
  if (!port.publishRepository || pendingRef.current || !account) return;
  const requestId = newId();
  pendingRef.current = true;
  setPending(true); setAttempted(true); setAttemptAccount(account); setRepository(repository); setError(null);
  try {
    const value = await port.publishRepository({ cwd, provider: "github", repository: repository.trim(), expectedAccount: account, visibility, remoteName: remoteName.trim() || "origin", protocol, ...(threadId ? { threadId } : { cwdOnlyIntent: "local_draft" as const }), ...(machine ? { machine } : {}) }, requestId);
    setResult(value); setStep(2); onPublished();
  } catch (cause) { setError(cause instanceof Error ? cause.message : "An error occurred."); onPublished(); }
  finally { pendingRef.current = false; setPending(false); }
}

export function PublishRepositoryDialog({ open, onOpenChange, port, cwd, threadId, machine, onPublished, openLink, resume }: {
  open: boolean; onOpenChange: (open: boolean) => void; port: ForgePort; cwd: string;
  threadId: string | null; machine?: MachineRef; onPublished: () => void; openLink: (url: string) => Promise<void>; resume?: PendingRepositoryPublish;
}) {
  const [providers, setProviders] = useState<readonly ForgeProviderStatus[]>([]);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [repositoryOverride, setRepository] = useState<string | null>(resume?.repository ?? null);
  const [visibility, setVisibility] = useState<"private" | "public">(resume?.visibility ?? "private");
  const [remoteName, setRemoteName] = useState(resume?.remoteName ?? "origin");
  const [protocol, setProtocol] = useState<"auto" | "ssh" | "https">(resume?.protocol ?? "ssh");
  const [advanced, setAdvanced] = useState(false);
  const [step, setStep] = useState(resume ? 1 : 0);
  const [pending, setPending] = useState(false);
  const pendingRef = useRef(false);
  const [attempted, setAttempted] = useState(!!resume);
  const [attemptAccount, setAttemptAccount] = useState<string | null>(resume?.expectedAccount ?? null);
  const [error, setError] = useState<string | null>(null);
  const [result, setResult] = useState<PublishRepositoryResult | null>(null);
  // ratchet-allow react-effect-hooks -- refresh provider discovery when the dialog or workspace changes
  useEffect(() => {
    if (!open) return;
    let cancelled = false;
    setLoadError(null);
    void port.listProviders?.(cwd, { ...(threadId ? { threadId } : {}), ...(machine ? { machine } : {}) })
      .then((items) => { if (!cancelled) setProviders(items); })
      .catch((cause: unknown) => { if (!cancelled) setLoadError(cause instanceof Error ? cause.message : "Provider status unavailable."); });
    return () => { cancelled = true; };
  }, [open, port, cwd, threadId, machine]);
  const github = providers.find((provider) => provider.kind === "github");
  const ready = github?.status === "available" && github.publishAuth?.status === "authenticated";
  const repository = repositoryOverride ?? (github?.publishAuth?.account ? `${github.publishAuth.account}/` : "");
  const repositoryParts = repository.trim().split("/");
  const validRepository = repositoryParts.length === 2 && repositoryParts.every((part) => part.trim().length > 0);
  const close = (next: boolean) => {
    if (pendingRef.current) return;
    onOpenChange(next);
    if (!next) { setStep(0); setRepository(null); setVisibility("private"); setRemoteName("origin"); setProtocol("ssh"); setAdvanced(false); setResult(null); setError(null); setAttempted(false); setAttemptAccount(null); }
  };
  const publish = () => publishRepository({
    port, cwd, threadId, machine, account: attemptAccount ?? github?.publishAuth?.account, repository, visibility, remoteName, protocol,
    pendingRef, onPublished, setPending, setAttempted, setAttemptAccount, setRepository, setError, setResult, setStep,
  });
  return <Dialog open={open} onOpenChange={close}><WizardPopup>
    <WizardHeader title="Publish repository" description="Pick where to host it, then point us at a repo to push to.">
      <WizardSteps steps={["Provider", "Repository", "Summary"]} currentStep={step} summaries={["GitHub", result?.repository.nameWithOwner ?? null, null]} showSummaries isStepDisabled={(index) => index > step || step === 2} onStepChange={setStep} />
    </WizardHeader>
    <WizardPanel>
      {step === 0 ? <div className="space-y-2"><p className="text-xs font-medium">Provider</p>
        <div className="rounded-lg border border-border px-3 py-3 text-sm">GitHub {github?.publishAuth?.account ? `(${github.publishAuth.account})` : ""}</div>
        <p className="text-xs text-muted-foreground">Publishing uses GitHub CLI authentication on the repository's machine.</p>
        <p className="text-xs text-muted-foreground">Organization repositories use this GitHub account's permissions.</p>
        {github?.detail && <p className="text-xs text-muted-foreground">{github.detail}</p>}
        {!ready && <p role="alert" className="text-xs text-muted-foreground">{loadError ?? (github?.status === "missing" ? github.installHint : "GitHub CLI account could not be verified. Check gh auth status and reopen this dialog.")}</p>}
        {providers.filter((p) => p.kind !== "github").map((p) => <div key={p.kind} className="rounded-lg border border-border px-3 py-2 text-xs text-muted-foreground">{p.label}: publishing is not supported yet.</div>)}
      </div> : step === 1 ? <div className="space-y-4">
        <p className="text-xs text-muted-foreground">GitHub account: {attemptAccount ?? github?.publishAuth?.account ?? "not verified"}. Organization repositories use this account's permissions.</p>
        {attempted && <p className="text-xs text-muted-foreground">Resume publishing as {attemptAccount}. If creation was uncertain, GOAT checks GitHub and will not attach or push to an existing repository.</p>}
        <label className="block space-y-1" htmlFor="publish-repository-path"><span className="text-xs font-medium">Repository</span><Input id="publish-repository-path" value={repository} onChange={(event) => setRepository(event.target.value)} placeholder={github?.publishAuth?.account ? `${github.publishAuth.account}/repository` : "owner/repository"} disabled={pending || attempted} /></label>
        <fieldset className="space-y-2" disabled={pending || attempted}><legend className="text-xs font-medium">Visibility</legend>{(["private", "public"] as const).map((value) => <label key={value} className="mr-4 text-sm"><input type="radio" name="publish-visibility" value={value} checked={visibility === value} onChange={() => setVisibility(value)} /> {value === "private" ? "Private" : "Public"}</label>)}</fieldset>
        <button type="button" aria-expanded={advanced} className="text-xs font-medium text-muted-foreground" onClick={() => setAdvanced((value) => !value)}>Advanced</button>
        {advanced && <div className="grid gap-3 sm:grid-cols-2"><label className="block space-y-1" htmlFor="publish-remote-name"><span className="text-xs font-medium">Remote</span><Input id="publish-remote-name" value={remoteName} onChange={(event) => setRemoteName(event.target.value)} disabled={pending || attempted} /></label>
        <label className="block space-y-1" htmlFor="publish-protocol"><span className="text-xs font-medium">Protocol</span><select id="publish-protocol" className="goat2-select h-8 w-full appearance-none rounded-md border border-input bg-background pl-2.5 pr-7 text-xs text-foreground" value={protocol} onChange={(event) => setProtocol(event.target.value as "auto" | "ssh" | "https")} disabled={pending || attempted}>{protocol === "auto" && <option value="auto">Auto</option>}<option value="ssh">SSH</option><option value="https">HTTPS</option></select></label></div>}
        {pending && <p role="status">Publishing repository to GitHub...</p>}{error && <p role="alert" className="text-xs text-destructive">{error}</p>}
      </div> : result && <div className="space-y-2"><h3 className="text-sm font-semibold">{result.status === "pushed" ? "Repository published" : "Repository created"}</h3><p className="text-xs">{result.repository.nameWithOwner}</p><p className="text-xs text-muted-foreground">{result.status === "pushed" ? `${result.branch} is now live on GitHub.` : `Remote "${result.remoteName}" is set up. Make a commit and push it to share your code.`}</p><Button variant="outline" size="sm" onClick={() => void openLink(result.repository.url).catch((cause: unknown) => setError(cause instanceof Error ? cause.message : "Could not open repository."))}>Open on GitHub</Button>{error && <p role="alert" className="text-xs text-destructive">{error}</p>}</div>}
    </WizardPanel>
    <WizardFooter>{step === 2 ? <Button onClick={() => close(false)}>Done</Button> : <><Button variant="outline" disabled={pending} onClick={() => step === 0 || attempted ? close(false) : setStep(0)}>{step === 0 || attempted ? "Cancel" : "Back"}</Button>{step === 0 ? <Button disabled={!ready} onClick={() => setStep(1)}>Next</Button> : <Button disabled={pending || !validRepository || !ready} onClick={() => void publish()}>{pending ? "Publishing..." : attempted ? "Resume publishing" : "Publish"}</Button>}</>}</WizardFooter>
  </WizardPopup></Dialog>;
}
