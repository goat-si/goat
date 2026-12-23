// Details of one pasted key: show it for a moment, rename it, replace an older key with the same name, fill the card that is
// asking for it, or put it in the message as plain text after a second confirmation.
import { useId, useState } from "react";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { useProtectedSecret } from "../lib/useProtectedSecret.ts";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";
import { EyeIcon, EyeOffIcon } from "../components/solar";
import { Button } from "../components/ui/button";
import { Input } from "../components/ui/input";
import { PopoverPopup } from "../components/ui/popover";
import {
  consumeRawIsolatedSecret,
  readIsolatedSecret,
  renameIsolatedSecret,
  replaceOlderIsolatedSecret,
  type IsolatedSecretChip,
  type PlaceholderReplacer,
} from "./composerSecretStore.ts";

const RENAME_ERRORS: Readonly<Record<"invalid_name" | "name_taken" | "not_found" | "busy", WebTranslationKey>> = {
  invalid_name: "composer.secretNameInvalid",
  name_taken: "composer.secretNameTaken",
  not_found: "composer.secretNameInvalid",
  busy: "composer.secretNameInvalid",
};

export function ComposerSecretChipPopover({
  chip,
  olderName,
  onReplacePlaceholder,
  onFillCard,
  onClose,
}: {
  readonly chip: IsolatedSecretChip;
  readonly olderName: string | null;
  readonly onReplacePlaceholder: PlaceholderReplacer;
  readonly onFillCard: (() => void) | null;
  readonly onClose: () => void;
}) {
  const t = useWebT();
  const nameId = useId();
  const errorId = useId();
  const [name, setName] = useState(chip.suggestedName);
  const [error, setError] = useState<WebTranslationKey | null>(null);
  const [confirmingPaste, setConfirmingPaste] = useState(false);
  const protectedSecret = useProtectedSecret({ active: true });
  const imeForm = useImeSafeFormProps({});
  const editable = chip.status === "isolated" || chip.status === "error";
  // Read at render only while it is revealed, so the value never sits in component state.
  const shown = protectedSecret.revealed ? (readIsolatedSecret(chip.id) ?? "") : chip.maskedPreview;

  const rename = () => {
    if (name.trim() === chip.suggestedName) return;
    const result = renameIsolatedSecret(chip.scopeKey, chip.id, name);
    if (!result.ok) {
      setError(RENAME_ERRORS[result.reason]);
      return;
    }
    setError(null);
    onReplacePlaceholder(result.from, result.to);
  };

  const replaceOlder = () => {
    const change = replaceOlderIsolatedSecret(chip.scopeKey, chip.id);
    if (!change) return;
    onReplacePlaceholder(change.from, change.to);
    onClose();
  };

  const pasteAsIs = () => {
    const taken = consumeRawIsolatedSecret(chip.scopeKey, chip.id);
    if (!taken) return;
    onReplacePlaceholder(taken.placeholder, taken.rawValue);
    onClose();
  };

  return (
    <PopoverPopup side="top" align="start" width="md" padding="compact" data-secret-popover={chip.id}>
      <div className="flex min-w-0 flex-col gap-3 py-1 text-[13px]" data-privacy-mask-ignore="true">
        <div className="flex min-w-0 items-center gap-2">
          <code
            data-secret-shown={protectedSecret.revealed ? "true" : "false"}
            className="min-w-0 flex-1 overflow-x-auto whitespace-pre rounded-md bg-(--surface-code-well) px-2 py-1 font-mono text-xs text-foreground"
            onCopy={(event) => event.preventDefault()}
          >
            {shown}
          </code>
          <Button
            type="button"
            size="xs"
            variant="ghost-muted"
            data-secret-reveal={chip.id}
            aria-pressed={protectedSecret.revealed}
            disabled={!protectedSecret.revealed && !protectedSecret.armed}
            onClick={protectedSecret.toggleReveal}
          >
            {protectedSecret.revealed ? <EyeOffIcon aria-hidden="true" /> : <EyeIcon aria-hidden="true" />}
            <span>{protectedSecret.revealed ? t("secret.action.hide") : t("secret.action.show")}</span>
          </Button>
        </div>

        {onFillCard ? (
          <div className="flex min-w-0 flex-col gap-1">
            <Button
              type="button"
              size="sm"
              data-secret-fill-card={chip.id}
              onClick={() => {
                onFillCard();
                onClose();
              }}
            >
              {t("composer.secretFillCard")}
            </Button>
            <p className="text-xs text-muted-foreground">{t("composer.secretFillCardHint")}</p>
          </div>
        ) : null}

        {editable ? (
          <form
            {...imeForm}
            className="flex min-w-0 flex-col gap-1"
            onSubmit={(event) => {
              event.preventDefault();
              rename();
            }}
          >
            <label htmlFor={nameId} className="text-xs text-muted-foreground">
              {t("composer.secretNameLabel")}
            </label>
            <div className="flex min-w-0 items-center gap-1.5">
              <div className="min-w-0 flex-1">
                <Input
                  id={nameId}
                  value={name}
                  autoComplete="off"
                  autoCapitalize="off"
                  spellCheck={false}
                  aria-invalid={error !== null || undefined}
                  aria-describedby={error !== null ? errorId : undefined}
                  onChange={(event) => setName(event.currentTarget.value)}
                />
              </div>
              <Button type="submit" size="xs" variant="ghost" disabled={name.trim() === chip.suggestedName}>
                {t("composer.secretRename")}
              </Button>
            </div>
            {error !== null ? (
              <p id={errorId} role="alert" className="text-xs text-destructive">
                {t(error)}
              </p>
            ) : null}
          </form>
        ) : null}

        {olderName !== null && editable ? (
          <Button type="button" size="xs" variant="ghost" data-secret-replace={chip.id} onClick={replaceOlder}>
            {t("composer.secretReplaceOlder", { name: olderName })}
          </Button>
        ) : null}

        {editable ? (
          confirmingPaste ? (
            <div className="flex min-w-0 flex-col gap-1.5" role="group" aria-label={t("composer.secretPasteAsIs")}>
              <p className="text-xs text-foreground">{t("composer.secretPasteAsIsWarning")}</p>
              <div className="flex items-center gap-1.5">
                <Button type="button" size="xs" variant="destructive-outline" data-secret-insert-raw={chip.id} onClick={pasteAsIs}>
                  {t("composer.secretPasteAsIsConfirm")}
                </Button>
                <Button type="button" size="xs" variant="ghost-muted" onClick={() => setConfirmingPaste(false)}>
                  {t("composer.secretCancel")}
                </Button>
              </div>
            </div>
          ) : (
            <Button
              type="button"
              size="xs"
              variant="ghost-muted"
              className="self-start"
              data-secret-paste-as-is={chip.id}
              onClick={() => setConfirmingPaste(true)}
            >
              {t("composer.secretPasteAsIs")}
            </Button>
          )
        ) : null}
      </div>
    </PopoverPopup>
  );
}
