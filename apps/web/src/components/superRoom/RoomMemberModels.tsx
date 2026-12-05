import { ModelSelection, type RoomProvider } from "@goat/contracts";
import {
  isReasoningControl,
  selectableProviderOptionChoices,
} from "@goat/client-runtime/model-traits";
import { getProviderOptionCurrentValue } from "@goat/shared/model";
import * as Schema from "effect/Schema";
import { useGT } from "gt-react";
import { useState, type RefObject } from "react";
import { Button } from "../ui/button";
import { Dialog, DialogPopup, DialogTitle, DialogFooter, DialogHeader } from "../ui/dialog";
import { OptionSelect } from "../ui/OptionSelect";

function withEffortDefaults(provider: RoomProvider, selection: ModelSelection): ModelSelection {
  const model = provider.models?.find((m) => m.slug === selection.model);
  const options = [...(selection.options ?? [])];
  for (const descriptor of model?.capabilities?.optionDescriptors ?? []) {
    if (!isReasoningControl(descriptor) || options.some((opt) => opt.id === descriptor.id))
      continue;
    const value = getProviderOptionCurrentValue(descriptor);
    if (value !== undefined) options.push({ id: descriptor.id, value });
  }
  return options.length ? { ...selection, options } : selection;
}

export const RoomCreationSettings = Schema.Struct({
  excluded: Schema.Array(Schema.String),
  selections: Schema.Array(ModelSelection),
});
export type RoomCreationSettings = typeof RoomCreationSettings.Type;

function restoreSelection(p: RoomProvider, saved: ModelSelection): ModelSelection | undefined {
  const model = p.models?.find((m) => m.slug === saved.model);
  if (!model) return undefined;
  const options = saved.options?.filter((o) => {
    const d = model.capabilities?.optionDescriptors?.find((entry) => entry.id === o.id);
    if (d?.type === "select") return d.options.some((choice) => choice.id === o.value);
    if (d?.type === "boolean") return typeof o.value === "boolean";
    return (
      p.modelSelection.model === saved.model &&
      p.modelSelection.options?.some((v) => v.id === o.id && v.value === o.value)
    );
  });
  return { instanceId: p.handle, model: saved.model, ...(options?.length ? { options } : {}) };
}

export function RoomMemberModels({
  providers,
  initial,
  finalFocus,
  previous,
  creating,
  busy,
  error,
  onClose,
  onConfirm,
}: {
  providers: readonly RoomProvider[];
  initial?: ModelSelection | undefined;
  finalFocus?: RefObject<HTMLElement | null>;
  previous?: RoomCreationSettings | null;
  creating?: boolean;
  busy: boolean;
  error: string;
  onClose: () => void;
  onConfirm: (selections: ModelSelection[], settings: RoomCreationSettings) => void;
}) {
  const gt = useGT();
  const [excluded, setExcluded] = useState<string[]>(() =>
    previous
      ? providers
          .filter(
            (p) =>
              previous.excluded.includes(p.handle) ||
              !previous.selections.some((s) => s.instanceId === p.handle),
          )
          .map((p) => p.handle)
      : [],
  );
  const [selections, setSelections] = useState<Record<string, ModelSelection | undefined>>(() =>
    Object.fromEntries(
      providers.map((p) => {
        const saved = previous?.selections.find((s) => s.instanceId === p.handle);
        if (saved) return [p.handle, restoreSelection(p, saved)];
        const selected = initial ?? (p.selectionSource === "manual" ? undefined : p.modelSelection);
        return [p.handle, selected && withEffortDefaults(p, selected)];
      }),
    ),
  );
  const included = providers.filter((p) => !excluded.includes(p.handle));
  const ready =
    included.length > 0 &&
    included.every((p) => p.models?.some((m) => m.slug === selections[p.handle]?.model));
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open && !busy) onClose();
      }}
    >
      <DialogPopup finalFocus={finalFocus}>
        <DialogHeader>
          <DialogTitle>{creating ? gt("New group chat") : gt("Member model")}</DialogTitle>
        </DialogHeader>
        <div
          data-slot="dialog-panel"
          className="min-h-0 min-w-0 space-y-3 overflow-x-hidden overflow-y-auto overscroll-contain px-6 pt-1 pb-6"
        >
          {!providers.length && <p>{gt("No providers available")}</p>}
          {providers.map((p) => {
            const selected = selections[p.handle];
            const models = p.models ?? [];
            const descriptors =
              models.find((m) => m.slug === selected?.model)?.capabilities?.optionDescriptors ?? [];
            const enabled = !excluded.includes(p.handle);
            return (
              <fieldset
                key={p.handle}
                className="min-w-0 space-y-2 rounded-lg border border-border p-3"
                disabled={busy}
              >
                <label className="flex items-center gap-2 font-medium [overflow-wrap:anywhere]">
                  {creating && (
                    <input
                      type="checkbox"
                      checked={enabled}
                      onChange={() =>
                        setExcluded((items) =>
                          enabled ? [...items, p.handle] : items.filter((id) => id !== p.handle),
                        )
                      }
                    />
                  )}
                  {p.label}
                </label>
                {enabled && (
                  <div className="flex flex-wrap items-center gap-2">
                    <OptionSelect
                      label={gt("Model")}
                      value={selected?.model ?? ""}
                      disabled={busy}
                      options={[
                        ...(!models.some((m) => m.slug === selected?.model)
                          ? [
                              {
                                value: selected?.model ?? "",
                                label: selected?.model ?? gt("Choose model"),
                                disabled: true,
                              },
                            ]
                          : []),
                        ...models.map((m) => ({
                          value: m.slug,
                          label: m.name === m.slug ? m.slug : m.name + " · " + m.slug,
                        })),
                      ]}
                      onChange={(model) =>
                        setSelections((items) => ({
                          ...items,
                          [p.handle]: withEffortDefaults(
                            p,
                            model === p.modelSelection.model
                              ? p.modelSelection
                              : { instanceId: p.handle, model },
                          ),
                        }))
                      }
                    />
                    {selected &&
                      descriptors.filter(isReasoningControl).map((d) => {
                        const options =
                          d.type === "select"
                            ? selectableProviderOptionChoices(d).map((v) => ({
                                value: v.id,
                                label: v.label,
                              }))
                            : [
                                { value: "true", label: gt("On") },
                                { value: "false", label: gt("Off") },
                              ];
                        if (!options.length) return null;
                        const current = selected.options?.find((o) => o.id === d.id)?.value;
                        return (
                          <OptionSelect
                            key={d.id}
                            label={d.label}
                            value={current === undefined ? "" : String(current)}
                            disabled={busy}
                            options={[{ value: "", label: gt("Default") }, ...options]}
                            onChange={(next) => {
                              const options = (selected.options ?? []).filter((v) => v.id !== d.id);
                              if (next)
                                options.push({
                                  id: d.id,
                                  value: d.type === "boolean" ? next === "true" : next,
                                });
                              setSelections((items) => ({
                                ...items,
                                [p.handle]: { ...selected, options },
                              }));
                            }}
                          />
                        );
                      })}
                  </div>
                )}
                {enabled &&
                  creating &&
                  selected?.model === p.modelSelection.model &&
                  p.selectionSource !== "manual" && (
                    <p className="text-xs text-muted-foreground">
                      {p.selectionSource === "client"
                        ? gt("Reported by connected client")
                        : p.selectionSource === "project"
                          ? gt("Project settings")
                          : gt("Connection default")}
                    </p>
                  )}
              </fieldset>
            );
          })}
          {error && (
            <p role="alert" className="text-sm text-destructive">
              {error}
            </p>
          )}
        </div>
        <DialogFooter>
          <Button
            disabled={busy || !ready}
            onClick={() =>
              onConfirm(
                included.map((p) => selections[p.handle]).filter((s) => s !== undefined),
                { excluded, selections: Object.values(selections).filter((s) => s !== undefined) },
              )
            }
          >
            {creating ? gt("Create") : gt("Save")}
          </Button>
        </DialogFooter>
      </DialogPopup>
    </Dialog>
  );
}
