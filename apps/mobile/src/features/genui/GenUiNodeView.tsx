import { useState, type ReactNode } from "react";
import {
  Pressable,
  ScrollView,
  useWindowDimensions,
  View,
  type ViewStyle,
} from "react-native";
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

import { AppText, AppTextInput } from "../../components/ui/AppText";
import type { GenUiCardCopy } from "./types";

const GAP: Readonly<Record<GenUiSpacing, number>> = { compact: 6, default: 10, relaxed: 16 };
const ALIGN: Readonly<Record<GenUiAlign, ViewStyle["alignItems"]>> = {
  start: "flex-start",
  center: "center",
  end: "flex-end",
  stretch: "stretch",
};
const JUSTIFY: Readonly<Record<GenUiJustify, ViewStyle["justifyContent"]>> = {
  start: "flex-start",
  center: "center",
  end: "flex-end",
  between: "space-between",
};

function ownValue(
  values: Readonly<Record<string, GenUiStateValue>>,
  key: string,
): GenUiStateValue | undefined {
  return Object.prototype.hasOwnProperty.call(values, key) ? values[key] : undefined;
}

function toneClass(tone: GenUiTone | null | undefined): string {
  switch (tone) {
    case "muted":
      return "text-foreground-muted";
    case "info":
      return "text-primary-text";
    case "danger":
      return "text-danger-foreground";
    default:
      return "text-foreground";
  }
}

function buttonClasses(variant: GenUiButtonVariant | null | undefined, disabled: boolean): string {
  const base = "min-h-12 min-w-12 items-center justify-center rounded-xl border px-4";
  if (disabled) return `${base} border-border bg-subtle-strong opacity-60`;
  switch (variant ?? "secondary") {
    case "primary":
      return `${base} border-primary bg-primary`;
    case "danger":
      return `${base} border-danger-border bg-card`;
    case "ghost":
      return `${base} border-transparent bg-transparent`;
    default:
      return `${base} border-border bg-secondary`;
  }
}

function buttonLabelClasses(variant: GenUiButtonVariant | null | undefined, disabled: boolean): string {
  if (disabled) return "font-goat-medium text-sm text-foreground-muted";
  switch (variant ?? "secondary") {
    case "primary":
      return "font-goat-semibold text-sm text-primary-foreground";
    case "danger":
      return "font-goat-semibold text-sm text-danger-foreground";
    case "ghost":
      return "font-goat-medium text-sm text-foreground";
    default:
      return "font-goat-medium text-sm text-secondary-foreground";
  }
}

export function genUiGridColumns(requested: number, windowWidth: number): number {
  return Math.max(1, Math.min(windowWidth < 380 ? 2 : 4, requested));
}

export interface GenUiNodeViewProps {
  readonly node: GenUiNode;
  readonly evaluated: GenUiEvaluatedBindings;
  readonly interactive: boolean;
  readonly copy: GenUiCardCopy;
  readonly onStateChange: (key: string, value: GenUiStateValue) => void;
  readonly onTriggerIntent: (intentId: string) => void;
  readonly onCopyInline: (text: string) => void;
  /** False for an intent this screen cannot carry out: its control renders disabled, never dead. */
  readonly canTriggerIntent?: ((intentId: string) => boolean) | undefined;
}

function SectionNodeView(props: {
  readonly node: Extract<GenUiNode, { readonly type: "section" }>;
  readonly disabled: boolean;
  readonly copy: GenUiCardCopy;
  readonly renderChild: (child: GenUiNode) => ReactNode;
}) {
  const [collapsed, setCollapsed] = useState(props.node.defaultCollapsed === true);
  return (
    <View
      testID={`genui-node-section-${props.node.id}`}
      className="gap-2 rounded-xl border border-border bg-card p-3"
    >
      <View className="min-h-12 flex-row items-center justify-between gap-2">
        <AppText className="min-w-0 flex-1 font-goat-semibold text-sm text-foreground">
          {props.node.title}
        </AppText>
        {props.node.collapsible ? (
          <Pressable
            accessibilityRole="button"
            accessibilityState={{ expanded: !collapsed, disabled: props.disabled }}
            disabled={props.disabled}
            className="min-h-12 min-w-12 items-center justify-center rounded-xl px-3"
            onPress={() => setCollapsed((value) => !value)}
          >
            <AppText className="font-goat-medium text-xs text-foreground-muted">
              {collapsed ? props.copy.expandLabel : props.copy.collapseLabel}
            </AppText>
          </Pressable>
        ) : null}
      </View>
      {!collapsed ? <View className="gap-2">{props.node.children.map(props.renderChild)}</View> : null}
    </View>
  );
}

function TabsNodeView(props: {
  readonly node: Extract<GenUiNode, { readonly type: "tabs" }>;
  readonly evaluated: GenUiEvaluatedBindings;
  readonly disabled: boolean;
  readonly onStateChange: (key: string, value: GenUiStateValue) => void;
  readonly renderChild: (child: GenUiNode) => ReactNode;
}) {
  const firstTabId = props.node.tabs[0]?.id ?? "";
  const [localTab, setLocalTab] = useState(firstTabId);
  const bound = props.node.stateKey
    ? ownValue(props.evaluated.values, props.node.stateKey)
    : undefined;
  const activeTabId =
    typeof bound === "string" && props.node.tabs.some((tab) => tab.id === bound)
      ? bound
      : props.node.tabs.some((tab) => tab.id === localTab)
        ? localTab
        : firstTabId;
  const activeTab = props.node.tabs.find((tab) => tab.id === activeTabId) ?? props.node.tabs[0];
  const selectTab = (tabId: string) => {
    setLocalTab(tabId);
    if (props.node.stateKey) props.onStateChange(props.node.stateKey, tabId);
  };
  return (
    <View testID={`genui-node-tabs-${props.node.id}`} className="gap-2">
      <View accessibilityRole="tablist" className="flex-row flex-wrap gap-1 rounded-xl bg-subtle p-1">
        {props.node.tabs.map((tab) => {
          const selected = tab.id === activeTabId;
          return (
            <Pressable
              key={tab.id}
              testID={`genui-tab-${props.node.id}-${tab.id}`}
              accessibilityRole="tab"
              accessibilityState={{ selected, disabled: props.disabled }}
              disabled={props.disabled}
              className={`min-h-12 min-w-12 items-center justify-center rounded-lg px-3 ${
                selected ? "bg-card" : "bg-transparent"
              }`}
              onPress={() => selectTab(tab.id)}
            >
              <AppText
                className={`text-xs ${
                  selected ? "font-goat-semibold text-foreground" : "font-goat-medium text-foreground-muted"
                }`}
              >
                {tab.label}
              </AppText>
            </Pressable>
          );
        })}
      </View>
      {activeTab ? <View className="gap-2">{activeTab.children.map(props.renderChild)}</View> : null}
    </View>
  );
}

function GridNodeView(props: {
  readonly node: Extract<GenUiNode, { readonly type: "grid" }>;
  readonly renderChild: (child: GenUiNode) => ReactNode;
}) {
  const { width } = useWindowDimensions();
  const columns = genUiGridColumns(props.node.columns, width);
  const rows: GenUiNode[][] = [];
  for (let index = 0; index < props.node.children.length; index += columns) {
    rows.push(props.node.children.slice(index, index + columns));
  }
  return (
    <View
      testID={`genui-grid-${props.node.id}-${columns}`}
      className="w-full"
      style={{ gap: GAP[props.node.gap ?? "default"] }}
    >
      {rows.map((row, rowIndex) => (
        <View key={rowIndex} className="flex-row" style={{ gap: GAP[props.node.gap ?? "default"] }}>
          {row.map((child) => (
            <View key={child.id} className="min-w-0 flex-1">
              {props.renderChild(child)}
            </View>
          ))}
          {Array.from({ length: columns - row.length }, (_, index) => (
            <View key={`empty-${index}`} className="flex-1" />
          ))}
        </View>
      ))}
    </View>
  );
}

function SelectNodeView(props: {
  readonly node: Extract<GenUiNode, { readonly type: "select" }>;
  readonly value: GenUiStateValue | undefined;
  readonly disabled: boolean;
  readonly onStateChange: (key: string, value: GenUiStateValue) => void;
}) {
  const [open, setOpen] = useState(false);
  const selected =
    typeof props.value === "string" && props.node.options.some((option) => option.value === props.value)
      ? props.value
      : (props.node.options[0]?.value ?? "");
  const selectedOption = props.node.options.find((option) => option.value === selected) ?? props.node.options[0];
  return (
    <View testID={`genui-node-select-${props.node.id}`} className="gap-1">
      <AppText className="font-goat-medium text-xs text-foreground-muted">{props.node.label}</AppText>
      <Pressable
        accessibilityRole="button"
        accessibilityState={{ expanded: open, disabled: props.disabled }}
        disabled={props.disabled}
        className="min-h-12 flex-row items-center justify-between rounded-xl border border-input-border bg-input px-3"
        onPress={() => setOpen((value) => !value)}
      >
        <AppText className="min-w-0 flex-1 text-sm text-foreground">{selectedOption?.label ?? ""}</AppText>
        <AppText className="text-xs text-foreground-muted">{open ? "-" : "+"}</AppText>
      </Pressable>
      {open ? (
        <View className="overflow-hidden rounded-xl border border-border bg-card">
          {props.node.options.map((option) => (
            <Pressable
              key={option.value}
              accessibilityRole="menuitem"
              accessibilityState={{ selected: option.value === selected }}
              className={`min-h-12 justify-center px-3 ${option.value === selected ? "bg-subtle" : "bg-card"}`}
              onPress={() => {
                props.onStateChange(props.node.stateKey, option.value);
                setOpen(false);
              }}
            >
              <AppText className="text-sm text-foreground">{option.label}</AppText>
              {option.description ? (
                <AppText className="text-xs text-foreground-muted">{option.description}</AppText>
              ) : null}
            </Pressable>
          ))}
        </View>
      ) : null}
    </View>
  );
}

function SliderNodeView(props: {
  readonly node: Extract<GenUiNode, { readonly type: "slider" }>;
  readonly value: number;
  readonly disabled: boolean;
  readonly onStateChange: (key: string, value: GenUiStateValue) => void;
}) {
  const { node } = props;
  const [width, setWidth] = useState(0);
  const step = node.step ?? 1;
  const fraction = Math.max(0, Math.min(1, (props.value - node.min) / (node.max - node.min)));
  const commit = (raw: number) => {
    if (props.disabled) return;
    const stepped = node.min + Math.round((raw - node.min) / step) * step;
    const next = Math.max(node.min, Math.min(node.max, stepped));
    if (next !== props.value) props.onStateChange(node.stateKey, next);
  };
  return (
    <View testID={`genui-node-slider-${node.id}`} className="gap-1">
      <View className="flex-row items-center justify-between gap-2">
        <AppText className="font-goat-medium text-xs text-foreground-muted">{node.label}</AppText>
        <AppText tabular className="font-goat-semibold text-xs text-foreground">
          {props.value}
          {node.unit ?? ""}
        </AppText>
      </View>
      <View className="flex-row items-center gap-2">
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={`${node.label} -`}
          accessibilityState={{ disabled: props.disabled }}
          disabled={props.disabled}
          className="min-h-12 min-w-12 items-center justify-center rounded-xl bg-subtle"
          onPress={() => commit(props.value - step)}
        >
          <AppText className="text-base text-foreground">-</AppText>
        </Pressable>
        <Pressable
          accessibilityRole="adjustable"
          accessibilityLabel={node.label}
          accessibilityState={{ disabled: props.disabled }}
          accessibilityValue={{ min: node.min, max: node.max, now: props.value, text: `${props.value}${node.unit ?? ""}` }}
          accessibilityActions={[{ name: "increment" }, { name: "decrement" }]}
          onAccessibilityAction={({ nativeEvent }) => {
            if (nativeEvent.actionName === "increment") commit(props.value + step);
            if (nativeEvent.actionName === "decrement") commit(props.value - step);
          }}
          disabled={props.disabled}
          className="h-12 min-w-12 flex-1 justify-center px-1"
          onLayout={(event) => setWidth(event.nativeEvent.layout.width)}
          onPress={(event) => {
            if (width > 0) commit(node.min + (event.nativeEvent.locationX / width) * (node.max - node.min));
          }}
        >
          <View className="h-2 overflow-hidden rounded-full bg-subtle-strong">
            <View className="h-full rounded-full bg-primary" style={{ width: `${fraction * 100}%` }} />
          </View>
        </Pressable>
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={`${node.label} +`}
          accessibilityState={{ disabled: props.disabled }}
          disabled={props.disabled}
          className="min-h-12 min-w-12 items-center justify-center rounded-xl bg-subtle"
          onPress={() => commit(props.value + step)}
        >
          <AppText className="text-base text-foreground">+</AppText>
        </Pressable>
      </View>
    </View>
  );
}

export function GenUiNodeView(props: GenUiNodeViewProps): ReactNode {
  const { node, evaluated, interactive, copy, onStateChange, onTriggerIntent, onCopyInline } = props;
  if (evaluated.hiddenNodeIds.has(node.id)) return null;
  const disabled = !interactive || evaluated.disabledNodeIds.has(node.id);
  const textOverride = evaluated.textOverrides.get(node.id);
  const renderChild = (child: GenUiNode) => (
    <GenUiNodeView key={child.id} {...props} node={child} />
  );
  switch (node.type) {
    case "stack":
      return (
        <View
          testID={`genui-node-stack-${node.id}`}
          style={{
            flexDirection: node.direction === "horizontal" ? "row" : "column",
            flexWrap: node.wrap ? "wrap" : "nowrap",
            gap: GAP[node.gap ?? "default"],
            alignItems: ALIGN[node.align ?? "stretch"],
            justifyContent: JUSTIFY[node.justify ?? "start"],
          }}
        >
          {node.children.map(renderChild)}
        </View>
      );
    case "grid":
      return <GridNodeView node={node} renderChild={renderChild} />;
    case "section":
      return <SectionNodeView node={node} disabled={disabled} copy={copy} renderChild={renderChild} />;
    case "divider":
      return (
        <View testID={`genui-node-divider-${node.id}`} className="h-12 flex-row items-center gap-2">
          <View className="h-px flex-1 bg-border" />
          {node.label ? (
            <>
              <AppText className="font-goat-medium text-xs text-foreground-muted">
                {textOverride ?? node.label}
              </AppText>
              <View className="h-px flex-1 bg-border" />
            </>
          ) : null}
        </View>
      );
    case "spacer":
      return <View testID={`genui-node-spacer-${node.id}`} style={{ height: GAP[node.size ?? "default"] }} />;
    case "tabs":
      return (
        <TabsNodeView
          node={node}
          evaluated={evaluated}
          disabled={disabled}
          onStateChange={onStateChange}
          renderChild={renderChild}
        />
      );
    case "heading":
      return (
        <AppText
          testID={`genui-node-heading-${node.id}`}
          accessibilityRole="header"
          className={`font-goat-semibold text-foreground ${
            node.level === 1 ? "text-lg" : node.level === 3 ? "text-sm" : "text-base"
          }`}
        >
          {textOverride ?? node.text}
        </AppText>
      );
    case "text":
      return (
        <AppText
          testID={`genui-node-text-${node.id}`}
          className={`${node.style === "mono" ? "font-mono" : "font-sans"} ${
            node.style === "caption" || node.style === "muted"
              ? "text-xs text-foreground-muted"
              : `text-sm ${toneClass(node.tone)}`
          }`}
        >
          {textOverride ?? node.text}
        </AppText>
      );
    case "badge":
      return (
        <View
          testID={`genui-node-badge-${node.id}`}
          className={`min-h-12 items-start justify-center rounded-xl border px-3 ${
            node.tone === "danger" ? "border-danger-border bg-danger" : "border-border bg-subtle"
          }`}
        >
          <AppText className={`font-goat-medium text-xs ${toneClass(node.tone)}`}>
            {textOverride ?? node.label}
          </AppText>
        </View>
      );
    case "metric":
      return (
        <View testID={`genui-node-metric-${node.id}`} className="gap-1 rounded-xl border border-border bg-subtle p-3">
          <AppText className="text-xs text-foreground-muted">{node.label}</AppText>
          <View className="flex-row flex-wrap items-baseline gap-1.5">
            <AppText tabular className="font-goat-semibold text-lg text-foreground">
              {textOverride ?? node.value}
            </AppText>
            {node.unit ? <AppText className="text-xs text-foreground-muted">{node.unit}</AppText> : null}
            {node.delta ? <AppText className="font-goat-medium text-xs text-foreground">{node.delta}</AppText> : null}
          </View>
        </View>
      );
    case "key_value":
      return (
        <View testID={`genui-node-key_value-${node.id}`} className="gap-2">
          {node.items.map((item, index) => (
            <View key={`${item.key}-${index}`} className="flex-row items-start justify-between gap-3 border-b border-border pb-2">
              <AppText className="min-w-0 flex-1 text-xs text-foreground-muted">{item.key}</AppText>
              <AppText tabular className={`min-w-0 flex-1 text-right text-xs text-foreground ${item.mono ? "font-mono" : "font-sans"}`}>
                {item.value}
              </AppText>
            </View>
          ))}
        </View>
      );
    case "table":
      return (
        <ScrollView testID={`genui-node-table-${node.id}`} horizontal className="rounded-xl border border-border">
          <View style={{ minWidth: node.columns.length * 112 }}>
            {node.caption ? (
              <AppText className="p-2 text-xs text-foreground-muted">{node.caption}</AppText>
            ) : null}
            <View className="flex-row bg-subtle">
              {node.columns.map((column) => (
                <View key={column.key} className="min-h-12 flex-1 justify-center border-b border-border p-2">
                  <AppText
                    className={`font-goat-semibold text-xs text-foreground ${
                      column.align === "end" ? "text-right" : column.align === "center" ? "text-center" : "text-left"
                    }`}
                  >
                    {column.label}
                  </AppText>
                </View>
              ))}
            </View>
            {node.rows.map((row, rowIndex) => (
              <View key={rowIndex} className="min-h-12 flex-row border-b border-border">
                {node.columns.map((column, columnIndex) => (
                  <View key={column.key} className="flex-1 justify-center p-2">
                    <AppText
                      tabular={column.numeric ?? false}
                      className={`text-xs text-foreground ${
                        column.align === "end" ? "text-right" : column.align === "center" ? "text-center" : "text-left"
                      }`}
                    >
                      {row[columnIndex] ?? ""}
                    </AppText>
                  </View>
                ))}
              </View>
            ))}
          </View>
        </ScrollView>
      );
    case "code":
      return (
        <View testID={`genui-node-code-${node.id}`} className="overflow-hidden rounded-xl border border-border bg-subtle">
          <View className="min-h-12 flex-row items-center justify-between gap-2 border-b border-border px-3">
            <AppText className="font-mono text-xs text-foreground-muted">{node.language ?? ""}</AppText>
            {node.copyable !== false ? (
              <Pressable
                testID={`genui-code-copy-${node.id}`}
                accessibilityRole="button"
                accessibilityState={{ disabled }}
                disabled={disabled}
                className="min-h-12 min-w-12 items-center justify-center px-2"
                onPress={() => onCopyInline(textOverride ?? node.code)}
              >
                <AppText className="font-goat-medium text-xs text-foreground">{copy.copyLabel}</AppText>
              </Pressable>
            ) : null}
          </View>
          <ScrollView horizontal className="p-3">
            <AppText selectable className="font-mono text-xs text-foreground">
              {textOverride ?? node.code}
            </AppText>
          </ScrollView>
        </View>
      );
    case "progress": {
      const max = node.max && node.max > 0 ? node.max : 100;
      const percent = Math.max(0, Math.min(100, Math.round((node.value / max) * 100)));
      return (
        <View testID={`genui-node-progress-${node.id}`} className="gap-1">
          <View className="flex-row justify-between gap-2">
            <AppText className="font-goat-medium text-xs text-foreground">{textOverride ?? node.label ?? ""}</AppText>
            <AppText tabular className="text-xs text-foreground-muted">{percent}%</AppText>
          </View>
          <View
            accessibilityRole="progressbar"
            accessibilityValue={{ min: 0, max, now: node.value, text: `${percent}%` }}
            className="h-2 overflow-hidden rounded-full bg-subtle-strong"
          >
            <View className="h-full rounded-full bg-primary" style={{ width: `${percent}%` }} />
          </View>
        </View>
      );
    }
    case "callout":
      return (
        <View
          testID={`genui-node-callout-${node.id}`}
          accessibilityRole={node.tone === "danger" ? "alert" : "text"}
          className={`gap-1 rounded-xl border p-3 ${node.tone === "danger" ? "border-danger-border bg-danger" : "border-border bg-subtle"}`}
        >
          {node.title ? (
            <AppText className={`font-goat-semibold text-xs ${toneClass(node.tone)}`}>{node.title}</AppText>
          ) : null}
          <AppText className="text-sm text-foreground">{textOverride ?? node.body}</AppText>
        </View>
      );
    case "list":
      return (
        <View testID={`genui-node-list-${node.id}`} className="gap-1">
          {node.items.map((item, index) => (
            <View key={index} className="min-h-12 flex-row items-center gap-2">
              <AppText className="w-8 text-xs text-foreground-muted">
                {node.style === "ordered"
                  ? `${index + 1}.`
                  : node.style === "checklist"
                    ? item.checked
                      ? "[x]"
                      : "[ ]"
                    : "-"}
              </AppText>
              <AppText className="min-w-0 flex-1 text-sm text-foreground">{item.text}</AppText>
            </View>
          ))}
        </View>
      );
    case "button": {
      const isDisabled =
        disabled || node.disabled === true || props.canTriggerIntent?.(node.intentId) === false;
      return (
        <Pressable
          testID={`genui-node-button-${node.id}`}
          accessibilityRole="button"
          accessibilityState={{ disabled: isDisabled }}
          disabled={isDisabled}
          className={buttonClasses(node.variant, isDisabled)}
          onPress={() => onTriggerIntent(node.intentId)}
        >
          <AppText className={buttonLabelClasses(node.variant, isDisabled)}>
            {textOverride ?? node.label}
          </AppText>
        </Pressable>
      );
    }
    case "text_input": {
      const key = evaluated.valueKeyByNodeId.get(node.id) ?? node.stateKey;
      const value = ownValue(evaluated.values, key);
      const text = typeof value === "string" ? value : typeof value === "number" ? String(value) : "";
      return (
        <View testID={`genui-node-text_input-${node.id}`} className="gap-1">
          <AppText className="font-goat-medium text-xs text-foreground-muted">{node.label}</AppText>
          <AppTextInput
            value={text}
            editable={!disabled}
            multiline={node.multiline ?? false}
            placeholder={node.placeholder ?? undefined}
            onChangeText={(next) => onStateChange(key, next)}
            onSubmitEditing={() => {
              if (
                !node.multiline &&
                node.submitIntentId &&
                !disabled &&
                props.canTriggerIntent?.(node.submitIntentId) !== false
              )
                onTriggerIntent(node.submitIntentId);
            }}
            className={node.multiline ? "min-h-24" : "min-h-12"}
          />
        </View>
      );
    }
    case "select": {
      const key = evaluated.valueKeyByNodeId.get(node.id) ?? node.stateKey;
      return (
        <SelectNodeView
          node={node}
          value={ownValue(evaluated.values, key)}
          disabled={disabled}
          onStateChange={onStateChange}
        />
      );
    }
    case "toggle": {
      const key = evaluated.valueKeyByNodeId.get(node.id) ?? node.stateKey;
      const checked = ownValue(evaluated.values, key) === true;
      return (
        <Pressable
          testID={`genui-node-toggle-${node.id}`}
          accessibilityRole="switch"
          accessibilityState={{ checked, disabled }}
          disabled={disabled}
          className="min-h-12 flex-row items-center justify-between gap-3"
          onPress={() => onStateChange(key, !checked)}
        >
          <View className="min-w-0 flex-1">
            <AppText className="font-goat-medium text-sm text-foreground">{node.label}</AppText>
            {node.description ? <AppText className="text-xs text-foreground-muted">{node.description}</AppText> : null}
          </View>
          <View className={`h-8 w-14 justify-center rounded-full border p-1 ${checked ? "border-primary bg-primary" : "border-border bg-subtle-strong"}`}>
            <View className={`size-5 rounded-full ${checked ? "self-end bg-primary-foreground" : "self-start bg-foreground-muted"}`} />
          </View>
        </Pressable>
      );
    }
    case "slider": {
      const key = evaluated.valueKeyByNodeId.get(node.id) ?? node.stateKey;
      const value = ownValue(evaluated.values, key);
      const number = typeof value === "number" && Number.isFinite(value) ? value : node.min;
      return <SliderNodeView node={node} value={number} disabled={disabled} onStateChange={onStateChange} />;
    }
    case "radio_group": {
      const key = evaluated.valueKeyByNodeId.get(node.id) ?? node.stateKey;
      const raw = ownValue(evaluated.values, key);
      const selected = typeof raw === "string" ? raw : (node.options[0]?.value ?? "");
      return (
        <View testID={`genui-node-radio_group-${node.id}`} accessibilityRole="radiogroup" className="gap-1">
          <AppText className="font-goat-medium text-xs text-foreground-muted">{node.label}</AppText>
          {node.options.map((option) => {
            const checked = option.value === selected;
            return (
              <Pressable
                key={option.value}
                accessibilityRole="radio"
                accessibilityState={{ checked, disabled }}
                disabled={disabled}
                className="min-h-12 flex-row items-center gap-3 rounded-xl px-2"
                onPress={() => onStateChange(key, option.value)}
              >
                <View className={`size-5 items-center justify-center rounded-full border ${checked ? "border-primary" : "border-border"}`}>
                  {checked ? <View className="size-3 rounded-full bg-primary" /> : null}
                </View>
                <View className="min-w-0 flex-1">
                  <AppText className="font-goat-medium text-sm text-foreground">{option.label}</AppText>
                  {option.description ? <AppText className="text-xs text-foreground-muted">{option.description}</AppText> : null}
                </View>
              </Pressable>
            );
          })}
        </View>
      );
    }
  }
}
