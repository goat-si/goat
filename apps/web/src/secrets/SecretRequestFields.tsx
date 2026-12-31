// The masked inputs of a secret request card: one value, a login or a payment card.
import type { ProtectedSecretController } from "../lib/useProtectedSecret.ts";
import type { SecretRequestDraft } from "@goat2/client/secret-request-drafts";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { EyeIcon, EyeOffIcon } from "../components/solar";
import { SecretTextInput } from "./SecretTextInput.tsx";
import { Button } from "../components/ui/button";
import { Input } from "../components/ui/input";

export const EMPTY_CARD = { number: "", expiryMonth: "", expiryYear: "", cvc: "", name: "" };
export type SecretCardValues = typeof EMPTY_CARD;

const CARD_FIELDS: ReadonlyArray<readonly [keyof SecretCardValues, WebTranslationKey, boolean, string]> = [
  ["number", "secret.field.cardNumber", true, "cc-number"],
  ["expiryMonth", "secret.field.expiryMonth", false, "cc-exp-month"],
  ["expiryYear", "secret.field.expiryYear", false, "cc-exp-year"],
  ["cvc", "secret.field.cvc", true, "cc-csc"],
  ["name", "secret.field.nameOnCard", false, "cc-name"],
];

export interface SecretFieldIds {
  readonly secret: string;
  readonly username: string;
  readonly setupKey: string;
  readonly describedBy: string;
}

function RevealButton({ protectedSecret, disabled }: { readonly protectedSecret: ProtectedSecretController; readonly disabled: boolean }) {
  const t = useWebT();
  const shown = protectedSecret.revealed;
  return (
    <Button
      type="button"
      size="xs"
      variant="ghost-muted"
      aria-label={shown ? t("secret.action.hideSecretAria") : t("secret.action.showSecretAria")}
      aria-pressed={shown}
      data-protected-arming={!shown && !protectedSecret.armed ? "true" : undefined}
      disabled={disabled || (!shown && !protectedSecret.armed)}
      onClick={protectedSecret.toggleReveal}
    >
      {shown ? <EyeOffIcon aria-hidden="true" className="size-3.5" /> : <EyeIcon aria-hidden="true" className="size-3.5" />}
      <span>{shown ? t("secret.action.hide") : t("secret.action.show")}</span>
    </Button>
  );
}

function SecretInput({
  ids,
  value,
  onChange,
  protectedSecret,
  disabled,
  submitting,
  invalid,
  autoComplete,
  placeholder,
}: {
  readonly ids: SecretFieldIds;
  readonly value: string;
  readonly onChange: (value: string) => void;
  readonly protectedSecret: ProtectedSecretController;
  readonly disabled: boolean;
  readonly submitting: boolean;
  readonly invalid: boolean;
  readonly autoComplete: string;
  readonly placeholder?: string | undefined;
}) {
  return (
    <div className="flex min-w-0 items-center gap-1.5">
      <div className="min-w-0 flex-1">
        <SecretTextInput
          id={ids.secret}
          type={protectedSecret.revealed ? "text" : "password"}
          autoComplete={autoComplete}
          placeholder={placeholder}
          value={value}
          disabled={disabled}
          aria-invalid={invalid || undefined}
          aria-describedby={ids.describedBy}
          onValue={onChange}
        />
      </div>
      <RevealButton protectedSecret={protectedSecret} disabled={submitting} />
    </div>
  );
}

export function SecretValueField(props: Parameters<typeof SecretInput>[0]) {
  return <SecretInput {...props} />;
}

export function SecretLoginFields({
  draft,
  onField,
  ...input
}: Omit<Parameters<typeof SecretInput>[0], "value" | "onChange" | "autoComplete" | "placeholder"> & {
  readonly draft: SecretRequestDraft;
  readonly onField: (field: keyof SecretRequestDraft, value: string) => void;
}) {
  const t = useWebT();
  const { ids, disabled, protectedSecret } = input;
  return (
    <div className="flex min-w-0 flex-col gap-2">
      <div>
        <label htmlFor={ids.username} className="mb-1 block text-xs text-muted-foreground">
          {t("secret.field.username")}
        </label>
        <Input
          id={ids.username}
          type="text"
          autoComplete="username"
          autoCorrect="off"
          autoCapitalize="off"
          spellCheck={false}
          value={draft.username}
          disabled={disabled}
          onChange={(event) => onField("username", event.currentTarget.value)}
        />
      </div>
      <div>
        <label htmlFor={ids.secret} className="mb-1 block text-xs text-muted-foreground">
          {t("secret.field.password")}
        </label>
        <SecretInput {...input} value={draft.secret} autoComplete="current-password" onChange={(value) => onField("secret", value)} />
      </div>
      <div>
        <label htmlFor={ids.setupKey} className="mb-1 block text-xs text-muted-foreground">
          {t("secret.field.authenticatorSetupKey")}
        </label>
        <SecretTextInput
          id={ids.setupKey}
          type={protectedSecret.revealed ? "text" : "password"}
          autoComplete="one-time-code"
          value={draft.setupKey}
          disabled={disabled}
          onValue={(value) => onField("setupKey", value)}
        />
      </div>
    </div>
  );
}

export function SecretCardFields({
  idPrefix,
  values,
  savedCardName,
  onField,
  revealed,
  disabled,
}: {
  readonly idPrefix: string;
  readonly values: SecretCardValues;
  /** The picked card of the Vault. Only its security code is asked for then. */
  readonly savedCardName?: string | undefined;
  readonly onField: (field: keyof SecretCardValues, value: string) => void;
  readonly revealed: boolean;
  readonly disabled: boolean;
}) {
  const t = useWebT();
  return (
    <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
      {savedCardName === undefined ? null : (
        <p id={idPrefix + "-note"} className="text-xs text-muted-foreground" style={{ gridColumn: "1 / -1" }}>{t("secret.vault.cardNote", { name: savedCardName })}</p>
      )}
      {CARD_FIELDS.filter(([key]) => savedCardName === undefined || key === "cvc").map(([key, labelKey, masked, autoComplete]) => (
        <div key={key} style={key === "number" || key === "name" ? { gridColumn: "1 / -1" } : undefined}>
          <label htmlFor={idPrefix + "-" + key} className="mb-1 block text-xs text-muted-foreground">
            {t(labelKey)}
          </label>
          {masked ? (
            <SecretTextInput
              id={idPrefix + "-" + key}
              type={revealed ? "text" : "password"}
              autoComplete={autoComplete}
              value={values[key]}
              disabled={disabled}
              aria-describedby={savedCardName === undefined ? undefined : idPrefix + "-note"}
              onValue={(value) => onField(key, value)}
            />
          ) : (
            <Input
              id={idPrefix + "-" + key}
              type="text"
              autoComplete={autoComplete}
              autoCorrect="off"
              autoCapitalize="off"
              spellCheck={false}
              value={values[key]}
              disabled={disabled}
              onChange={(event) => onField(key, event.currentTarget.value)}
            />
          )}
        </div>
      ))}
    </div>
  );
}
