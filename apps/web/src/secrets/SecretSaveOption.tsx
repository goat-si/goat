// The switch that also saves what was typed in the Vault, and the name it gets there.
import { useId } from "react";
import { Input } from "../components/ui/input";
import { Switch } from "../components/ui/switch";
import { useWebT } from "../i18n/index.ts";

export function SecretSaveOption({ machineName, isCard, on, onToggle, name, onName, nameInvalid, disabled }: {
  /** Another machine whose Vault gets the value. */
  readonly machineName: string | undefined;
  /** A card has a security code, which is not saved. */
  readonly isCard: boolean;
  readonly on: boolean;
  readonly onToggle: (on: boolean) => void;
  readonly name: string;
  readonly onName: (name: string) => void;
  readonly nameInvalid: boolean;
  readonly disabled: boolean;
}) {
  const t = useWebT();
  const nameId = useId();
  const noteId = useId();
  const label = machineName === undefined ? t("secret.vault.saveLocal") : t("secret.vault.saveRemote", { machine: machineName });
  return (
    <div className="flex min-w-0 flex-col gap-1.5">
      <div className="flex min-w-0 items-center justify-between gap-2 text-xs">
        <span>{label}</span>
        <Switch size="sm" data-secret-save-toggle="" aria-label={label} checked={on} disabled={disabled} onCheckedChange={onToggle} />
      </div>
      {on ? (
        <div>
          <label htmlFor={nameId} className="mb-1 block text-xs text-muted-foreground">
            {t("secret.vault.name")}
          </label>
          <Input
            id={nameId}
            value={name}
            autoComplete="off"
            autoCapitalize="off"
            spellCheck={false}
            disabled={disabled}
            aria-invalid={nameInvalid || undefined}
            aria-describedby={isCard ? noteId : undefined}
            onChange={(event) => onName(event.currentTarget.value)}
          />
          {isCard ? <p id={noteId} className="mt-1 text-xs text-muted-foreground">{t("secret.vault.codeNotSaved")}</p> : null}
        </div>
      ) : (
        <p className="text-xs text-muted-foreground">{t("secret.vault.onceNote")}</p>
      )}
    </div>
  );
}
