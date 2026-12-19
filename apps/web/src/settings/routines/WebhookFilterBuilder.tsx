import { useId, useState, type CSSProperties } from "react";
import { emptyWebhookFilterDraft } from "@goat2/client/scheduled-task-webhook";
import { FAINT, INK, MUTED, text } from "../../providers/ui.tsx";
import {
  disabledStyle,
  INPUT_STYLE,
  MONO_TEXT,
  SECONDARY_BUTTON,
  SELECT_STYLE,
  SUBTLE_BOX_STYLE,
} from "../projects/styles.tsx";
import type { RoutinesCopy } from "./copy.ts";
import { PlusIcon, TrashIcon } from "./WebhookIcons.tsx";
import {
  createEventTypeFilterDraft,
  MAX_WEBHOOK_FILTER_ROWS,
  removeWebhookFilterDraft,
  type WebhookFilterDraft,
  type WebhookFilterOp,
} from "./webhookPresets.ts";

export interface WebhookFilterBuilderProps {
  readonly copy: RoutinesCopy;
  readonly drafts: readonly WebhookFilterDraft[];
  readonly error: string | null;
  readonly disabled?: boolean;
  readonly onChange: (
    updater: (prev: readonly WebhookFilterDraft[]) => readonly WebhookFilterDraft[],
  ) => void;
}

const FILTER_OPS: readonly WebhookFilterOp[] = [
  "equals",
  "notEquals",
  "startsWith",
  "in",
  "exists",
];

const SHORTCUT_ROW: CSSProperties = {
  display: "flex",
  alignItems: "center",
  gap: 8,
  flexWrap: "wrap",
};

const FILTER_ROW_GRID: CSSProperties = {
  display: "grid",
  gridTemplateColumns: "minmax(140px, 1.2fr) minmax(130px, 0.9fr) minmax(140px, 1.1fr) auto",
  gap: 8,
  alignItems: "end",
};

const FILTER_ROW_NO_VALUE_GRID: CSSProperties = {
  display: "grid",
  gridTemplateColumns: "minmax(160px, 1.4fr) minmax(140px, 1fr) auto",
  gap: 8,
  alignItems: "end",
};

const FIELD_STYLE: CSSProperties = {
  display: "flex",
  flexDirection: "column",
  gap: 4,
  minWidth: 0,
};

export function WebhookFilterBuilder({
  copy,
  drafts,
  error,
  disabled = false,
  onChange,
}: WebhookFilterBuilderProps) {
  const idPrefix = useId();
  const shortcutId = `${idPrefix}-event-type-shortcut`;
  const [eventTypeInput, setEventTypeInput] = useState("");
  const atLimit = drafts.length >= MAX_WEBHOOK_FILTER_ROWS;

  const updateRow = (id: string, patch: Partial<Omit<WebhookFilterDraft, "id">>) => {
    onChange((prev) =>
      prev.map((row) => {
        if (row.id !== id) return row;
        const nextOp = patch.op ?? row.op;
        return {
          ...row,
          ...patch,
          value: nextOp === "exists" ? "" : (patch.value ?? row.value),
        };
      }),
    );
  };

  const handleAddEventType = () => {
    if (disabled || atLimit) return;
    const nextRow = createEventTypeFilterDraft(eventTypeInput);
    onChange((prev) => (prev.length >= MAX_WEBHOOK_FILTER_ROWS ? prev : [...prev, nextRow]));
    setEventTypeInput("");
  };

  const handleAddBlank = () => {
    if (disabled || atLimit) return;
    onChange((prev) =>
      prev.length >= MAX_WEBHOOK_FILTER_ROWS ? prev : [...prev, emptyWebhookFilterDraft()],
    );
  };

  return (
    <div data-webhook-filter-builder="" style={SUBTLE_BOX_STYLE}>
      <div
        style={{
          display: "flex",
          alignItems: "flex-start",
          justifyContent: "space-between",
          gap: 10,
          flexWrap: "wrap",
        }}
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
          <span style={text(12, INK, 600)}>{copy.webhook.filtersTitle}</span>
          <span style={text(12, MUTED)}>{copy.webhook.filtersHint}</span>
        </div>
        <button
          type="button"
          data-routine-btn="secondary"
          data-webhook-add-filter=""
          disabled={disabled || atLimit}
          onClick={handleAddBlank}
          style={{
            ...SECONDARY_BUTTON,
            display: "inline-flex",
            alignItems: "center",
            gap: 5,
            ...disabledStyle(disabled || atLimit),
          }}
        >
          <PlusIcon size={13} />
          <span>{copy.webhook.addFilterButton}</span>
        </button>
      </div>

      <div style={SHORTCUT_ROW}>
        <label htmlFor={shortcutId} style={{ ...text(12, MUTED, 500), whiteSpace: "nowrap" }}>
          {copy.webhook.eventTypeShortcutLabel}
        </label>
        <input
          id={shortcutId}
          name="webhookEventTypeShortcut"
          type="text"
          value={eventTypeInput}
          disabled={disabled || atLimit}
          placeholder={copy.webhook.eventTypePlaceholder}
          onChange={(event) => setEventTypeInput(event.target.value)}
          onKeyDown={(event) => {
            if (event.nativeEvent.isComposing || event.keyCode === 229) return;
            if (event.key === "Enter") {
              event.preventDefault();
              handleAddEventType();
            }
          }}
          style={{ ...INPUT_STYLE, ...MONO_TEXT, flex: "1 1 180px", maxWidth: 260, height: 30, fontSize: 12 }}
        />
        <button
          type="button"
          data-routine-btn="secondary"
          data-webhook-event-type-add=""
          disabled={disabled || atLimit}
          onClick={handleAddEventType}
          style={{
            ...SECONDARY_BUTTON,
            display: "inline-flex",
            alignItems: "center",
            gap: 5,
            ...disabledStyle(disabled || atLimit),
          }}
        >
          <PlusIcon size={13} />
          <span>{copy.webhook.eventTypeAddButton}</span>
        </button>
      </div>

      {drafts.length > 0 ? (
        <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          {drafts.map((row, index) => {
            const pathId = `${idPrefix}-path-${row.id}`;
            const opId = `${idPrefix}-op-${row.id}`;
            const valueId = `${idPrefix}-val-${row.id}`;
            const showValue = row.op !== "exists";
            return (
              <div
                key={row.id}
                data-webhook-filter-row={index}
                style={showValue ? FILTER_ROW_GRID : FILTER_ROW_NO_VALUE_GRID}
              >
                <div style={FIELD_STYLE}>
                  <label htmlFor={pathId} style={text(12, FAINT, 500)}>
                    {copy.webhook.filterPathLabel}
                  </label>
                  <input
                    id={pathId}
                    name={`webhookFilterPath-${index}`}
                    type="text"
                    value={row.path}
                    disabled={disabled}
                    placeholder={copy.webhook.filterPathPlaceholder}
                    onChange={(event) => updateRow(row.id, { path: event.target.value })}
                    style={{ ...INPUT_STYLE, ...MONO_TEXT, height: 30, fontSize: 12 }}
                  />
                </div>

                <div style={FIELD_STYLE}>
                  <label htmlFor={opId} style={text(12, FAINT, 500)}>
                    {copy.webhook.filterOpLabel}
                  </label>
                  <select
                    className="goat2-select"
                    id={opId}
                    name={`webhookFilterOp-${index}`}
                    value={row.op}
                    disabled={disabled}
                    onChange={(event) =>
                      updateRow(row.id, { op: event.target.value as WebhookFilterOp })
                    }
                    style={{ ...SELECT_STYLE, height: 30, padding: "4px 28px 4px 8px" }}
                  >
                    {FILTER_OPS.map((op) => (
                      <option key={op} value={op}>
                        {copy.webhook.filterOps[op]}
                      </option>
                    ))}
                  </select>
                </div>

                {showValue ? (
                  <div style={FIELD_STYLE}>
                    <label htmlFor={valueId} style={text(12, FAINT, 500)}>
                      {copy.webhook.filterValueLabel}
                    </label>
                    <input
                      id={valueId}
                      name={`webhookFilterValue-${index}`}
                      type="text"
                      value={row.value}
                      disabled={disabled}
                      placeholder={
                        row.op === "in"
                          ? copy.webhook.filterInPlaceholder
                          : copy.webhook.filterValuePlaceholder
                      }
                      onChange={(event) => updateRow(row.id, { value: event.target.value })}
                      style={{ ...INPUT_STYLE, height: 30, fontSize: 12 }}
                    />
                  </div>
                ) : null}

                <button
                  type="button"
                  data-routine-btn="secondary"
                  data-webhook-remove-filter={index}
                  aria-label={copy.webhook.removeFilterLabel(index + 1)}
                  disabled={disabled}
                  onClick={() => onChange((prev) => removeWebhookFilterDraft(prev, row.id))}
                  style={{
                    ...SECONDARY_BUTTON,
                    display: "inline-flex",
                    alignItems: "center",
                    justifyContent: "center",
                    height: 30,
                    width: 30,
                    padding: 0,
                    ...disabledStyle(disabled),
                  }}
                >
                  <TrashIcon size={14} />
                </button>
              </div>
            );
          })}
        </div>
      ) : null}

      {error ? (
        <div
          role="alert"
          style={text(12, "var(--signal-danger, var(--goat2-danger))")}
        >
          {error}
        </div>
      ) : null}
    </div>
  );
}
