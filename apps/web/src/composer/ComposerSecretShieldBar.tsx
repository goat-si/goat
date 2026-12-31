// Shown above the editor while text with a key waits: save the key to the Vault, keep it for one use, replace it, or let it
// through. Nothing enters the message before a choice. A value is read only at the moment it is saved or held.
import { useId, useState, useSyncExternalStore } from "react";
import { threadKeyParts } from "@goat2/client";
import type { ThreadId } from "@goat2/contracts-rs";
import { useHostCapability } from "../host/hostCapabilityHook.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useWebT } from "../i18n/index.ts";
import { fillVisibleSecretCard, useVisibleSecretCard } from "../dock/secretRequestDraftStore.ts";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";
import { LockIcon, XIcon } from "../components/solar";
import { Button } from "../components/ui/button";
import { Input } from "../components/ui/input";
import { machineOfMessage, threadKeyForSecretScope, threadKeyOfMessage, type SecretDestination } from "./composerSecretScope.ts";
import { dropSecretShield, releaseAround, releaseAsIs, releaseRedacted, shieldedValues, useSecretShield, type SecretShield, type ShieldRelease } from "./composerSecretShield.ts";
import { holdShieldedKeys, saveShieldedKeys, type ShieldProblem } from "./composerSecretShieldActions.ts";

interface ShieldBarProps {
  readonly scopeKey: string;
  /** The composer takes no text now, for example while a card is open. The text waits until it does. */
  readonly disabled: boolean;
  readonly destination: SecretDestination;
  readonly onInsertText: ShieldRelease;
}

export function ComposerSecretShieldBar(props: ShieldBarProps) {
  const shield = useSecretShield(props.scopeKey);
  return shield ? <ShieldChoices key={shield.id} shield={shield} {...props} /> : null;
}

const noSubscribe = () => () => {};

function ShieldChoices({ scopeKey, shield, disabled, destination, onInsertText }: ShieldBarProps & { readonly shield: SecretShield }) {
  const t = useWebT();
  const client = useOptionalHostClient();
  const titleId = useId();
  const [busy, setBusy] = useState(false);
  const [naming, setNaming] = useState(false);
  const [holdable, setHoldable] = useState(true);
  const [problem, setProblem] = useState<ShieldProblem | null>(null);
  const threadKey = threadKeyForSecretScope(scopeKey);
  const parts = threadKey === null ? null : threadKeyParts(threadKey);
  const card = useVisibleSecretCard(threadKey === null ? null : (parts?.threadId ?? threadKey));
  // The host keeps a value only for a thread of its own that already exists.
  const holdThread = threadKey !== null && parts === null ? (threadKey as ThreadId) : null;
  const only = shield.keys.length === 1 ? shield.keys[0] : undefined;

  const locked = busy || disabled;
  // The agent reads the Vault of the machine it runs on, so a key is saved there and nowhere else.
  const messageKey = threadKeyOfMessage(scopeKey, destination);
  const cardMachine = useSyncExternalStore(client ? client.subscribe : noSubscribe, () => (messageKey === null ? null : (client?.getSnapshot().state.cards[messageKey]?.machine ?? null)), () => null);
  const machine = machineOfMessage(messageKey, cardMachine, destination);
  const remoteSecrets = useHostCapability(client, "remoteSecrets");
  const cannotSave = machine !== null && remoteSecrets !== true;
  const machineName = machine ? machine.name.trim() || machine.nodeId : "";

  const wait = (work: Promise<ShieldProblem | null>) => {
    setBusy(true);
    setProblem(null);
    void work.then((next) => {
      setProblem(next);
      if (next?.cannotHold) setHoldable(false);
      setBusy(false);
    });
  };

  const imeForm = useImeSafeFormProps({});
  return (
    <form
      {...imeForm}
      role="group"
      aria-labelledby={titleId}
      data-composer-secret-shield={shield.purpose}
      data-privacy-mask-ignore="true"
      className="mb-2 flex flex-col gap-2 rounded-md bg-(--surface-code-well) px-3 py-2 text-xs text-foreground"
      onSubmit={(event) => {
        event.preventDefault();
        if (locked || cannotSave) return;
        if (naming) wait(saveShieldedKeys(scopeKey, shield, onInsertText, client, machine, new FormData(event.currentTarget), t("composer.secretVaultDescription")));
        else setNaming(true);
      }}
    >
      <div className="flex items-start gap-1.5">
        <LockIcon className="mt-px size-3.5 shrink-0 text-muted-foreground" aria-hidden="true" />
        <p id={titleId} role="alert" className="min-w-0 flex-1">{t(shield.purpose === "paste" ? "composer.shield.pasteTitle" : "composer.shield.sendTitle")}</p>
        <Button type="button" size="icon-xs" variant="ghost-muted" disabled={busy} aria-label={t("composer.secretCancel")} data-shield-action="cancel" onClick={() => dropSecretShield(scopeKey, shield.id)}>
          <XIcon aria-hidden="true" />
        </Button>
      </div>
      <ul className="flex flex-col gap-1.5">
        {shield.keys.map((key, index) => (
          <li key={key.name} className="flex min-w-0 items-center gap-2">
            {naming ? (
              <Input
                name={key.name}
                autoFocus={index === 0}
                size="sm"
                defaultValue={key.name}
                aria-label={t("composer.secretNameLabel")}
                autoComplete="off"
                autoCapitalize="off"
                spellCheck={false}
                readOnly={busy || problem?.saved?.includes(key.name) === true}
              />
            ) : (
              <span className="min-w-0 truncate font-medium">{t(key.categoryKey)}</span>
            )}
            <span className="shrink-0 font-mono text-muted-foreground">{key.maskedPreview}</span>
          </li>
        ))}
      </ul>
      {problem !== null ? <p role="alert" data-shield-problem="" className="text-destructive">{problem.message || t(problem.key, { name: problem.name ?? "" })}</p> : null}
      <div className="flex flex-wrap items-center gap-1.5">
        <Button type="submit" size="xs" disabled={locked || cannotSave} data-shield-action="save" title={machineName || undefined} className="max-w-full shrink"><span className="truncate">{busy ? t("composer.secretSavingToVault") : machine ? t("composer.shield.saveOn", { machine: machineName }) : t("composer.shield.save")}</span></Button>
        {client !== null && holdThread !== null && holdable ? (
          <Button type="button" size="xs" variant="ghost" disabled={locked} data-shield-action="hold" onClick={() => wait(holdShieldedKeys(scopeKey, shield, onInsertText, client, holdThread))}>{t("composer.shield.hold")}</Button>
        ) : null}
        {card !== null && only ? (
          <Button
            type="button"
            size="xs"
            variant="ghost"
            disabled={busy}
            data-shield-action="fill"
            onClick={() => {
              const value = shieldedValues(shield.id).get(only.name);
              if (value === undefined) return;
              // An open card locks the message, so text around the key keeps waiting. The card takes the focus last.
              releaseAround(scopeKey, shield.id, onInsertText);
              fillVisibleSecretCard(card, value);
            }}
          >
            {t("composer.secretFillCard")}
          </Button>
        ) : null}
        <Button type="button" size="xs" variant="ghost" disabled={locked} data-shield-action="redact" onClick={() => releaseRedacted(scopeKey, shield.id, onInsertText)}>
          {t(shield.purpose === "paste" ? "composer.shield.pasteRedacted" : "composer.shield.sendRedacted")}
        </Button>
        <Button type="button" size="xs" variant="ghost-muted" disabled={locked} data-shield-action="as-is" onClick={() => releaseAsIs(scopeKey, shield.id, onInsertText)}>
          {t(shield.purpose === "paste" ? "composer.shield.pasteAsIs" : "composer.shield.sendAnyway")}
        </Button>
      </div>
      {cannotSave && remoteSecrets === false ? <p className="text-muted-foreground">{t("composer.shield.saveOnUnavailable", { machine: machineName })}</p> : null}
      {client !== null && holdThread !== null && holdable ? <p className="text-muted-foreground">{t("composer.shield.holdHint")}</p> : null}
    </form>
  );
}
