// L3 pure declarative renderer for all 22 GenUI node types (strictly zero-egress, CSP-safe, DESIGN.md tokens).
import { useState, type KeyboardEvent } from "react";
import type {
  GenUiAlign,
  GenUiButtonVariant,
  GenUiJustify,
  GenUiNode,
  GenUiSpacing,
  GenUiStateValue,
  GenUiTone,
} from "@goat2/contracts-rs";
import type { GenUiEvaluatedBindings } from "@goat2/client/genui";
import type { GenUiCardCopy } from "./types.ts";

const GAP_PX: Readonly<Record<GenUiSpacing, number>> = {
  compact: 6,
  default: 10,
  relaxed: 16,
};

const ALIGN_MAP: Readonly<Record<GenUiAlign, "flex-start" | "center" | "flex-end" | "stretch">> = {
  start: "flex-start",
  center: "center",
  end: "flex-end",
  stretch: "stretch",
};

const JUSTIFY_MAP: Readonly<Record<GenUiJustify, "flex-start" | "center" | "flex-end" | "space-between">> = {
  start: "flex-start",
  center: "center",
  end: "flex-end",
  between: "space-between",
};

function toneColor(tone: GenUiTone | null | undefined): string {
  switch (tone) {
    case "muted":
      return "var(--fg-muted)";
    case "info":
      return "var(--goat2-status-info)";
    case "danger":
      return "var(--signal-danger-text, var(--signal-danger))";
    default:
      return "var(--fg-primary)";
  }
}

function buttonStyle(variant: GenUiButtonVariant | null | undefined, disabled: boolean) {
  const base = {
    borderRadius: 8,
    cursor: disabled ? "not-allowed" : "pointer",
    fontSize: 12,
    fontWeight: 500,
    lineHeight: "18px",
    opacity: disabled ? 0.5 : 1,
    padding: "5px 11px",
    transition: "background-color 90ms ease-out, border-color 90ms ease-out",
  } as const;
  switch (variant ?? "secondary") {
    case "primary":
      return {
        ...base,
        backgroundColor: "var(--fg-primary)",
        border: "1px solid var(--fg-primary)",
        color: "var(--fg-on-primary)",
      };
    case "danger":
      return {
        ...base,
        backgroundColor: "transparent",
        border: "1px solid var(--signal-danger)",
        color: "var(--signal-danger-text, var(--signal-danger))",
      };
    case "ghost":
      return {
        ...base,
        backgroundColor: "transparent",
        border: "1px solid transparent",
        color: "var(--fg-secondary)",
      };
    default:
      return {
        ...base,
        backgroundColor: "var(--surface-bevel-inner)",
        border: "1px solid var(--border-bevel-inner)",
        color: "var(--fg-primary)",
      };
  }
}

function ownValue(values: Readonly<Record<string, GenUiStateValue>>, key: string): GenUiStateValue | undefined {
  return Object.prototype.hasOwnProperty.call(values, key) ? values[key] : undefined;
}

export interface GenUiNodeViewProps {
  readonly node: GenUiNode;
  readonly evaluated: GenUiEvaluatedBindings;
  readonly interactive: boolean;
  readonly copy: GenUiCardCopy;
  readonly onStateChange: (key: string, value: GenUiStateValue) => void;
  readonly onTriggerIntent: (intentId: string) => void;
  readonly onCopyInline: (text: string) => void;
}

function SectionNodeView(props: {
  readonly node: Extract<GenUiNode, { readonly type: "section" }>;
  readonly renderChild: (child: GenUiNode) => React.ReactNode;
  readonly copy: GenUiCardCopy;
}) {
  const [collapsed, setCollapsed] = useState(props.node.defaultCollapsed === true);
  const collapsible = props.node.collapsible === true;
  return (
    <section
      data-genui-node="section"
      data-genui-id={props.node.id}
      style={{
        border: "1px solid var(--border-subtle)",
        borderRadius: 8,
        padding: "10px 12px",
        display: "flex",
        flexDirection: "column",
        gap: 8,
      }}
    >
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
        <span style={{ fontSize: 13, fontWeight: 600, color: "var(--fg-primary)" }}>{props.node.title}</span>
        {collapsible ? (
          <button
            type="button"
            data-genui-section-toggle={props.node.id}
            aria-expanded={!collapsed}
            onClick={() => setCollapsed((prev) => !prev)}
            style={{
              backgroundColor: "transparent",
              border: "1px solid var(--border-subtle)",
              borderRadius: 6,
              color: "var(--fg-muted)",
              cursor: "pointer",
              fontSize: 12,
              fontWeight: 500,
              padding: "2px 8px",
            }}
          >
            {collapsed ? props.copy.expandLabel : props.copy.collapseLabel}
          </button>
        ) : null}
      </div>
      {!collapsed ? (
        <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          {props.node.children.map((child) => props.renderChild(child))}
        </div>
      ) : null}
    </section>
  );
}

function TabsNodeView(props: {
  readonly node: Extract<GenUiNode, { readonly type: "tabs" }>;
  readonly evaluated: GenUiEvaluatedBindings;
  readonly onStateChange: (key: string, value: GenUiStateValue) => void;
  readonly renderChild: (child: GenUiNode) => React.ReactNode;
}) {
  const firstTabId = props.node.tabs[0]?.id ?? "";
  const [localTab, setLocalTab] = useState(firstTabId);
  const boundRaw = props.node.stateKey ? ownValue(props.evaluated.values, props.node.stateKey) : undefined;
  const activeTabId =
    typeof boundRaw === "string" && props.node.tabs.some((tab) => tab.id === boundRaw)
      ? boundRaw
      : props.node.tabs.some((tab) => tab.id === localTab)
        ? localTab
        : firstTabId;
  const activeTab = props.node.tabs.find((tab) => tab.id === activeTabId) ?? props.node.tabs[0];

  const selectTab = (tabId: string) => {
    setLocalTab(tabId);
    if (props.node.stateKey) {
      props.onStateChange(props.node.stateKey, tabId);
    }
  };

  return (
    <div data-genui-node="tabs" data-genui-id={props.node.id} style={{ display: "flex", flexDirection: "column", gap: 10 }}>
      <div
        role="tablist"
        style={{
          display: "inline-flex",
          flexWrap: "wrap",
          gap: 4,
          padding: 3,
          borderRadius: 8,
          backgroundColor: "var(--surface-bevel-outer)",
          border: "1px solid var(--border-bevel-outer)",
          alignSelf: "flex-start",
        }}
      >
        {props.node.tabs.map((tab) => {
          const selected = tab.id === activeTabId;
          return (
            <button
              key={tab.id}
              type="button"
              role="tab"
              aria-selected={selected}
              data-genui-tab={tab.id}
              onClick={() => selectTab(tab.id)}
              style={{
                backgroundColor: selected ? "var(--surface-bevel-inner)" : "transparent",
                border: selected ? "1px solid var(--border-bevel-inner)" : "1px solid transparent",
                borderRadius: 6,
                color: selected ? "var(--fg-primary)" : "var(--fg-muted)",
                cursor: "pointer",
                fontSize: 12,
                fontWeight: selected ? 600 : 500,
                padding: "3px 10px",
              }}
            >
              {tab.label}
            </button>
          );
        })}
      </div>
      {activeTab ? (
        <div role="tabpanel" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          {activeTab.children.map((child) => props.renderChild(child))}
        </div>
      ) : null}
    </div>
  );
}

export function GenUiNodeView(props: GenUiNodeViewProps): React.ReactNode {
  const { node, evaluated, interactive, copy, onStateChange, onTriggerIntent, onCopyInline } = props;
  if (evaluated.hiddenNodeIds.has(node.id)) return null;

  const isDisabled = !interactive || evaluated.disabledNodeIds.has(node.id);
  const textOverride = evaluated.textOverrides.get(node.id);
  const renderChild = (child: GenUiNode) => (
    <GenUiNodeView
      key={child.id}
      node={child}
      evaluated={evaluated}
      interactive={interactive}
      copy={copy}
      onStateChange={onStateChange}
      onTriggerIntent={onTriggerIntent}
      onCopyInline={onCopyInline}
    />
  );

  switch (node.type) {
    case "stack":
      return (
        <div
          data-genui-node="stack"
          data-genui-id={node.id}
          style={{
            display: "flex",
            flexDirection: node.direction === "horizontal" ? "row" : "column",
            flexWrap: node.wrap ? "wrap" : "nowrap",
            gap: GAP_PX[node.gap ?? "default"],
            alignItems: ALIGN_MAP[node.align ?? "stretch"],
            justifyContent: JUSTIFY_MAP[node.justify ?? "start"],
          }}
        >
          {node.children.map(renderChild)}
        </div>
      );
    case "grid":
      return (
        <div
          data-genui-node="grid"
          data-genui-id={node.id}
          style={{
            display: "grid",
            gridTemplateColumns: `repeat(${Math.max(1, Math.min(4, node.columns))}, minmax(0, 1fr))`,
            gap: GAP_PX[node.gap ?? "default"],
          }}
        >
          {node.children.map(renderChild)}
        </div>
      );
    case "section":
      return <SectionNodeView node={node} renderChild={renderChild} copy={copy} />;
    case "divider":
      return (
        <div
          data-genui-node="divider"
          data-genui-id={node.id}
          style={{ display: "flex", alignItems: "center", gap: 8, marginBlock: 2 }}
        >
          <span style={{ flex: 1, height: 1, backgroundColor: "var(--border-subtle)" }} />
          {node.label ? (
            <span style={{ fontSize: 12, fontWeight: 500, color: "var(--fg-muted)" }}>{textOverride ?? node.label}</span>
          ) : null}
          {node.label ? <span style={{ flex: 1, height: 1, backgroundColor: "var(--border-subtle)" }} /> : null}
        </div>
      );
    case "spacer":
      return <div data-genui-node="spacer" data-genui-id={node.id} style={{ height: GAP_PX[node.size ?? "default"] }} />;
    case "tabs":
      return <TabsNodeView node={node} evaluated={evaluated} onStateChange={onStateChange} renderChild={renderChild} />;
    case "heading": {
      const content = textOverride ?? node.text;
      const fontSize = node.level === 1 ? 16 : node.level === 3 ? 13 : 14.5;
      return (
        <div
          role="heading"
          aria-level={node.level ?? 2}
          data-genui-node="heading"
          data-genui-id={node.id}
          style={{ fontSize, fontWeight: 600, lineHeight: 1.4, color: "var(--fg-primary)" }}
        >
          {content}
        </div>
      );
    }
    case "text": {
      const content = textOverride ?? node.text;
      const styleKind = node.style ?? "body";
      return (
        <p
          data-genui-node="text"
          data-genui-id={node.id}
          style={{
            margin: 0,
            fontSize: styleKind === "caption" ? 12 : styleKind === "mono" ? 12.5 : 13.5,
            lineHeight: 1.55,
            fontFamily: styleKind === "mono" ? "var(--font-mono)" : "var(--font-sans)",
            color: styleKind === "muted" || styleKind === "caption" ? "var(--fg-muted)" : toneColor(node.tone),
            whiteSpace: "pre-wrap",
          }}
        >
          {content}
        </p>
      );
    }
    case "badge":
      return (
        <span
          data-genui-node="badge"
          data-genui-id={node.id}
          style={{
            display: "inline-flex",
            alignItems: "center",
            alignSelf: "flex-start",
            borderRadius: 6,
            border: "1px solid var(--border-bevel-inner)",
            backgroundColor: "var(--surface-bevel-inner)",
            color: toneColor(node.tone),
            fontSize: 12,
            fontWeight: 500,
            lineHeight: "16px",
            padding: "2px 8px",
          }}
        >
          {textOverride ?? node.label}
        </span>
      );
    case "metric":
      return (
        <div
          data-genui-node="metric"
          data-genui-id={node.id}
          style={{
            border: "1px solid var(--border-subtle)",
            borderRadius: 8,
            padding: "8px 10px",
            backgroundColor: "var(--surface-well)",
            display: "flex",
            flexDirection: "column",
            gap: 2,
          }}
        >
          <span style={{ fontSize: 12, color: "var(--fg-muted)", fontWeight: 400 }}>{node.label}</span>
          <div style={{ display: "flex", alignItems: "baseline", gap: 6, fontVariantNumeric: "tabular-nums" }}>
            <span style={{ fontSize: 18, fontWeight: 600, color: "var(--fg-primary)" }}>{textOverride ?? node.value}</span>
            {node.unit ? <span style={{ fontSize: 12, color: "var(--fg-muted)" }}>{node.unit}</span> : null}
            {node.delta ? <span style={{ fontSize: 12, fontWeight: 500, color: "var(--fg-secondary)" }}>{node.delta}</span> : null}
          </div>
        </div>
      );
    case "key_value":
      return (
        <dl
          data-genui-node="key_value"
          data-genui-id={node.id}
          style={{ margin: 0, display: "flex", flexDirection: "column", gap: 6 }}
        >
          {node.items.map((item, idx) => (
            <div
              key={`${item.key}-${idx}`}
              style={{
                display: "flex",
                justifyContent: "space-between",
                alignItems: "baseline",
                gap: 12,
                fontSize: 12.5,
                borderBottom: idx < node.items.length - 1 ? "1px solid var(--border-subtle)" : "none",
                paddingBottom: idx < node.items.length - 1 ? 5 : 0,
              }}
            >
              <dt style={{ color: "var(--fg-muted)", fontWeight: 400 }}>{item.key}</dt>
              <dd
                style={{
                  margin: 0,
                  color: "var(--fg-primary)",
                  fontWeight: 500,
                  fontFamily: item.mono ? "var(--font-mono)" : "var(--font-sans)",
                  fontVariantNumeric: "tabular-nums",
                }}
              >
                {item.value}
              </dd>
            </div>
          ))}
        </dl>
      );
    case "table":
      return (
        <div data-genui-node="table" data-genui-id={node.id} style={{ overflowX: "auto" }}>
          <table
            style={{
              width: "100%",
              borderCollapse: "collapse",
              fontSize: 12.5,
              border: "1px solid var(--border-subtle)",
            }}
          >
            {node.caption ? (
              <caption style={{ textAlign: "left", fontSize: 12, color: "var(--fg-muted)", paddingBottom: 4 }}>
                {node.caption}
              </caption>
            ) : null}
            <thead>
              <tr style={{ backgroundColor: "var(--surface-row-hover)" }}>
                {node.columns.map((col) => (
                  <th
                    key={col.key}
                    style={{
                      textAlign: col.align === "end" ? "right" : col.align === "center" ? "center" : "left",
                      fontWeight: 600,
                      color: "var(--fg-primary)",
                      padding: "6px 8px",
                      borderBottom: "1px solid var(--border-subtle)",
                    }}
                  >
                    {col.label}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {node.rows.map((row, rIdx) => (
                <tr key={rIdx} style={{ borderTop: rIdx > 0 ? "1px solid var(--border-subtle)" : "none" }}>
                  {node.columns.map((col, cIdx) => (
                    <td
                      key={col.key}
                      style={{
                        textAlign: col.align === "end" ? "right" : col.align === "center" ? "center" : "left",
                        fontVariantNumeric: col.numeric ? "tabular-nums" : undefined,
                        color: "var(--fg-secondary)",
                        padding: "6px 8px",
                      }}
                    >
                      {row[cIdx] ?? ""}
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      );
    case "code":
      return (
        <div
          data-genui-node="code"
          data-genui-id={node.id}
          style={{
            border: "1px solid var(--border-subtle)",
            borderRadius: 8,
            backgroundColor: "var(--surface-well)",
            overflow: "hidden",
          }}
        >
          <div
            style={{
              display: "flex",
              justifyContent: "space-between",
              alignItems: "center",
              padding: "4px 10px",
              borderBottom: "1px solid var(--border-subtle)",
              fontSize: 12,
              color: "var(--fg-muted)",
            }}
          >
            <span>{node.language ?? ""}</span>
            {node.copyable !== false ? (
              <button
                type="button"
                disabled={isDisabled}
                data-genui-code-copy={node.id}
                onClick={() => onCopyInline(textOverride ?? node.code)}
                style={{
                  backgroundColor: "transparent",
                  border: "none",
                  color: "var(--fg-secondary)",
                  cursor: isDisabled ? "not-allowed" : "pointer",
                  opacity: isDisabled ? 0.5 : 1,
                  fontSize: 12,
                  fontWeight: 500,
                  padding: "2px 6px",
                }}
              >
                {copy.copyLabel}
              </button>
            ) : null}
          </div>
          <pre
            style={{
              margin: 0,
              padding: "8px 10px",
              fontSize: 12.5,
              lineHeight: 1.5,
              fontFamily: "var(--font-mono)",
              color: "var(--fg-primary)",
              overflowX: "auto",
            }}
          >
            <code>{textOverride ?? node.code}</code>
          </pre>
        </div>
      );
    case "progress": {
      const max = node.max && node.max > 0 ? node.max : 100;
      const pct = Math.max(0, Math.min(100, Math.round((node.value / max) * 100)));
      return (
        <div data-genui-node="progress" data-genui-id={node.id} style={{ display: "flex", flexDirection: "column", gap: 4 }}>
          <div style={{ display: "flex", justifyContent: "space-between", fontSize: 12, fontVariantNumeric: "tabular-nums" }}>
            <span style={{ color: "var(--fg-secondary)", fontWeight: 500 }}>{textOverride ?? node.label ?? ""}</span>
            <span style={{ color: "var(--fg-muted)" }}>{pct}%</span>
          </div>
          <div
            role="progressbar"
            aria-valuenow={node.value}
            aria-valuemin={0}
            aria-valuemax={max}
            style={{
              height: 6,
              borderRadius: 999,
              backgroundColor: "var(--surface-bevel-outer)",
              border: "1px solid var(--border-subtle)",
              overflow: "hidden",
            }}
          >
            <div style={{ width: `${pct}%`, height: "100%", backgroundColor: "var(--fg-primary)" }} />
          </div>
        </div>
      );
    }
    case "callout":
      return (
        <div
          data-genui-node="callout"
          data-genui-id={node.id}
          role={node.tone === "danger" ? "alert" : "note"}
          style={{
            border: "1px solid var(--border-subtle)",
            borderRadius: 8,
            backgroundColor: "var(--surface-well)",
            padding: "8px 10px",
            display: "flex",
            flexDirection: "column",
            gap: 3,
          }}
        >
          {node.title ? (
            <strong style={{ fontSize: 12.5, fontWeight: 600, color: toneColor(node.tone) }}>{node.title}</strong>
          ) : null}
          <span style={{ fontSize: 12.5, color: "var(--fg-secondary)", lineHeight: 1.5 }}>{textOverride ?? node.body}</span>
        </div>
      );
    case "list": {
      const Tag = node.style === "ordered" ? "ol" : "ul";
      return (
        <Tag
          data-genui-node="list"
          data-genui-id={node.id}
          style={{
            margin: 0,
            paddingLeft: node.style === "checklist" ? 0 : 18,
            listStyle: node.style === "checklist" ? "none" : undefined,
            display: "flex",
            flexDirection: "column",
            gap: 4,
            fontSize: 13,
            color: "var(--fg-secondary)",
          }}
        >
          {node.items.map((item, idx) => (
            <li key={idx} style={{ display: node.style === "checklist" ? "flex" : "list-item", alignItems: "center", gap: 6 }}>
              {node.style === "checklist" ? (
                <span aria-hidden="true" style={{ fontSize: 12, color: item.checked ? "var(--fg-primary)" : "var(--fg-muted)" }}>
                  {item.checked ? "[x]" : "[ ]"}
                </span>
              ) : null}
              <span>{item.text}</span>
            </li>
          ))}
        </Tag>
      );
    }
    case "button": {
      const disabled = isDisabled || node.disabled === true;
      return (
        <button
          type="button"
          data-genui-node="button"
          data-genui-id={node.id}
          data-genui-intent={node.intentId}
          disabled={disabled}
          onClick={() => {
            if (!disabled) onTriggerIntent(node.intentId);
          }}
          style={buttonStyle(node.variant, disabled)}
        >
          {textOverride ?? node.label}
        </button>
      );
    }
    case "text_input": {
      const key = evaluated.valueKeyByNodeId.get(node.id) ?? node.stateKey;
      const rawVal = ownValue(evaluated.values, key);
      const strVal = typeof rawVal === "string" ? rawVal : typeof rawVal === "number" ? String(rawVal) : "";
      const handleKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
        if (event.nativeEvent.isComposing || event.keyCode === 229) return;
        if (event.key === "Enter" && node.submitIntentId && !isDisabled) {
          event.preventDefault();
          onTriggerIntent(node.submitIntentId);
        }
      };
      const sharedStyle = {
        width: "100%",
        boxSizing: "border-box" as const,
        borderRadius: 8,
        border: "1px solid var(--border-bevel-inner)",
        backgroundColor: "var(--surface-well)",
        color: "var(--fg-primary)",
        fontSize: 13,
        lineHeight: 1.45,
        padding: "6px 10px",
      };
      return (
        <label data-genui-node="text_input" data-genui-id={node.id} style={{ display: "flex", flexDirection: "column", gap: 4 }}>
          <span style={{ fontSize: 12, fontWeight: 500, color: "var(--fg-secondary)" }}>{node.label}</span>
          {node.multiline ? (
            <textarea
              value={strVal}
              disabled={isDisabled}
              placeholder={node.placeholder ?? undefined}
              rows={3}
              onChange={(e) => onStateChange(key, e.target.value)}
              style={sharedStyle}
            />
          ) : (
            <input
              type="text"
              value={strVal}
              disabled={isDisabled}
              placeholder={node.placeholder ?? undefined}
              onChange={(e) => onStateChange(key, e.target.value)}
              onKeyDown={handleKeyDown}
              style={sharedStyle}
            />
          )}
        </label>
      );
    }
    case "select": {
      const key = evaluated.valueKeyByNodeId.get(node.id) ?? node.stateKey;
      const rawVal = ownValue(evaluated.values, key);
      const strVal = typeof rawVal === "string" ? rawVal : (node.options[0]?.value ?? "");
      return (
        <label data-genui-node="select" data-genui-id={node.id} style={{ display: "flex", flexDirection: "column", gap: 4 }}>
          <span style={{ fontSize: 12, fontWeight: 500, color: "var(--fg-secondary)" }}>{node.label}</span>
          <select
            value={strVal}
            disabled={isDisabled}
            onChange={(e) => onStateChange(key, e.target.value)}
            style={{
              borderRadius: 8,
              border: "1px solid var(--border-bevel-inner)",
              backgroundColor: "var(--surface-well)",
              color: "var(--fg-primary)",
              fontSize: 13,
              padding: "6px 10px",
            }}
          >
            {node.options.map((opt) => (
              <option key={opt.value} value={opt.value}>
                {opt.label}
              </option>
            ))}
          </select>
        </label>
      );
    }
    case "toggle": {
      const key = evaluated.valueKeyByNodeId.get(node.id) ?? node.stateKey;
      const checked = ownValue(evaluated.values, key) === true;
      return (
        <label
          data-genui-node="toggle"
          data-genui-id={node.id}
          style={{ display: "flex", alignItems: "flex-start", justifyContent: "space-between", gap: 10, cursor: isDisabled ? "not-allowed" : "pointer" }}
        >
          <span style={{ display: "flex", flexDirection: "column", gap: 2 }}>
            <span style={{ fontSize: 13, fontWeight: 500, color: "var(--fg-primary)" }}>{node.label}</span>
            {node.description ? <span style={{ fontSize: 12, color: "var(--fg-muted)" }}>{node.description}</span> : null}
          </span>
          <input
            type="checkbox"
            checked={checked}
            disabled={isDisabled}
            onChange={(e) => onStateChange(key, e.target.checked)}
            style={{ width: 16, height: 16, marginTop: 2 }}
          />
        </label>
      );
    }
    case "slider": {
      const key = evaluated.valueKeyByNodeId.get(node.id) ?? node.stateKey;
      const rawVal = ownValue(evaluated.values, key);
      const numVal = typeof rawVal === "number" && Number.isFinite(rawVal) ? rawVal : node.min;
      return (
        <label data-genui-node="slider" data-genui-id={node.id} style={{ display: "flex", flexDirection: "column", gap: 4 }}>
          <span style={{ display: "flex", justifyContent: "space-between", fontSize: 12, fontVariantNumeric: "tabular-nums" }}>
            <span style={{ fontWeight: 500, color: "var(--fg-secondary)" }}>{node.label}</span>
            <span style={{ color: "var(--fg-primary)", fontWeight: 600 }}>
              {numVal}
              {node.unit ?? ""}
            </span>
          </span>
          <input
            type="range"
            min={node.min}
            max={node.max}
            step={node.step ?? 1}
            value={numVal}
            disabled={isDisabled}
            onChange={(e) => onStateChange(key, Number(e.target.value))}
          />
        </label>
      );
    }
    case "radio_group": {
      const key = evaluated.valueKeyByNodeId.get(node.id) ?? node.stateKey;
      const rawVal = ownValue(evaluated.values, key);
      const selected = typeof rawVal === "string" ? rawVal : (node.options[0]?.value ?? "");
      return (
        <fieldset
          data-genui-node="radio_group"
          data-genui-id={node.id}
          style={{ border: "none", margin: 0, padding: 0, display: "flex", flexDirection: "column", gap: 6 }}
        >
          <legend style={{ fontSize: 12, fontWeight: 500, color: "var(--fg-secondary)", padding: 0, marginBottom: 2 }}>
            {node.label}
          </legend>
          {node.options.map((opt) => (
            <label
              key={opt.value}
              style={{ display: "flex", alignItems: "flex-start", gap: 8, fontSize: 13, color: "var(--fg-primary)", cursor: isDisabled ? "not-allowed" : "pointer" }}
            >
              <input
                type="radio"
                name={`genui-radio-${node.id}`}
                value={opt.value}
                checked={selected === opt.value}
                disabled={isDisabled}
                onChange={() => onStateChange(key, opt.value)}
                style={{ marginTop: 3 }}
              />
              <span style={{ display: "flex", flexDirection: "column", gap: 1 }}>
                <span style={{ fontWeight: 500 }}>{opt.label}</span>
                {opt.description ? <span style={{ fontSize: 12, color: "var(--fg-muted)" }}>{opt.description}</span> : null}
              </span>
            </label>
          ))}
        </fieldset>
      );
    }
  }
}
