import { HostErrorText } from "../i18n/HostErrorText";
import { useWebT } from "../i18n/index.ts";
import { useId, useState, type FormEvent } from "react";
import type { UsageModelPriceOverride } from "@goat2/contracts";
import { formatUsd } from "./usageNumberFormat";
import { RotateCcwIcon, XIcon } from "~/components/solar";
import { Button } from "../components/ui/button";
import {
  Dialog,
  DialogAction,
  DialogClose,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogPanel,
  DialogPopup,
  DialogTitle,
} from "../components/ui/dialog";
import { Input } from "../components/ui/input";
import { Label } from "../components/ui/label";
import {
  isUsagePriceEdit,
  parseUsagePriceForm,
  USAGE_PRICE_FIELDS,
  usagePriceForm,
  type UsagePriceForm,
} from "../components/usage/usagePriceForm";
import { isSafeOverrideKey } from "./usageData";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";

export interface ModelPricesDialogProps {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  readonly initialModel: string | null;
  readonly overrides: Readonly<Record<string, UsageModelPriceOverride>>;
  readonly suggestedModels: ReadonlyArray<string>;
  readonly onSave: (model: string, price: UsageModelPriceOverride) => void;
  readonly onDelete: (model: string) => void;
  readonly onResetAll: () => void;
}

function lookupOverride(
  overrides: Readonly<Record<string, UsageModelPriceOverride>>,
  model: string | null,
): UsageModelPriceOverride | undefined {
  if (!model || !isSafeOverrideKey(model) || !Object.hasOwn(overrides, model)) {
    return undefined;
  }
  return overrides[model];
}

function ModelPricesDialogBody({
  initialModel,
  overrides,
  suggestedModels,
  onSave,
  onDelete,
  onResetAll,
}: Omit<ModelPricesDialogProps, "open" | "onOpenChange">) {
  const imeForm = useImeSafeFormProps();
  const id = useId();
  const t = useWebT();
  const [form, setForm] = useState<UsagePriceForm>(() =>
    usagePriceForm(initialModel ?? "", lookupOverride(overrides, initialModel)),
  );
  const [formError, setFormError] = useState<string | null>(null);

  const savedEntries = Object.entries(overrides).sort(([a], [b]) => a.localeCompare(b));

  const handleFieldChange = (
    key: (typeof USAGE_PRICE_FIELDS)[number]["key"],
    next: string,
  ) => {
    setForm((prev) => {
      if (!isUsagePriceEdit(prev[key], next)) return prev;
      return { ...prev, [key]: next };
    });
    setFormError(null);
  };

  const handleSubmit = (event: FormEvent) => {
    event.preventDefault();
    const parsed = parseUsagePriceForm(form);
    if (!parsed || !isSafeOverrideKey(parsed.model)) {
      setFormError(t("usage.prices.invalid"));
      return;
    }
    onSave(parsed.model, parsed.price);
    setForm(usagePriceForm());
    setFormError(null);
  };

  const fillModel = (model: string) => {
    setForm(usagePriceForm(model, lookupOverride(overrides, model)));
    setFormError(null);
  };

  return (
    <form {...imeForm}
      onSubmit={handleSubmit}
      data-usage-price-overrides=""
      className="flex min-h-0 flex-1 flex-col"
    >
      <DialogHeader>
        <DialogTitle>{t("usage.prices.title")}</DialogTitle>
        <DialogDescription>
          {t("usage.prices.description")}
        </DialogDescription>
      </DialogHeader>

      <DialogPanel>
        {savedEntries.length > 0 ? (
          <div className="flex flex-col gap-2">
            <div className="flex items-center justify-between gap-2">
              <span className="text-xs font-medium text-foreground">
                {t(savedEntries.length === 1 ? "usage.prices.savedOne" : "usage.prices.savedOther", { count: savedEntries.length })}
              </span>
              <Button type="button" size="xs" variant="ghost-muted" onClick={onResetAll}>
                <RotateCcwIcon className="size-3.5" aria-hidden />
                {t("usage.prices.clear")}
              </Button>
            </div>
            <div className="overflow-x-auto rounded-[10px] border border-[var(--goat2-overlay-divider)]">
              <table className="w-full border-collapse text-xs">
                <thead>
                  <tr className="border-b border-[var(--goat2-overlay-divider)] bg-[var(--surface-code-well)] text-left text-muted-foreground">
                    <th scope="col" className="px-3 py-2 font-semibold">{t("settings.projects.modelLabel")}</th>
                    <th scope="col" className="px-3 py-2 text-right font-semibold">{t("usage.prices.inputColumn")}</th>
                    <th scope="col" className="px-3 py-2 text-right font-semibold">{t("usage.prices.outputColumn")}</th>
                    <th scope="col" className="px-3 py-2 text-right font-semibold">{t("usage.prices.readColumn")}</th>
                    <th scope="col" className="px-3 py-2 text-right font-semibold">{t("fleet.table.colActionsAria")}</th>
                  </tr>
                </thead>
                <tbody>
                  {savedEntries.map(([model, price]) => (
                    <tr key={model} className="border-t border-[var(--goat2-overlay-divider)]">
                      <td className="px-3 py-2 font-mono text-xs text-foreground">{model}</td>
                      <td className="px-3 py-2 text-right tabular-nums text-foreground">
                        {formatUsd(price.inputCostPerMillionTokens)}
                      </td>
                      <td className="px-3 py-2 text-right tabular-nums text-foreground">
                        {formatUsd(price.outputCostPerMillionTokens)}
                      </td>
                      <td className="px-3 py-2 text-right tabular-nums text-muted-foreground">
                        {price.cacheReadCostPerMillionTokens !== undefined
                          ? formatUsd(price.cacheReadCostPerMillionTokens)
                          : t("usage.prices.same")}
                      </td>
                      <td className="px-3 py-2 text-right">
                        <div className="inline-flex items-center gap-1">
                          <Button
                            type="button"
                            size="xs"
                            variant="ghost-muted"
                            onClick={() => fillModel(model)}
                          >
                            {t("settings.memory.file.edit")}
                          </Button>
                          <Button
                            type="button"
                            size="icon-xs"
                            variant="ghost-destructive"
                            aria-label={t("usage.prices.remove", { model })}
                            onClick={() => onDelete(model)}
                          >
                            <XIcon className="size-3.5" aria-hidden />
                          </Button>
                        </div>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </div>
        ) : null}

        <div className="flex flex-col gap-3">
          {suggestedModels.length > 0 ? (
            <div className="flex flex-wrap items-center gap-1.5 text-xs text-muted-foreground">
              <span>{t("usage.prices.active")}</span>
              {suggestedModels.slice(0, 8).map((model) => (
                <button
                  key={model}
                  type="button"
                  onClick={() => fillModel(model)}
                  className="cursor-pointer rounded-md border border-[var(--goat2-overlay-border)] bg-[var(--surface-code-well)] px-2 py-0.5 font-mono text-xs text-foreground transition-colors duration-[90ms] ease-out hover:duration-0 hover:bg-[var(--goat2-overlay-item-hover)] motion-reduce:transition-none focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                >
                  {model}
                </button>
              ))}
            </div>
          ) : null}

          <div className="flex flex-col gap-1">
            <Label htmlFor={`${id}-model`} className="text-xs text-muted-foreground">
              {t("usage.prices.modelId")}
            </Label>
            <Input
              id={`${id}-model`}
              size="sm"
              placeholder="gpt-6.1-sol"
              value={form.model}
              onChange={(event) => {
                setForm((prev) => ({ ...prev, model: event.target.value }));
                setFormError(null);
              }}
            />
          </div>

          <div className="grid grid-cols-2 gap-3 sm:grid-cols-4">
            {USAGE_PRICE_FIELDS.map((field) => (
              <div key={field.key} className="flex flex-col gap-1">
                <Label
                  htmlFor={`${id}-${field.key}`}
                  className="text-xs text-muted-foreground"
                >
                  {t(({ inputCostPerMillionTokens: "usage.prices.inputField", outputCostPerMillionTokens: "usage.prices.outputField", cacheReadCostPerMillionTokens: "usage.prices.readField", cacheWriteCostPerMillionTokens: "usage.prices.writeField" } as const)[field.key])}
                </Label>
                <Input
                  id={`${id}-${field.key}`}
                  size="sm"
                  inputMode="decimal"
                  placeholder={field.optional ? t("usage.prices.inputRate") : "0.00"}
                  value={form[field.key]}
                  onChange={(event) => handleFieldChange(field.key, event.target.value)}
                />
              </div>
            ))}
          </div>

          {formError ? (
            <p role="alert" className="text-xs text-destructive-foreground">
              <HostErrorText message={formError} />
            </p>
          ) : null}
        </div>
      </DialogPanel>

      <DialogFooter>
        <Button
          type="button"
          size="sm"
          variant="ghost-muted"
          onClick={() => {
            setForm(usagePriceForm());
            setFormError(null);
          }}
        >
          {t("settings.projects.reset")}
        </Button>
        <DialogClose render={<Button type="button" size="sm" variant="outline" />}>
          {t("devImport.done")}
        </DialogClose>
        <DialogAction type="submit" size="sm">
          {t("usage.prices.save")}
        </DialogAction>
      </DialogFooter>
    </form>
  );
}

export function ModelPricesDialog({
  open,
  onOpenChange,
  initialModel,
  overrides,
  suggestedModels,
  onSave,
  onDelete,
  onResetAll,
}: ModelPricesDialogProps) {
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogPopup className="max-w-2xl">
        <ModelPricesDialogBody
          key={`${open ? "open" : "closed"}:${initialModel ?? ""}`}
          initialModel={initialModel}
          overrides={overrides}
          suggestedModels={suggestedModels}
          onSave={onSave}
          onDelete={onDelete}
          onResetAll={onResetAll}
        />
      </DialogPopup>
    </Dialog>
  );
}
