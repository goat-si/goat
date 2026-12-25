// Below a secret's field: starts an op:// reference with the account's vault, and picks the account when there are several.
import type { OnePasswordAccount } from "@goat2/contracts-rs";
import { Button } from "../components/ui/button";
import { Select, SelectItem, SelectPopup, SelectTrigger, SelectValue } from "../components/ui/select";
import { useWebT } from "../i18n/index.ts";
import { referencePrefix } from "./onePasswordStore.ts";

export const accountName = (account: OnePasswordAccount): string => account.label ?? account.id;

export function OnePasswordReferenceHelp({
  accounts,
  account,
  value,
  disabled = false,
  onAccount,
  onValue,
}: {
  readonly accounts: readonly OnePasswordAccount[];
  readonly account: OnePasswordAccount | undefined;
  readonly value: string;
  readonly disabled?: boolean;
  readonly onAccount: (id: string) => void;
  readonly onValue: (value: string) => void;
}) {
  const t = useWebT();
  const writing = value.trimStart().startsWith("op://");
  if (!account || (value !== "" && !writing)) return null;
  const prefix = referencePrefix(account);
  return (
    <div data-one-password-help="" className="flex min-w-0 flex-wrap items-center gap-2 text-xs text-muted-foreground">
      {accounts.length > 1 ? (
        <Select
          value={account.id}
          disabled={disabled}
          onValueChange={(id) => {
            if (id !== null) onAccount(id);
          }}
        >
          <SelectTrigger size="xs" variant="ghost" aria-label={t("secret.onePassword.account")}>
            <SelectValue>{accountName(account)}</SelectValue>
          </SelectTrigger>
          <SelectPopup align="start" alignItemWithTrigger={false}>
            {accounts.map((item) => (
              <SelectItem key={item.id} value={item.id}>
                {accountName(item)}
              </SelectItem>
            ))}
          </SelectPopup>
        </Select>
      ) : null}
      {value === "" ? (
        <Button type="button" size="xs" variant="ghost-muted" disabled={disabled} onClick={() => onValue(prefix)}>
          {t("secret.onePassword.insert", { prefix })}
        </Button>
      ) : null}
    </div>
  );
}
