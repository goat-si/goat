import { useGT } from "gt-react";
import { useState } from "react";
import type { EnvironmentId, ModelSelection, ProjectId, SuperRoomChange } from "@goat/contracts";
import { createModelSelection } from "@goat/shared/model";
import { useEnvironmentSettings } from "../../hooks/useSettings";
import { getCustomModelOptionsByInstance } from "../../modelSelection";
import {
  applyProviderInstanceSettings,
  deriveProviderInstanceEntries,
} from "../../providerInstances";
import { useEnvironmentProviders } from "../../state/environments";
import { Button } from "../ui/button";
import { ProviderModelPicker } from "../chat/ProviderModelPicker";
import { Input } from "../ui/input";

export function RoomSetup({
  environmentId,
  projectId,
  disabled,
  submit,
}: {
  environmentId: EnvironmentId;
  projectId: ProjectId;
  disabled: boolean;
  submit: (c: SuperRoomChange) => Promise<boolean>;
}) {
  const gt = useGT();
  const providers = useEnvironmentProviders().get(environmentId) ?? [];
  const settings = useEnvironmentSettings(environmentId);
  const entries = applyProviderInstanceSettings(
    deriveProviderInstanceEntries(providers),
    settings,
    projectId,
  ).filter((e) => e.enabled && e.isAvailable);
  const models = getCustomModelOptionsByInstance(settings, providers);
  const [rows, setRows] = useState(() =>
    ["developer", "coordinator", "tester", "reviewer"].map((handle) => ({
      key: handle,
      handle,
      modelSelection: null as ModelSelection | null,
    })),
  );
  const [limit, setLimit] = useState(2);
  const members = rows.flatMap((r) =>
    r.modelSelection ? [{ handle: r.handle, modelSelection: r.modelSelection }] : [],
  );
  const valid =
    members.length >= 2 &&
    members.every((m) => /^[a-z][a-z0-9_-]{0,23}$/.test(m.handle) && m.handle !== "user") &&
    new Set(members.map((m) => m.handle)).size === members.length;
  return (
    <form
      className="space-y-4"
      onSubmit={(e) => {
        e.preventDefault();
        if (valid) void submit({ kind: "create", members, limit });
      }}
    >
      <p className="text-sm text-muted-foreground">
        {gt(
          "Choose a model for at least two roles. Each mention can use tokens on the selected account.",
        )}
      </p>
      {rows.map((row, i) => (
        <div className="grid grid-cols-[1fr_2fr] gap-2" key={row.key}>
          <Input
            aria-label={gt("Member handle")}
            maxLength={24}
            value={row.handle}
            onChange={(e) =>
              setRows(rows.map((r, k) => (k === i ? { ...r, handle: e.target.value } : r)))
            }
          />
          <div className="flex items-center gap-2">
            {entries[0] ? (
              <ProviderModelPicker
                environmentId={environmentId}
                activeInstanceId={row.modelSelection?.instanceId ?? entries[0].instanceId}
                model={row.modelSelection?.model ?? ""}
                lockedProvider={null}
                instanceEntries={entries}
                modelOptionsByInstance={models}
                triggerAriaLabel={gt("Model for @{handle}", { handle: row.handle })}
                {...(!row.modelSelection ? { triggerLabel: gt("Choose model") } : {})}
                disabled={disabled}
                onInstanceModelChange={(id, model) =>
                  setRows(
                    rows.map((r) =>
                      r.key === row.key
                        ? { ...r, modelSelection: createModelSelection(id, model) }
                        : r,
                    ),
                  )
                }
              />
            ) : (
              <span className="text-sm text-muted-foreground">
                {gt("Enable a provider to choose a model.")}
              </span>
            )}
            {row.modelSelection && (
              <Button
                type="button"
                size="xs"
                variant="ghost"
                disabled={disabled}
                onClick={() =>
                  setRows(rows.map((r) => (r.key === row.key ? { ...r, modelSelection: null } : r)))
                }
              >
                {gt("Remove")}
              </Button>
            )}
          </div>
        </div>
      ))}
      {rows.length < 8 && (
        <Button
          type="button"
          variant="ghost"
          size="sm"
          onClick={() =>
            setRows([...rows, { key: "role-" + rows.length, handle: "", modelSelection: null }])
          }
        >
          {gt("Add role")}
        </Button>
      )}
      <label className="flex items-center justify-between gap-3 text-sm">
        {gt("Automatic handoffs per message")}{" "}
        <input
          aria-label={gt("Automatic handoffs per message")}
          type="number"
          min={0}
          max={8}
          value={limit}
          onChange={(e) => setLimit(Math.min(8, Math.max(0, Math.floor(Number(e.target.value)))))}
        />
      </label>
      <Button type="submit" disabled={disabled || !valid}>
        {gt("Enable Super mode")}
      </Button>
    </form>
  );
}
