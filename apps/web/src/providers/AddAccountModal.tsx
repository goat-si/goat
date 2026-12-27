// Add another account of a provider, in three steps: optionally name it and choose how to sign in, sign in, then the result. The
// host needs an instance before a sign-in can start, so one exists while the dialog is open; it is kept only once the
// sign-in finished with an account that is not here yet. Every other way out deletes it again.
import "../i18n/groups/providers.ts";
import { useRef, useState } from "react";
import { Dialog, DialogAction, DialogDescription, DialogFooter, DialogHeader, DialogPanel, DialogPopup, DialogTitle } from "../components/ui/dialog.tsx";
import { Button as DialogButton } from "../components/ui/button.tsx";
import { Input } from "../components/ui/input.tsx";
import { useWebT } from "../i18n/index.ts";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";
import { AccountSection } from "./AccountSection.tsx";
import { API_KEY_DRIVERS, API_KEY_METHOD, duplicateAccountOf } from "./accountChanges.ts";
import { currentEntries, holdAccountId, isAccountIdHeld } from "./accountRequests.ts";
import { newId } from "../host/client.ts";
import { useAction, useProviderCall, useProviderEntries, useProviderPort, useProvidersMachine } from "./context.tsx";
import { ProviderRefusedError } from "./hostProviderPort.ts";
import { isProbeChecking, nextInstanceId, title, titleParts } from "./view.ts";
import type { ServerProviderEntry } from "./wire.ts";
import { ErrorLine } from "./ui.tsx";
import "./accounts.css";

type Method = "browser" | "api-key";

export function AddAccountModal({ provider: source, machine, onAdded, onClose }: {
  /** Any account of the provider: the new one uses the same driver. */
  readonly provider: ServerProviderEntry;
  /** The machine the account is added on, as the page names it. */
  readonly machine: string;
  readonly onAdded: (instanceId: string) => void;
  readonly onClose: () => void;
}) {
  const t = useWebT();
  const call = useProviderCall();
  const listed = useProviderEntries();
  const entries = listed ?? [];
  const act = useAction();
  const port = useProviderPort();
  const node = useProvidersMachine()?.nodeId ?? null;
  const imeForm = useImeSafeFormProps();
  const nameInput = useRef<HTMLInputElement>(null);
  const [name, setName] = useState("");
  const [method, setMethod] = useState<Method>("browser");
  const [instanceId, setInstanceId] = useState<string | null>(null);
  const pending = useRef<{ id: string; name: string; clientRequestId: string; release: () => void } | null>(null);
  const [pendingName, setPendingName] = useState<{ id: string; name: string } | null>(null);
  // A removal the host refused (or never answered) is shown once; closing again leaves, so nobody is held here.
  const [removeFailed, setRemoveFailed] = useState(false);
  // Closed while the host was still creating the account: it goes as soon as the answer comes.
  const abandoned = useRef(false);
  const provider = titleParts(source).name;
  const trimmed = name.trim();
  const taken = entries.some((e) => e.driver === source.driver && e.instanceId !== instanceId && !(pendingName?.id === e.instanceId && pendingName.name === trimmed) && (e.displayName ?? "").trim().toLowerCase() === trimmed.toLowerCase() && trimmed !== "");
  const created = instanceId === null ? undefined : entries.find((e) => e.instanceId === instanceId);
  // The host checks the account before a sign-in counts and refuses one another entry already uses. "Use a different
  // account" then starts over in the same slot, so that refusal is answered and only a new one shows.
  const flow = created?.authFlow;
  const refusal = flow?.phase === "failed" && flow.failure?.reason === "duplicate_account" ? flow.failure : null;
  const [answered, setAnswered] = useState<string | null>(null);
  const refused = refusal && (flow?.flowId ?? "") !== answered ? refusal : null;
  // The address decides whether this account is a repeat, so the result waits for the check that reads it.
  // A finished sign-in the check cannot name (Codex behind another endpoint reports "unknown") counts as signed in.
  const signedIn = created !== undefined && refusal === null && flow?.phase !== "verifying" && !isProbeChecking(created.probe) &&
    (created.probe.auth.status === "authenticated" || (created.probe.auth.status === "unknown" && created.authFlow?.phase === "succeeded"));
  const [keepBoth, setKeepBoth] = useState(false);
  const match = signedIn && created ? duplicateAccountOf(entries, created) : null;
  const duplicate = match && !(keepBoth && !match.certain) ? match : null;
  const original = refused ? entries.find((e) => e.instanceId === refused.instanceId) : duplicate?.entry;
  const originalName = refused?.alias ?? (original ? title(original) : refused?.instanceId ?? "");
  const certain = refused !== null || duplicate?.certain === true;
  // A later check of a finished account must not start its sign-in over. One that was signed out or deleted elsewhere is no
  // longer ready: the dialog says so and leaves the next step to the person.
  const [finished, setFinished] = useState<"no" | "yes" | "lost">("no");
  if (finished === "yes" && created?.probe.auth.status === "unauthenticated") setFinished("lost");
  // While the list itself is missing (a reconnect), nothing is known to be gone.
  if (finished === "yes" && created === undefined && listed !== null) { setFinished("no"); setInstanceId(null); }
  const step = instanceId === null ? "name" : refused || duplicate ? "duplicate" : signedIn || finished === "yes" ? "ready" : "sign-in";
  if (step === "ready" && created !== undefined && finished !== "yes") setFinished("yes");

  const settle = async (request: NonNullable<typeof pending.current>) => {
    const payload = { instanceId: request.id, driver: source.driver, enabled: true, createOnly: true, clientRequestId: request.clientRequestId,
      ...(request.name ? { displayName: request.name } : {}) };
    let failure: unknown;
    for (let attempt = 0; attempt < 2; attempt++) {
      try { await call("goat2.setProviderInstance", payload); failure = null; break; }
      catch (error) { failure = error instanceof Error ? error : new Error(String(error)); if (failure instanceof ProviderRefusedError) break; }
    }
    // The answer can be old: this account can be gone and its id another window's by now. This dialog began no sign-in, so
    // an account where one runs or is done is somebody's and stays.
    const listedNow = currentEntries(port).find((e) => e.instanceId === request.id);
    const inUse = listedNow !== undefined && (listedNow.probe.auth.status === "authenticated" || listedNow.authFlow !== undefined);
    if (abandoned.current && failure === null && !inUse) {
      await call("goat2.deleteProviderInstance" as Parameters<typeof call>[0], { instanceId: request.id }).catch(() => undefined);
    }
    if (failure === null || failure instanceof ProviderRefusedError) {
      request.release();
      if (pending.current === request) pending.current = null;
      if (!abandoned.current) setPendingName((previous) => previous?.id === request.id ? null : previous);
    }
    return failure;
  };
  const create = () => act.run("create", async () => {
    const skipped = new Set<string>();
    for (let attempt = 0; attempt < 16; attempt++) {
      let request = pending.current?.name === trimmed ? pending.current : null;
      if (!request) {
        const id = nextInstanceId(currentEntries(port), source.driver, (x) => isAccountIdHeld(node, x) || skipped.has(x.toLowerCase()));
        request = { id, name: trimmed, clientRequestId: newId(), release: holdAccountId(node, id) };
        pending.current = request;
        setPendingName({ id, name: trimmed });
      }
      const failure = await settle(request);
      if (abandoned.current) return;
      if (failure instanceof ProviderRefusedError && failure.reason === "instance_exists") {
        skipped.add(request.id.toLowerCase());
        if (attempt < 15) continue;
      }
      if (failure !== null) throw failure;
      setInstanceId(request.id);
      return;
    }
  });
  /** Deletes the account that was never finished; true when it is gone. */
  const discard = () => act.run("discard", async () => {
    if (instanceId === null) return;
    if (flow?.flowId && (flow.phase === "starting" || flow.phase === "waiting" || flow.phase === "verifying")) {
      await call("providerAuth.cancel", { instanceId, flowId: flow.flowId }).catch(() => undefined);
    }
    await call("goat2.deleteProviderInstance" as Parameters<typeof call>[0], { instanceId });
  });
  const leave = async () => {
    if (act.busy === "create") { abandoned.current = true; onClose(); return; }
    if (act.busy !== null) return;
    if (instanceId === null || removeFailed) {
      abandoned.current = true;
      const request = pending.current;
      onClose();
      if (request) void settle(request);
      return;
    }
    if (step === "ready") { onAdded(instanceId); onClose(); return; }
    if (await discard()) onClose();
    else setRemoveFailed(true);
  };
  const tryAnother = async () => {
    setFinished("no");
    // The host signed the slot out again, so it takes another account as it is.
    if (refused && created?.probe.auth.status !== "authenticated") { setAnswered(flow?.flowId ?? ""); return; }
    if (await discard()) { setInstanceId(null); setRemoveFailed(false); }
    else setRemoveFailed(true);
  };

  return (
    <Dialog open disablePointerDismissal onOpenChange={(open) => { if (!open) void leave(); }}>
      <DialogPopup initialFocus={nameInput} className="max-w-md" data-add-account={step} showCloseButton={false}>
        {step === "name" ? (
          <form {...imeForm} className="contents" onSubmit={(event) => { event.preventDefault(); if (!taken && act.busy === null) void create(); }}>
            <DialogHeader>
              <DialogTitle>{t("providers.addAccount.title", { provider })}</DialogTitle>
              <DialogDescription>{t("providers.addAccount.onMachine", { machine })}</DialogDescription>
            </DialogHeader>
            <DialogPanel>
              <label data-add-account-field="">
                <span>{t("providers.addAccount.name")}</span>
                <Input ref={nameInput} value={name} maxLength={60} autoComplete="off" placeholder={t("providers.addAccount.namePlaceholder")}
                  aria-describedby="goat2-add-account-hint" aria-invalid={taken || undefined} onChange={(event) => setName(event.currentTarget.value)} />
              </label>
              <p id="goat2-add-account-hint" data-add-account-hint="">{t("providers.addAccount.nameHint")}</p>
              {taken ? <ErrorLine error={t("providers.addAccount.nameTaken")} /> : null}
              {API_KEY_DRIVERS.has(source.driver) ? (
                <fieldset data-add-account-methods="">
                  <legend>{t("providers.addAccount.method")}</legend>
                  {(["browser", "api-key"] as const).map((m) => (
                    <label key={m}>
                      <input type="radio" name="goat2-add-account-method" value={m} checked={method === m} onChange={() => setMethod(m)} />
                      <span>{t(m === "browser" ? "providers.addAccount.methodBrowser" : "providers.addAccount.methodApiKey")}</span>
                    </label>
                  ))}
                </fieldset>
              ) : null}
              <ErrorLine error={act.error} />
            </DialogPanel>
            <DialogFooter>
              <DialogButton type="button" variant="outline" onClick={() => void leave()}>{t("providers.action.cancel")}</DialogButton>
              <DialogAction type="submit" disabled={taken || act.busy !== null}>{t("providers.addAccount.continue")}</DialogAction>
            </DialogFooter>
          </form>
        ) : (
          <>
            <DialogHeader>
              <DialogTitle>
                {step === "duplicate" ? t(certain ? "providers.addAccount.duplicateTitle" : "providers.addAccount.similarTitle") : t(step === "ready" ? "providers.addAccount.readyTitle" : "providers.addAccount.signInTitle", { account: trimmed || created?.accountName || provider })}
              </DialogTitle>
              <DialogDescription>
                {step === "duplicate" ? t(certain ? "providers.addAccount.duplicateBody" : "providers.addAccount.similarBody", { account: originalName })
                  : step === "ready" ? t("providers.auth.addAccountNote")
                  : t(method === "browser" ? "providers.addAccount.privateHint" : "providers.addAccount.cancelHint")}
              </DialogDescription>
            </DialogHeader>
            <DialogPanel>
              {step === "sign-in" && created ? (
                <AccountSection e={created} onAddAccount={null} hideCancel autoSignIn={finished === "lost" ? 0 : 1} autoSignInMethod={method === "api-key" ? API_KEY_METHOD : undefined} />
              ) : null}
              <ErrorLine error={act.error} />
            </DialogPanel>
            <DialogFooter>
              {step === "ready" ? <DialogAction type="button" onClick={() => void leave()}>{t("providers.addAccount.done")}</DialogAction> : (
                <>
                  <DialogButton type="button" variant="outline" disabled={act.busy !== null} onClick={() => void leave()}>{t(removeFailed ? "providers.addAccount.close" : "providers.addAccount.cancelAdd")}</DialogButton>
                  {step === "duplicate" && !certain ? <DialogButton type="button" variant="outline" disabled={act.busy !== null} onClick={() => setKeepBoth(true)}>{t("providers.addAccount.addAnyway")}</DialogButton> : null}
                  {step === "duplicate" ? <DialogAction type="button" disabled={act.busy !== null} onClick={() => void tryAnother()}>{t("providers.addAccount.tryAnother")}</DialogAction> : null}
                </>
              )}
            </DialogFooter>
          </>
        )}
      </DialogPopup>
    </Dialog>
  );
}
