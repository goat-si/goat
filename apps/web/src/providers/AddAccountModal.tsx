// Add another account of a provider, in three steps: name it and choose how to sign in, sign in, then the result. The
// host needs an instance before a sign-in can start, so one exists while the dialog is open; it is kept only once the
// sign-in finished with an account that is not here yet. Every other way out deletes it again.
import { useRef, useState } from "react";
import { Dialog, DialogAction, DialogDescription, DialogFooter, DialogHeader, DialogPanel, DialogPopup, DialogTitle } from "../components/ui/dialog.tsx";
import { Button as DialogButton } from "../components/ui/button.tsx";
import { Input } from "../components/ui/input.tsx";
import { useWebT } from "../i18n/index.ts";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";
import { AccountSection } from "./AccountSection.tsx";
import { API_KEY_DRIVERS, API_KEY_METHOD, duplicateAccountOf } from "./accounts.ts";
import { useAction, useProviderCall, useProviderEntries } from "./context.tsx";
import { nextInstanceId, title, titleParts } from "./view.ts";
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
  const entries = useProviderEntries() ?? [];
  const act = useAction();
  const imeForm = useImeSafeFormProps();
  const nameInput = useRef<HTMLInputElement>(null);
  const [name, setName] = useState("");
  const [method, setMethod] = useState<Method>("browser");
  const [instanceId, setInstanceId] = useState<string | null>(null);
  // A removal the host refused (or never answered) is shown once; closing again leaves, so nobody is held here.
  const [removeFailed, setRemoveFailed] = useState(false);
  const provider = titleParts(source).name;
  const trimmed = name.trim();
  const taken = entries.some((e) => e.driver === source.driver && e.instanceId !== instanceId && (e.displayName ?? "").trim().toLowerCase() === trimmed.toLowerCase() && trimmed !== "");
  const created = instanceId === null ? undefined : entries.find((e) => e.instanceId === instanceId);
  const signedIn = created?.probe.auth.status === "authenticated";
  const duplicate = signedIn && created ? duplicateAccountOf(entries, created) : null;
  const step = instanceId === null ? "name" : duplicate ? "duplicate" : signedIn ? "ready" : "sign-in";

  const create = () => act.run("create", async () => {
    const id = nextInstanceId(entries, source.driver);
    await call("goat2.setProviderInstance", { instanceId: id, driver: source.driver, enabled: true, displayName: trimmed });
    setInstanceId(id);
  });
  /** Deletes the account that was never finished; true when it is gone. */
  const discard = () => act.run("discard", async () => {
    if (instanceId === null) return;
    const flow = created?.authFlow;
    if (flow?.flowId && (flow.phase === "starting" || flow.phase === "waiting" || flow.phase === "verifying")) {
      await call("providerAuth.cancel", { instanceId, flowId: flow.flowId }).catch(() => undefined);
    }
    await call("goat2.deleteProviderInstance" as Parameters<typeof call>[0], { instanceId });
  });
  const leave = async () => {
    if (act.busy !== null) return;
    if (instanceId === null || removeFailed) { onClose(); return; }
    if (step === "ready") { onAdded(instanceId); onClose(); return; }
    if (await discard()) onClose();
    else setRemoveFailed(true);
  };
  const tryAnother = async () => {
    if (await discard()) { setInstanceId(null); setRemoveFailed(false); }
    else setRemoveFailed(true);
  };

  return (
    <Dialog open disablePointerDismissal onOpenChange={(open) => { if (!open) void leave(); }}>
      <DialogPopup initialFocus={nameInput} className="max-w-md" data-add-account={step} showCloseButton={false}>
        {step === "name" ? (
          <form {...imeForm} className="contents" onSubmit={(event) => { event.preventDefault(); if (trimmed && !taken && act.busy === null) void create(); }}>
            <DialogHeader>
              <DialogTitle>{t("providers.addAccount.title", { provider })}</DialogTitle>
              <DialogDescription>{t("providers.addAccount.onMachine", { machine })}</DialogDescription>
            </DialogHeader>
            <DialogPanel>
              <label data-add-account-field="">
                <span>{t("providers.addAccount.name")}</span>
                <Input ref={nameInput} value={name} maxLength={60} autoComplete="off" placeholder={t("providers.addAccount.namePlaceholder")}
                  aria-invalid={taken || undefined} onChange={(event) => setName(event.currentTarget.value)} />
              </label>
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
              <DialogButton type="button" variant="outline" disabled={act.busy !== null} onClick={() => void leave()}>{t("providers.action.cancel")}</DialogButton>
              <DialogAction type="submit" disabled={!trimmed || taken || act.busy !== null}>{t("providers.addAccount.continue")}</DialogAction>
            </DialogFooter>
          </form>
        ) : (
          <>
            <DialogHeader>
              <DialogTitle>
                {step === "duplicate" ? t("providers.addAccount.duplicateTitle") : t(step === "ready" ? "providers.addAccount.readyTitle" : "providers.addAccount.signInTitle", { account: trimmed })}
              </DialogTitle>
              <DialogDescription>
                {duplicate ? t("providers.addAccount.duplicateBody", { account: title(duplicate) })
                  : step === "ready" ? t("providers.auth.addAccountNote")
                  : t(method === "browser" ? "providers.addAccount.privateHint" : "providers.addAccount.cancelHint")}
              </DialogDescription>
            </DialogHeader>
            <DialogPanel>
              {step === "sign-in" && created ? (
                <AccountSection e={created} onAddAccount={null} hideCancel autoSignIn={1} autoSignInMethod={method === "api-key" ? API_KEY_METHOD : undefined} />
              ) : null}
              <ErrorLine error={act.error} />
            </DialogPanel>
            <DialogFooter>
              {step === "ready" ? <DialogAction type="button" onClick={() => void leave()}>{t("providers.addAccount.done")}</DialogAction> : (
                <>
                  <DialogButton type="button" variant="outline" disabled={act.busy !== null} onClick={() => void leave()}>{t(removeFailed ? "providers.addAccount.close" : "providers.addAccount.cancelAdd")}</DialogButton>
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
