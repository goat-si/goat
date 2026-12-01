import { useState, type FormEvent } from "react";
import type { UsageModelPriceOverride } from "@goat/contracts";
import { formatUsd } from "@goat/shared/usageFormat";
import { RotateCcwIcon, XIcon } from "~/components/solar";
import { Button } from "../../../components/ui/button";
import {
  Dialog,
  DialogClose,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogPanel,
  DialogPopup,
  DialogTitle,
} from "../../../components/ui/dialog";
import { Input } from "../../../components/ui/input";
import { Label } from "../../../components/ui/label";
import {
  isUsagePriceEdit,
  parseUsagePriceForm,
  USAGE_PRICE_FIELDS,
  usagePriceForm,
  type UsagePriceForm,
} from "../../../components/usage/usagePriceForm";
import { isSafeOverrideKey } from "./usageData";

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
      setFormError("Enter a valid model ID and non-negative Input and Output USD / 1M token rates.");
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
    <form
      onSubmit={handleSubmit}
      data-usage-price-overrides=""
      className="flex min-h-0 flex-1 flex-col"
    >
      <DialogHeader>
        <DialogTitle>Model prices</DialogTitle>
        <DialogDescription>
          Set custom USD per 1M token rates locally on this device to estimate spend for models
          without provider-reported costs.
        </DialogDescription>
      </DialogHeader>

      <DialogPanel>
        {savedEntries.length > 0 ? (
          <div className="flex flex-col gap-2">
            <div className="flex items-center justify-between gap-2">
              <span className="text-xs font-medium text-foreground">
                Saved overrides ({savedEntries.length})
              </span>
              <Button type="button" size="xs" variant="ghost-muted" onClick={onResetAll}>
                <RotateCcwIcon className="size-3.5" aria-hidden />
                Clear all
              </Button>
            </div>
            <div className="overflow-x-auto rounded-lg border border-border/70">
              <table className="w-full border-collapse text-xs">
                <thead>
                  <tr className="border-b border-border/70 bg-muted/35 text-left text-muted-foreground">
                    <th scope="col" className="px-3 py-2 font-medium">Model</th>
                    <th scope="col" className="px-3 py-2 text-right font-medium">Input / 1M</th>
                    <th scope="col" className="px-3 py-2 text-right font-medium">Output / 1M</th>
                    <th scope="col" className="px-3 py-2 text-right font-medium">Cache read / 1M</th>
                    <th scope="col" className="px-3 py-2 text-right font-medium">Actions</th>
                  </tr>
                </thead>
                <tbody>
                  {savedEntries.map(([model, price]) => (
                    <tr key={model} className="border-t border-border/50">
                      <td className="px-3 py-2 font-mono text-[11px] text-foreground">{model}</td>
                      <td className="px-3 py-2 text-right tabular-nums text-foreground">
                        {formatUsd(price.inputCostPerMillionTokens)}
                      </td>
                      <td className="px-3 py-2 text-right tabular-nums text-foreground">
                        {formatUsd(price.outputCostPerMillionTokens)}
                      </td>
                      <td className="px-3 py-2 text-right tabular-nums text-muted-foreground">
                        {price.cacheReadCostPerMillionTokens !== undefined
                          ? formatUsd(price.cacheReadCostPerMillionTokens)
                          : "Same as input"}
                      </td>
                      <td className="px-3 py-2 text-right">
                        <div className="inline-flex items-center gap-1">
                          <Button
                            type="button"
                            size="xs"
                            variant="ghost-muted"
                            onClick={() => fillModel(model)}
                          >
                            Edit
                          </Button>
                          <Button
                            type="button"
                            size="icon-xs"
                            variant="ghost-destructive"
                            aria-label={`Remove price override for ${model}`}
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
              <span>Active models:</span>
              {suggestedModels.slice(0, 8).map((model) => (
                <button
                  key={model}
                  type="button"
                  onClick={() => fillModel(model)}
                  className="rounded-md border border-border bg-background px-2 py-0.5 font-mono text-[11px] text-foreground transition-colors hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                >
                  {model}
                </button>
              ))}
            </div>
          ) : null}

          <div className="flex flex-col gap-1">
            <Label htmlFor="usage-price-model" className="text-xs text-muted-foreground">
              Model ID
            </Label>
            <Input
              id="usage-price-model"
              size="sm"
              placeholder="e.g. gpt-6.1-sol"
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
                  htmlFor={`usage-price-${field.key}`}
                  className="text-xs text-muted-foreground"
                >
                  {field.label} ($/1M){field.optional ? " · opt" : ""}
                </Label>
                <Input
                  id={`usage-price-${field.key}`}
                  size="sm"
                  inputMode="decimal"
                  placeholder={field.optional ? "Input rate" : "0.00"}
                  value={form[field.key]}
                  onChange={(event) => handleFieldChange(field.key, event.target.value)}
                />
              </div>
            ))}
          </div>

          {formError ? (
            <p role="alert" className="text-xs text-destructive-foreground">
              {formError}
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
          Reset
        </Button>
        <DialogClose render={<Button type="button" size="sm" variant="outline" />}>
          Done
        </DialogClose>
        <Button type="submit" size="sm">
          Save override
        </Button>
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
