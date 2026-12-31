// Takes a key that the person wants to give the agent. The bar above the editor then asks where it goes.
import { useId, useState } from "react";
import { readSingleSecretPaste } from "@goat2/client/secret-paste";
import { useWebT } from "../i18n/index.ts";
import { useProtectedSecret } from "../lib/useProtectedSecret.ts";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";
import { EyeIcon, EyeOffIcon } from "../components/solar";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { OnePasswordReferenceHelp } from "../secrets/OnePasswordReferenceHelp.tsx";
import { readReference, useOnePassword } from "../secrets/onePasswordStore.ts";
import { SecretTextInput } from "../secrets/SecretTextInput.tsx";
import { Button } from "../components/ui/button";
import {
  Dialog,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogPanel,
  DialogPopup,
  DialogTitle,
} from "../components/ui/dialog";
import { Input } from "../components/ui/input";
import { isSafeSecretName } from "./composerSecretIsolation.ts";
import { raiseSecretShield, type ShieldRelease } from "./composerSecretShield.ts";
import { closeAddSecretDialog } from "./composerSecretUi.ts";

const MASKED = "••••••••";

export function ComposerAddSecretDialog({
  scopeKey,
  onInsertText,
}: {
  readonly scopeKey: string;
  readonly onInsertText: ShieldRelease;
}) {
  return (
    <Dialog open onOpenChange={(next) => (next ? undefined : closeAddSecretDialog())}>
      <AddSecretForm scopeKey={scopeKey} onInsertText={onInsertText} />
    </Dialog>
  );
}

function AddSecretForm({
  scopeKey,
  onInsertText,
}: {
  readonly scopeKey: string;
  readonly onInsertText: ShieldRelease;
}) {
  const t = useWebT();
  const nameId = useId();
  const valueId = useId();
  const noteId = useId();
  const [name, setName] = useState("");
  const [nameEdited, setNameEdited] = useState(false);
  const [value, setValue] = useState("");
  const protectedSecret = useProtectedSecret({ active: true });
  const imeForm = useImeSafeFormProps({});
  const { accounts } = useOnePassword(useOptionalHostClient());
  const [accountId, setAccountId] = useState<string | null>(null);
  const account = accounts.find((item) => item.id === accountId) ?? accounts[0];
  const reference = readReference(value, account);
  const trimmedValue = reference ?? value.trim();
  const isReference = reference !== null;
  const nameSafe = isSafeSecretName(name.trim(), trimmedValue === "" || isReference ? [] : [trimmedValue]);
  const nameInvalid = name.trim() !== "" && !nameSafe;
  const canAdd = trimmedValue !== "" && nameSafe;

  // One paste of NAME=value, or of a known key, fills both fields. A name the person typed is kept.
  const changeValue = (next: string) => {
    const parsed = next.length - value.length > 1 ? readSingleSecretPaste(next) : null;
    setValue(parsed ? parsed.value : next);
    if (parsed && !nameEdited) setName(parsed.name);
  };

  const add = () => {
    if (!canAdd) return;
    const secretName = name.trim();
    setValue("");
    closeAddSecretDialog();
    // A 1Password reference names an item and holds no value, so it can stand in the message as it is.
    if (isReference) {
      onInsertText({ text: trimmedValue + " ", chips: [], asPlainText: false });
      return;
    }
    const match = { start: 0, end: trimmedValue.length, ruleId: "added-by-person", categoryKey: "composer.secretCategory.token", suggestedName: secretName, maskedPreview: MASKED, rawValue: trimmedValue } as const;
    raiseSecretShield(scopeKey, "paste", { text: trimmedValue + " ", matches: [match], asPlainText: false });
  };

  return (
    <DialogPopup className="max-w-md" data-add-secret-dialog="">
      <form
        {...imeForm}
        className="contents"
        onSubmit={(event) => {
          event.preventDefault();
          add();
        }}
      >
        <DialogHeader>
          <DialogTitle className="text-base font-semibold">{t("composer.addSecretTitle")}</DialogTitle>
          <DialogDescription>{t("composer.addSecretDescription")}</DialogDescription>
        </DialogHeader>
        <DialogPanel className="flex flex-col gap-3" data-privacy-mask-ignore="true">
          <div>
            <label htmlFor={valueId} className="mb-1 block text-xs text-muted-foreground">
              {t("composer.addSecretValueLabel")}
            </label>
            <div className="flex items-center gap-1.5">
              <div className="min-w-0 flex-1">
                <SecretTextInput
                  id={valueId}
                  type={protectedSecret.revealed || isReference ? "text" : "password"}
                  value={value}
                  autoFocus
                  autoComplete="off"
                  placeholder={t("composer.addSecretValuePlaceholder")}
                  onValue={changeValue}
                />
              </div>
              <Button
                type="button"
                size="xs"
                variant="ghost-muted"
                aria-pressed={protectedSecret.revealed}
                disabled={!protectedSecret.revealed && !protectedSecret.armed}
                onClick={protectedSecret.toggleReveal}
              >
                {protectedSecret.revealed ? <EyeOffIcon aria-hidden="true" /> : <EyeIcon aria-hidden="true" />}
                <span>{protectedSecret.revealed ? t("secret.action.hide") : t("secret.action.show")}</span>
              </Button>
            </div>
            <OnePasswordReferenceHelp accounts={accounts} account={account} value={value} onAccount={setAccountId} onValue={setValue} />
          </div>
          <div>
            <label htmlFor={nameId} className="mb-1 block text-xs text-muted-foreground">
              {t("composer.secretNameLabel")}
            </label>
            <Input
              id={nameId}
              value={name}
              autoComplete="off"
              autoCapitalize="off"
              spellCheck={false}
              aria-invalid={nameInvalid || undefined}
              aria-describedby={noteId}
              onChange={(event) => {
                setNameEdited(true);
                setName(event.currentTarget.value);
              }}
            />
          </div>
          <p id={noteId} className={nameInvalid ? "text-xs text-destructive" : "text-xs text-muted-foreground"}>
            {t(
              nameInvalid
                ? "composer.secretNameInvalid"
                : isReference
                  ? "composer.addSecretReferenceNote"
                  : "composer.addSecretValueNote",
            )}
          </p>
        </DialogPanel>
        <DialogFooter>
          <Button type="button" variant="ghost-muted" onClick={closeAddSecretDialog}>
            {t("composer.secretCancel")}
          </Button>
          <Button type="submit" disabled={!canAdd}>
            {t("composer.addSecretSubmit")}
          </Button>
        </DialogFooter>
      </form>
    </DialogPopup>
  );
}
