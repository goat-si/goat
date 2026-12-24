// Adapted from GOAT 1 PublishRepositoryDialog.tsx @ 916b5ccc1b2.
import { useEffect, useId, useRef, useState } from "react";
import { ChevronRightIcon } from "../components/solar";
import { newId } from "../host/client.ts";
import type { ForgeProviderStatus, MachineRef, PendingRepositoryPublish, PublishRepositoryResult } from "@goat2/contracts-rs";
import type { ForgePort } from "./forgePort.ts";
import { Button } from "../components/ui/button";
import { Dialog } from "../components/ui/dialog";
import { Input } from "../components/ui/input";
import { DisclosureFold } from "../motion/index.ts";
import { WizardPopup, WizardHeader, WizardSteps, WizardPanel, WizardFooter } from "../components/ui/wizard";
import { useWebT, webT } from "../i18n/index.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";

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
  } catch (cause) { setError(cause instanceof Error ? localizeHostError(cause.message) : webT("forge.publish.errorFallback")); onPublished(); }
  finally { pendingRef.current = false; setPending(false); }
}

export function PublishRepositoryDialog({ open, onOpenChange, port, cwd, threadId, machine, onPublished, openLink, resume }: {
  open: boolean; onOpenChange: (open: boolean) => void; port: ForgePort; cwd: string;
  threadId: string | null; machine?: MachineRef; onPublished: () => void; openLink: (url: string) => Promise<void>; resume?: PendingRepositoryPublish;
}) {
  const t = useWebT();
  const id = useId();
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
      .catch((cause: unknown) => { if (!cancelled) setLoadError(cause instanceof Error ? localizeHostError(cause.message) : webT("forge.publish.providerUnavailable")); });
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
    <WizardHeader title={t("forge.publish.title")} description={t("forge.publish.description")}>
      <WizardSteps steps={[t("forge.publish.stepProvider"), t("forge.publish.stepRepository"), t("forge.publish.stepSummary")]} currentStep={step} summaries={["GitHub", result?.repository.nameWithOwner ?? null, null]} showSummaries isStepDisabled={(index) => index > step || step === 2} onStepChange={setStep} />
    </WizardHeader>
    <WizardPanel>
      {step === 0 ? <div className="space-y-2"><p className="text-xs font-medium">{t("forge.publish.stepProvider")}</p>
        <div className="rounded-lg border border-border px-3 py-3 text-sm">GitHub {github?.publishAuth?.account ? `(${github.publishAuth.account})` : ""}</div>
        <p className="text-xs text-muted-foreground">{t("forge.publish.authNote")}</p>
        <p className="text-xs text-muted-foreground">{t("forge.publish.orgNote")}</p>
        {github?.detail && <p className="text-xs text-muted-foreground">{github.detail}</p>}
        {!ready && <p role="alert" className="text-xs text-muted-foreground">{loadError ?? (github?.status === "missing" ? github.installHint : t("forge.publish.notVerifiedAlert"))}</p>}
        {providers.filter((p) => p.kind !== "github").map((p) => <div key={p.kind} className="rounded-lg border border-border px-3 py-2 text-xs text-muted-foreground">{t("forge.publish.notSupported", { provider: p.label })}</div>)}
      </div> : step === 1 ? <div className="space-y-4">
        <p className="text-xs text-muted-foreground">{t("forge.publish.accountLine", { account: attemptAccount ?? github?.publishAuth?.account ?? t("forge.publish.accountNotVerified") })}</p>
        {attempted && <p className="text-xs text-muted-foreground">{t("forge.publish.resumeAs", { account: attemptAccount ?? "" })}</p>}
        <label className="block space-y-1" htmlFor={`${id}-repo`}><span className="text-xs font-medium">{t("forge.publish.stepRepository")}</span><Input id={`${id}-repo`} value={repository} onChange={(event) => setRepository(event.target.value)} placeholder={github?.publishAuth?.account ? t("forge.publish.ownerPlaceholder", { owner: github.publishAuth.account }) : t("forge.publish.placeholder")} disabled={pending || attempted} /></label>
        <fieldset className="space-y-2" disabled={pending || attempted}><legend className="text-xs font-medium">{t("forge.publish.visibility")}</legend>{(["private", "public"] as const).map((value) => <label key={value} className="mr-4 inline-flex cursor-pointer items-center gap-1.5 text-sm"><input type="radio" name={`${id}-visibility`} value={value} checked={visibility === value} onChange={() => setVisibility(value)} className="accent-[var(--fg-primary)]" /> {value === "private" ? t("forge.publish.private") : t("forge.publish.public")}</label>)}</fieldset>
        <div><button type="button" aria-expanded={advanced} aria-controls="publish-advanced-options" className="inline-flex cursor-pointer items-center gap-1 rounded-sm px-1 py-0.5 text-xs font-medium text-muted-foreground transition-colors duration-[90ms] ease-out hover:duration-0 hover:text-foreground motion-reduce:transition-none focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring" onClick={() => setAdvanced((value) => !value)}><ChevronRightIcon aria-hidden="true" className={`size-3.5 transition-transform duration-150 motion-reduce:transition-none ${advanced ? "rotate-90" : ""}`} />{t("forge.publish.advanced")}</button>
        <DisclosureFold open={advanced} id="publish-advanced-options">{() => <div className="grid gap-3 pt-4 sm:grid-cols-2"><label className="block space-y-1" htmlFor={`${id}-remote`}><span className="text-xs font-medium">{t("forge.publish.remote")}</span><Input id={`${id}-remote`} value={remoteName} onChange={(event) => setRemoteName(event.target.value)} disabled={pending || attempted} /></label>
        <label className="block space-y-1" htmlFor={`${id}-protocol`}><span className="text-xs font-medium">{t("forge.publish.protocol")}</span><select id={`${id}-protocol`} className="goat2-select h-8 w-full appearance-none rounded-md border border-input bg-[var(--surface-code-well)] pl-2.5 pr-7 text-xs text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring" value={protocol} onChange={(event) => setProtocol(event.target.value as "auto" | "ssh" | "https")} disabled={pending || attempted}>{protocol === "auto" && <option value="auto">{t("forge.publish.auto")}</option>}<option value="ssh">SSH</option><option value="https">HTTPS</option></select></label></div>}</DisclosureFold></div>
        {pending && <p role="status" className="text-xs text-muted-foreground">{t("forge.publish.publishing")}</p>}{error && <p role="alert" className="text-xs text-[var(--goat2-danger-text)]">{error}</p>}
      </div> : result && <div className="space-y-2"><h3 className="text-sm font-semibold">{result.status === "pushed" ? t("forge.publish.published") : t("forge.publish.created")}</h3><p className="text-xs">{result.repository.nameWithOwner}</p><p className="text-xs text-muted-foreground">{result.status === "pushed" ? t("forge.publish.liveOn", { branch: result.branch }) : t("forge.publish.remoteSetUp", { remote: result.remoteName })}</p><Button variant="outline" size="sm" onClick={() => void openLink(result.repository.url).catch((cause: unknown) => setError(cause instanceof Error ? localizeHostError(cause.message) : t("forge.publish.openFailed")))}>{t("forge.publish.openOnGithub")}</Button>{error && <p role="alert" className="text-xs text-[var(--goat2-danger-text)]">{error}</p>}</div>}
    </WizardPanel>
    <WizardFooter>{step === 2 ? <Button onClick={() => close(false)}>{t("forge.publish.done")}</Button> : <><Button variant="outline" disabled={pending} onClick={() => step === 0 || attempted ? close(false) : setStep(0)}>{step === 0 || attempted ? t("forge.publish.cancel") : t("forge.publish.back")}</Button>{step === 0 ? <Button disabled={!ready} onClick={() => setStep(1)}>{t("forge.publish.next")}</Button> : <Button disabled={pending || !validRepository || !ready} onClick={() => void publish()}>{pending ? t("forge.publish.publishingShort") : attempted ? t("forge.publish.resume") : t("forge.publish.publish")}</Button>}</>}</WizardFooter>
  </WizardPopup></Dialog>;
}
