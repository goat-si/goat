// L3 Declarative GenUI Interactive Card surface: zero-egress, CSP-safe, zero useEffect, streaming-stable.
import { useState } from "react";
import type { GenUiCardSpec, GenUiStateValue } from "@goat2/contracts-rs";
import {
  createGenUiCardState,
  evaluateGenUiBindings,
  parseGenUiCard,
  reduceGenUiCardState,
  resolveGenUiIntent,
  type GenUiCardState,
} from "@goat2/client/genui";
import { GenUiNodeView } from "./GenUiNodeView.tsx";
import type { GenUiCardProps } from "./types.ts";

export function GenUiCard(props: GenUiCardProps) {
  const { code, isFinal, title, copy, onIntent, fallback } = props;
  const parsed = parseGenUiCard(code, { streaming: !isFinal });

  // Hold last valid spec during streaming so mid-token JSON never flickers or remounts.
  const [lastValid, setLastValid] = useState<{ readonly code: string; readonly spec: GenUiCardSpec } | null>(null);
  if (parsed.ok && lastValid?.code !== code) {
    setLastValid({ code, spec: parsed.spec });
  }

  const activeSpec: GenUiCardSpec | null = parsed.ok
    ? parsed.spec
    : !isFinal
      ? (lastValid?.spec ?? null)
      : null;

  const [stateSlot, setStateSlot] = useState<{ readonly cardId: string; readonly state: GenUiCardState } | null>(null);
  const [feedback, setFeedback] = useState<string | null>(null);

  if (!activeSpec) {
    if (isFinal) return <>{fallback ?? null}</>;
    return (
      <div
        data-genui-card="true"
        data-genui-skeleton="true"
        style={{
          marginBlock: 8,
          borderRadius: "var(--radius-control)",
          border: "1px solid var(--border-subtle)",
          backgroundColor: "var(--surface-code-well)",
          padding: "14px 16px",
          fontSize: 12.5,
          color: "var(--fg-muted)",
        }}
      >
        {title?.trim() ? `${title.trim()} · ${copy.streamingLabel}` : copy.streamingLabel}
      </div>
    );
  }

  const cardState =
    stateSlot !== null && stateSlot.cardId === activeSpec.cardId
      ? stateSlot.state
      : createGenUiCardState(activeSpec);

  const updateState = (next: GenUiCardState) => {
    setStateSlot({ cardId: activeSpec.cardId, state: next });
  };

  if (cardState.dismissed) {
    return (
      <div
        data-genui-card="true"
        data-genui-card-id={activeSpec.cardId}
        data-genui-dismissed="true"
        style={{
          marginBlock: 8,
          borderRadius: "var(--radius-control)",
          border: "1px solid var(--border-subtle)",
          backgroundColor: "var(--surface-code-well)",
          padding: "8px 12px",
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 10,
          fontSize: 12,
          color: "var(--fg-muted)",
        }}
      >
        <span>{activeSpec.title ?? title ?? copy.dismissedLabel}</span>
        <button
          type="button"
          data-genui-restore=""
          onClick={() => updateState({ ...cardState, dismissed: false })}
          style={{
            backgroundColor: "var(--surface-bevel-inner)",
            border: "1px solid var(--border-bevel-inner)",
            borderRadius: "var(--radius-mark)",
            color: "var(--fg-primary)",
            cursor: "pointer",
            fontSize: 12,
            fontWeight: 500,
            padding: "2px 8px",
          }}
        >
          {copy.restoreLabel}
        </button>
      </div>
    );
  }

  const evaluated = evaluateGenUiBindings(activeSpec, cardState);
  const interactive = isFinal;

  const handleStateChange = (key: string, value: GenUiStateValue) => {
    updateState(reduceGenUiCardState(activeSpec, cardState, { type: "set", key, value }));
  };

  const handleCopyInline = (text: string) => {
    if (!interactive) return;
    const handled = onIntent?.({ kind: "copy_text", text });
    if (handled !== false) setFeedback(copy.copiedLabel);
  };

  const handleTriggerIntent = (intentId: string) => {
    if (!interactive) return;
    const resolved = resolveGenUiIntent(intentId, activeSpec, cardState);
    if (!resolved) return;
    if (resolved.kind === "set_state") {
      updateState(reduceGenUiCardState(activeSpec, cardState, { type: "set", key: resolved.stateKey, value: resolved.value }));
      return;
    }
    if (resolved.kind === "reset_state") {
      updateState(reduceGenUiCardState(activeSpec, cardState, { type: "reset" }));
      setFeedback(copy.resetLabel);
      return;
    }
    if (resolved.kind === "dismiss") {
      updateState(reduceGenUiCardState(activeSpec, cardState, { type: "dismiss" }));
      return;
    }
    if (resolved.kind === "copy_text") {
      const handled = onIntent?.(resolved);
      if (handled !== false) setFeedback(copy.copiedLabel);
      return;
    }
    const handled = onIntent?.(resolved);
    if (handled !== false) {
      setFeedback(copy.actionSent);
    } else if (resolved.kind === "open_file") {
      setFeedback(copy.openFileUnavailable);
    }
  };

  const headingTitle = activeSpec.title ?? title?.trim();
  return (
    <div
      data-genui-card="true"
      data-genui-card-id={activeSpec.cardId}
      data-genui-final={isFinal ? "true" : "false"}
      style={{
        marginBlock: 8,
        borderRadius: "var(--radius-control)",
        border: "1px solid var(--border-subtle)",
        backgroundColor: "var(--surface-code-well)",
        padding: "12px 14px",
        display: "flex",
        flexDirection: "column",
        gap: 10,
        width: "100%",
        boxSizing: "border-box",
      }}
    >
      {headingTitle || activeSpec.subtitle || activeSpec.dismissible ? (
        <div style={{ display: "flex", alignItems: "flex-start", justifyContent: "space-between", gap: 10 }}>
          <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
            {headingTitle ? (
              <div style={{ fontSize: 14, fontWeight: 600, color: "var(--fg-primary)", lineHeight: 1.35 }}>
                {headingTitle}
              </div>
            ) : null}
            {activeSpec.subtitle ? (
              <div style={{ fontSize: 12, color: "var(--fg-muted)", lineHeight: 1.4 }}>{activeSpec.subtitle}</div>
            ) : null}
          </div>
          {activeSpec.dismissible ? (
            <button
              type="button"
              data-genui-dismiss=""
              aria-label={copy.dismissLabel}
              onClick={() => updateState(reduceGenUiCardState(activeSpec, cardState, { type: "dismiss" }))}
              style={{
                backgroundColor: "transparent",
                border: "1px solid var(--border-subtle)",
                borderRadius: "var(--radius-mark)",
                color: "var(--fg-muted)",
                cursor: "pointer",
                fontSize: 12,
                fontWeight: 500,
                padding: "2px 8px",
                flexShrink: 0,
              }}
            >
              {copy.dismissLabel}
            </button>
          ) : null}
        </div>
      ) : null}

      <GenUiNodeView
        node={activeSpec.root}
        evaluated={evaluated}
        interactive={interactive}
        copy={copy}
        onStateChange={handleStateChange}
        onTriggerIntent={handleTriggerIntent}
        onCopyInline={handleCopyInline}
      />

      {feedback ? (
        <div role="status" data-genui-feedback="" style={{ fontSize: 12, color: "var(--fg-muted)" }}>
          {feedback}
        </div>
      ) : null}
    </div>
  );
}
