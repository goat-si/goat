// What happened to an answered request, in words that claim no more than GOAT knows.
import { agentTextLine, type SecretReceipt as SecretReceiptState } from "@goat2/client/secret-request-presentation";
import { useWebT } from "../i18n/index.ts";
import { CheckIcon, MinusIcon } from "../components/solar";

type Translate = ReturnType<typeof useWebT>;

export function secretReceiptText(
  t: Translate,
  receipt: SecretReceiptState,
  names: { readonly label: string; readonly machine: string },
): string {
  const { label, machine } = names;
  switch (receipt.type) {
    case "delivered_for_origin":
      return t(receipt.confirmedRoute ? "secret.receipt.deliveredForOrigin" : "secret.receipt.deliveredForOriginPlain", {
        machine,
        origin: receipt.origin,
      });
    case "delivered":
      return t("secret.receipt.delivered", { machine });
    case "saved_to_vault":
      return t("secret.receipt.savedToVault", { machine });
    case "vault_item_sent":
      return t("secret.receipt.vaultItemUsed", { item: receipt.itemName, machine });
    case "file":
      return t(receipt.maxHours === 1 ? "secret.receipt.fileOneHour" : "secret.receipt.fileOneDay");
    case "skipped":
      // The label is the agent's, so direction isolates keep it from reordering the rest of the sentence.
      return t("secret.receipt.skipped", { label: "\u2068" + agentTextLine(label, 80) + "\u2069" });
  }
}

export function SecretReceipt({
  receipt,
  label,
  machineName,
  status,
}: {
  readonly receipt: SecretReceiptState;
  readonly label: string;
  readonly machineName: string;
  readonly status: string;
}) {
  const t = useWebT();
  const Icon = receipt.type === "skipped" ? MinusIcon : CheckIcon;
  return (
    <section
      aria-label={t("secret.receipt.title")}
      data-secret-request-card=""
      data-secret-request-status={status}
      data-secret-receipt={receipt.type}
      data-v2-item-type="secret_request"
      className="flex min-w-0 items-start gap-2 rounded-(--radius-control) border-[length:var(--hairline-width,1px)] border-(--border-subtle) bg-(--surface-code-well) px-3 py-2 text-xs text-muted-foreground"
    >
      <Icon aria-hidden="true" className="mt-px size-3.5 shrink-0" />
      <div className="min-w-0">
        <p className="text-foreground">{secretReceiptText(t, receipt, { label, machine: machineName })}</p>
        {receipt.type === "skipped" ? null : (
          <p>
            {t("secret.agentNote.title")} · <bdi>{agentTextLine(label)}</bdi>
          </p>
        )}
      </div>
    </section>
  );
}
