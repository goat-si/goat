// Saved items that fit this request. One press tells the host which item to use. The page never receives its value.
import type { SecretVaultChoice } from "@goat2/client/secret-request-extras";
import { useWebT } from "../i18n/index.ts";
import { Button } from "../components/ui/button";
import { QUIET_CARD_BUTTON } from "../dock/requestCardStyles.ts";
import { cn } from "../lib/utils";

export function SecretVaultChoices({
  choices,
  suggestedId,
  pickedId,
  disabled,
  onUse,
}: {
  readonly choices: ReadonlyArray<SecretVaultChoice>;
  /** The one item that matches the page exactly. It is marked, and still waits for a press. */
  readonly suggestedId: string | null;
  /** For a card, which is picked first and sent with its security code. Null while none is picked. */
  readonly pickedId?: string | null | undefined;
  readonly disabled: boolean;
  readonly onUse: (choice: SecretVaultChoice) => void;
}) {
  const t = useWebT();
  if (choices.length === 0) return null;
  return (
    <div role="group" aria-label={t("secret.vault.title")} data-secret-vault-choices="" className="flex min-w-0 flex-col gap-1.5">
      <span className="text-xs text-muted-foreground">{t("secret.vault.title")}</span>
      <div className="flex min-w-0 flex-wrap gap-1.5">
        {choices.map((choice) => (
          <Button
            key={choice.id}
            type="button"
            size="xs"
            variant="secondary"
            className={cn(QUIET_CARD_BUTTON, "h-auto min-h-7 max-w-full flex-wrap justify-start gap-x-1.5 py-1 text-start")}
            data-secret-vault-choice={choice.id}
            data-suggested={choice.id === suggestedId ? "true" : undefined}
            aria-pressed={pickedId === undefined ? undefined : choice.id === pickedId}
            data-pressed={choice.id === pickedId ? "" : undefined}
            disabled={disabled}
            onClick={() => onUse(choice)}
          >
            {/* In full: two items can differ only at the end of their names. */}
            <span className="min-w-0 whitespace-normal break-all font-medium">{choice.name}</span>
            {choice.username ? <span className="min-w-0 truncate text-muted-foreground">{choice.username}</span> : null}
            {choice.origin ? (
              <span className="min-w-0 truncate font-mono text-xs text-muted-foreground">{choice.origin}</span>
            ) : null}
            {choice.id === suggestedId ? (
              <span className="text-muted-foreground">{t("secret.vault.suggested")}</span>
            ) : null}
          </Button>
        ))}
      </div>
    </div>
  );
}
