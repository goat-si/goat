import { useRef, useState, type CSSProperties } from "react";
import {
  codexHookCompactSummary,
  codexHookHandlerSummary,
  codexHookHasSourceError,
  codexHookNeedsReview,
  codexHooksPluginGroupHasError,
  groupCodexHooksBySource,
  type CodexHookSourceGroupKey,
} from "@goat2/client";
import type { CodexHookMetadata } from "@goat2/contracts-rs";
import { useCodexHooks } from "../codexHooks/store.ts";
import { HintTooltip } from "../HintTooltip.tsx";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useHostCapability } from "../host/hostCapabilityHook.ts";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { useSettingsMachineScope } from "../settings/settingsScope.tsx";
import { Button, Chevron, ErrorLine, FAINT, INK, LINE, MUTED, Row, Section, Toggle, text } from "./ui.tsx";
import type { ServerProviderEntry } from "./wire.ts";

const GROUP_ORDER: ReadonlyArray<CodexHookSourceGroupKey> = [
  "projects",
  "config",
  "plugins",
  "other",
];

const GROUP_TITLE_KEYS: Readonly<Record<CodexHookSourceGroupKey, WebTranslationKey>> = {
  projects: "codexHooks.group.projects",
  config: "codexHooks.group.config",
  plugins: "codexHooks.group.plugins",
  other: "codexHooks.group.other",
};

const GROUP_SURFACE_STYLE: CSSProperties = {
  borderRadius: "var(--radius-control)",
  border: "1px solid var(--border-subtle, var(--goat2-border, #ECECEC))",
  backgroundColor: "var(--surface-code-well, var(--goat2-surface-muted, #F5F6F8))",
  overflow: "hidden",
};

const QUIET_ACTION_BTN: CSSProperties = {
  all: "unset",
  boxSizing: "border-box",
  display: "inline-flex",
  alignItems: "center",
  gap: 4,
  height: 24,
  paddingInline: 8,
  borderRadius: "var(--radius-mark)",
  cursor: "pointer",
  flexShrink: 0,
  ...text(12, MUTED, 500),
};

const MONO_WRAP_STYLE: CSSProperties = {
  fontFamily: "var(--font-mono, ui-monospace, Menlo, monospace)",
  fontSize: 12,
  lineHeight: "17px",
  color: INK,
  whiteSpace: "pre-wrap",
  overflowWrap: "anywhere",
  wordBreak: "normal",
};

function trustStatusLabelKey(hook: CodexHookMetadata): WebTranslationKey {
  if (hook.isManaged || hook.trustStatus === "managed") return "codexHooks.status.managed";
  if (hook.trustStatus === "modified") return "codexHooks.status.modified";
  if (hook.trustStatus === "untrusted") return "codexHooks.status.untrusted";
  return "codexHooks.status.trusted";
}

export function CodexHooksSection({ e }: { readonly e: ServerProviderEntry }) {
  const tr = useWebT();
  const client = useOptionalHostClient();
  const machineScope = useSettingsMachineScope();
  const codexHooksSupported = useHostCapability(client, "codexHooks");
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(() => new Set());
  const [pluginsExpanded, setPluginsExpanded] = useState(false);
  const [copiedHookId, setCopiedHookId] = useState<string | null>(null);
  const [copyErrorHookId, setCopyErrorHookId] = useState<string | null>(null);
  const copyTimerRef = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const [sectionCleanupRef] = useState(
    () => (node: HTMLDivElement | null) => {
      if (!node) return;
      return () => {
        if (copyTimerRef.current) {
          clearTimeout(copyTimerRef.current);
          copyTimerRef.current = undefined;
        }
      };
    },
  );

  const isCodex = e.driver === "codex";
  const enabled = isCodex && codexHooksSupported === true;
  const remoteMachine =
    machineScope?.scope.kind === "environment" ? machineScope.scope.remoteMachine : null;
  const scope = enabled
    ? {
        instanceId: e.instanceId,
        ...(remoteMachine ? { machine: remoteMachine } : {}),
      }
    : null;

  const hooksState = useCodexHooks(client, scope, enabled);

  if (!isCodex) return null;
  if (codexHooksSupported === false) {
    return (
      <Section title={tr("codexHooks.settings.sectionTitle")}>
        <Row label={tr("codexHooks.settings.sectionTitle")}>
          <span style={text(12, FAINT)}>{tr("codexHooks.settings.unsupported")}</span>
        </Row>
      </Section>
    );
  }
  if (codexHooksSupported !== true) return null;

  const { snapshot, pendingReviewHooks } = hooksState;
  const result = snapshot.result;
  const entries = result?.entries ?? [];
  const busy = snapshot.busyAction !== null;
  const grouped = groupCodexHooksBySource(entries);
  const allWarnings = entries.flatMap((entry) => entry.warnings);
  const allErrors = entries.flatMap((entry) => entry.errors);
  const totalHooks =
    grouped.projects.length +
    grouped.config.length +
    grouped.plugins.length +
    grouped.other.length;
  const pluginGroupHasError = codexHooksPluginGroupHasError(entries);

  const toggleExpand = (hookId: string) => {
    setExpanded((prev) => {
      const next = new Set(prev);
      if (next.has(hookId)) next.delete(hookId);
      else next.add(hookId);
      return next;
    });
  };

  const copyCommand = (hookId: string, fullText: string) => {
    if (typeof navigator === "undefined" || !navigator.clipboard?.writeText) {
      setCopyErrorHookId(hookId);
      return;
    }
    setCopyErrorHookId(null);
    void navigator.clipboard
      .writeText(fullText)
      .then(() => {
        setCopiedHookId(hookId);
        if (copyTimerRef.current) clearTimeout(copyTimerRef.current);
        copyTimerRef.current = setTimeout(() => {
          copyTimerRef.current = undefined;
          setCopiedHookId((curr) => (curr === hookId ? null : curr));
        }, 1500);
      })
      .catch(() => {
        setCopiedHookId(null);
        setCopyErrorHookId(hookId);
      });
  };

  const noticeError =
    result?.status === "conflict"
      ? tr("codexHooks.notice.conflict")
      : result?.status === "overridden"
        ? tr("codexHooks.notice.overridden")
        : snapshot.error;

  const renderHookRow = (hook: CodexHookMetadata, index: number, options: { readonly hideTrustedLabel?: boolean } = {}) => {
    const needsReview = codexHookNeedsReview(hook);
    const hasError = codexHookHasSourceError(hook, entries);
    const isExpanded = expanded.has(hook.hookId);
    const toggleDisabled = busy || hook.isManaged || needsReview;
    const fullHandler = codexHookHandlerSummary(hook);
    const compactSummary = codexHookCompactSummary(hook);
    const showDistinctCompact = compactSummary !== fullHandler;
    const isCopied = copiedHookId === hook.hookId;
    const showStatusMeta = needsReview || hook.isManaged || !options.hideTrustedLabel;

    return (
      <div
        key={hook.hookId}
        data-codex-hook-item={hook.hookId}
        style={{
          borderTop: index === 0 ? undefined : `1px solid ${LINE}`,
          display: "flex",
          flexDirection: "column",
        }}
      >
        <div
          style={{
            display: "flex",
            alignItems: needsReview ? "flex-start" : "center",
            justifyContent: "space-between",
            gap: 10,
            padding: "9px 12px",
          }}
        >
          <div style={{ display: "flex", flexDirection: "column", gap: 3, minWidth: 0, flex: 1 }}>
            <div style={{ display: "flex", alignItems: "center", gap: 6, minWidth: 0 }}>
              <span style={{ ...text(13, INK, 600), flexShrink: 0 }}>{hook.eventName}</span>
              {!needsReview ? (
                <>
                  <span aria-hidden="true" style={{ ...text(12, FAINT), flexShrink: 0 }}>·</span>
                  <HintTooltip label={showDistinctCompact ? fullHandler : undefined}>
                    <span
                      data-codex-hook-compact=""
                      style={{
                        ...text(12, MUTED),
                        fontFamily: "var(--font-mono, ui-monospace, Menlo, monospace)",
                        minWidth: 0,
                        overflow: "hidden",
                        textOverflow: "ellipsis",
                        whiteSpace: "nowrap",
                      }}
                    >
                      {compactSummary}
                    </span>
                  </HintTooltip>
                </>
              ) : showDistinctCompact ? (
                <>
                  <span aria-hidden="true" style={{ ...text(12, FAINT), flexShrink: 0 }}>·</span>
                  <span
                    data-codex-hook-compact=""
                    style={{
                      ...text(12, MUTED),
                      minWidth: 0,
                      overflow: "hidden",
                      textOverflow: "ellipsis",
                      whiteSpace: "nowrap",
                    }}
                  >
                    {compactSummary}
                  </span>
                </>
              ) : null}
              {showStatusMeta ? (
                <span
                  data-codex-hook-status={hook.trustStatus}
                  style={{
                    ...text(12, needsReview ? INK : FAINT, needsReview ? 600 : 500),
                    flexShrink: 0,
                    paddingInline: needsReview ? 6 : 0,
                    paddingBlock: needsReview ? 1 : 0,
                    borderRadius: "var(--radius-mark)",
                    backgroundColor: needsReview
                      ? "var(--surface-row-selected, var(--goat2-surface-subtle, #E0E4EB))"
                      : "transparent",
                  }}
                >
                  {tr(trustStatusLabelKey(hook))}
                </span>
              ) : (
                <span
                  data-codex-hook-status={hook.trustStatus}
                  style={{ position: "absolute", width: 1, height: 1, overflow: "hidden", clipPath: "inset(50%)" }}
                >
                  {tr(trustStatusLabelKey(hook))}
                </span>
              )}
            </div>

            {needsReview || hasError ? (
              <code
                data-codex-hook-command=""
                style={{
                  ...MONO_WRAP_STYLE,
                  color: MUTED,
                }}
              >
                {fullHandler}
              </code>
            ) : null}

            {snapshot.lastDisabledHookId === hook.hookId && !hook.enabled ? (
              <span style={text(12, FAINT)}>
                {tr("codexHooks.settings.appliesNextTurn")}
              </span>
            ) : null}
          </div>

          <div style={{ display: "flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
            {needsReview ? (
              <Button
                primary
                actionId={`trust-hook-${hook.hookId}`}
                disabled={busy}
                onClick={() => void hooksState.trustOne(hook)}
              >
                {tr("codexHooks.settings.trustOne")}
              </Button>
            ) : null}
            <button
              type="button"
              data-provider-action={`details-hook-${hook.hookId}`}
              aria-expanded={isExpanded}
              disabled={busy}
              onClick={() => toggleExpand(hook.hookId)}
              style={{
                ...QUIET_ACTION_BTN,
                opacity: busy ? 0.5 : 1,
                cursor: busy ? "default" : "pointer",
              }}
            >
              {isExpanded ? tr("codexHooks.modal.hideDetails") : tr("codexHooks.modal.details")}
            </button>
            <Toggle
              on={hook.enabled}
              disabled={toggleDisabled}
              label={tr("codexHooks.settings.toggleAria")}
              onChange={(nextOn) => void hooksState.toggleEnabled(hook, nextOn)}
            />
          </div>
        </div>

        {isExpanded ? (
          <div
            data-codex-hook-details={hook.hookId}
            style={{
              padding: "10px 12px",
              borderTop: `1px solid ${LINE}`,
              backgroundColor: "var(--surface-well, var(--goat2-surface, #FFFFFF))",
              display: "flex",
              flexDirection: "column",
              gap: 6,
              ...text(12, MUTED),
            }}
          >
            <div style={{ display: "flex", alignItems: "flex-start", justifyContent: "space-between", gap: 8 }}>
              <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0, flex: 1 }}>
                <span style={text(12, FAINT, 500)}>
                  {hook.handlerType === "mcpTool" ? tr("codexHooks.detail.mcpTool") : tr("codexHooks.detail.command")}
                </span>
                <code data-codex-hook-full-command="" style={MONO_WRAP_STYLE}>
                  {fullHandler}
                </code>
              </div>
              <button
                type="button"
                data-codex-hook-copy={hook.hookId}
                onClick={() => copyCommand(hook.hookId, fullHandler)}
                style={{
                  ...QUIET_ACTION_BTN,
                  border: "1px solid var(--border-subtle, var(--goat2-border-strong, #DADADA))",
                  color: INK,
                }}
              >
                {isCopied ? tr("settings.machines.detailsCopied") : tr("settings.machines.detailsCopy")}
              </button>
            </div>
            {copyErrorHookId === hook.hookId ? (
              <span role="alert" style={text(12, "var(--goat2-danger, #B51D2B)")}>
                {tr("settings.channels.oauth.copyFailed")}
              </span>
            ) : null}
            <div>
              <span style={text(12, FAINT)}>{tr("codexHooks.detail.path")}: </span>
              <span
                style={{
                  fontFamily: "var(--font-mono, ui-monospace, Menlo, monospace)",
                  overflowWrap: "anywhere",
                  wordBreak: "normal",
                }}
              >
                {hook.sourcePath}
              </span>
            </div>
            {hook.matcher ? (
              <div>
                <span style={text(12, FAINT)}>{tr("codexHooks.detail.matcher")}: </span>
                <span style={{ fontFamily: "var(--font-mono, ui-monospace, Menlo, monospace)" }}>{hook.matcher}</span>
              </div>
            ) : null}
            <div>
              <span style={text(12, FAINT)}>{tr("codexHooks.detail.timeout")}: </span>
              <span style={{ fontVariantNumeric: "tabular-nums" }}>
                {tr("codexHooks.detail.timeoutValue", { seconds: String(hook.timeoutSec) })}
                {hook.handlerType === "command" && hook.async ? ` · ${tr("codexHooks.detail.async")}` : ""}
              </span>
            </div>
          </div>
        ) : null}
      </div>
    );
  };

  return (
    <Section title={tr("codexHooks.settings.sectionTitle")}>
      <div ref={sectionCleanupRef} data-codex-hooks-settings="" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
        <Row
          label={tr("codexHooks.settings.sectionTitle")}
          actions={
            <>
              {pendingReviewHooks.length > 0 ? (
                <Button
                  primary
                  actionId="codex-hooks-trust-all"
                  disabled={busy}
                  onClick={() => void hooksState.trustAll(pendingReviewHooks)}
                >
                  {snapshot.busyAction === "trust-all"
                    ? tr("codexHooks.banner.trusting")
                    : tr("codexHooks.settings.trustAll", {
                        count: String(pendingReviewHooks.length),
                      })}
                </Button>
              ) : null}
              <Button
                actionId="codex-hooks-reload"
                disabled={busy}
                onClick={() => void hooksState.reload()}
              >
                {snapshot.busyAction === "reload"
                  ? tr("codexHooks.settings.reloading")
                  : tr("codexHooks.settings.reload")}
              </Button>
            </>
          }
        >
          <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <span style={text(12, FAINT)}>{tr("codexHooks.settings.warning")}</span>
            {result?.bypassHookTrust ? (
              <span style={text(12, MUTED)}>{tr("codexHooks.settings.bypassNote")}</span>
            ) : null}
          </div>
        </Row>

        {snapshot.loadState === "loading" && result === null ? (
          <div style={{ padding: "8px 0", ...text(12, FAINT) }}>
            {tr("codexHooks.settings.loading")}
          </div>
        ) : result?.status === "unsupported" ? (
          <div style={{ padding: "8px 0", ...text(12, FAINT) }}>
            {tr("codexHooks.settings.unsupported")}
          </div>
        ) : totalHooks === 0 && allErrors.length === 0 && snapshot.loadState === "ready" ? (
          <div style={{ padding: "8px 0", ...text(12, FAINT) }}>
            {tr("codexHooks.settings.empty")}
          </div>
        ) : null}

        {GROUP_ORDER.map((groupKey) => {
          const items = grouped[groupKey];
          if (items.length === 0) return null;

          if (groupKey === "plugins") {
            const surfacedItems = items.filter(
              (hook) => codexHookNeedsReview(hook) || codexHookHasSourceError(hook, entries),
            );
            const collapsibleItems = items.filter(
              (hook) => !codexHookNeedsReview(hook) && !codexHookHasSourceError(hook, entries),
            );
            const showCollapsible = pluginsExpanded || pluginGroupHasError;
            const disabledCount = collapsibleItems.filter((hook) => !hook.enabled).length;
            const allTrusted =
              collapsibleItems.length > 0 &&
              collapsibleItems.every((hook) => !hook.isManaged && hook.trustStatus === "trusted");

            return (
              <div
                key={groupKey}
                data-codex-hooks-group={groupKey}
                style={{
                  borderTop: `1px solid ${LINE}`,
                  paddingTop: 10,
                  display: "flex",
                  flexDirection: "column",
                  gap: 8,
                }}
              >
                {surfacedItems.length > 0 ? (
                  <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                    <span style={text(12, FAINT, 600)}>{tr(GROUP_TITLE_KEYS[groupKey])}</span>
                    <div style={GROUP_SURFACE_STYLE}>
                      {surfacedItems.map((hook, idx) => renderHookRow(hook, idx))}
                    </div>
                  </div>
                ) : null}

                {collapsibleItems.length > 0 ? (
                  <div style={GROUP_SURFACE_STYLE}>
                    <div
                      style={{
                        display: "flex",
                        alignItems: "center",
                        justifyContent: "space-between",
                        gap: 10,
                        padding: "9px 12px",
                      }}
                    >
                      <button
                        type="button"
                        data-codex-hooks-plugins-toggle=""
                        aria-expanded={showCollapsible}
                        disabled={pluginGroupHasError}
                        onClick={() => {
                          if (!pluginGroupHasError) setPluginsExpanded((open) => !open);
                        }}
                        style={{
                          all: "unset",
                          boxSizing: "border-box",
                          display: "flex",
                          alignItems: "center",
                          gap: 8,
                          flex: 1,
                          minWidth: 0,
                          cursor: pluginGroupHasError ? "default" : "pointer",
                        }}
                      >
                        {!pluginGroupHasError ? <Chevron open={showCollapsible} /> : null}
                        <span style={{ ...text(13, INK, 600), fontVariantNumeric: "tabular-nums", whiteSpace: "nowrap" }}>
                          {tr("codexHooks.source.pluginsCount", { count: String(collapsibleItems.length) })}
                        </span>
                        {disabledCount > 0 ? (
                          <>
                            <span aria-hidden="true" style={text(12, FAINT)}>·</span>
                            <span style={{ ...text(12, MUTED, 500), fontVariantNumeric: "tabular-nums", whiteSpace: "nowrap" }}>
                              {disabledCount} {tr("providers.state.off")}
                            </span>
                          </>
                        ) : null}
                        {allTrusted ? (
                          <>
                            <span aria-hidden="true" style={text(12, FAINT)}>·</span>
                            <span style={{ ...text(12, FAINT), whiteSpace: "nowrap" }}>
                              {tr("codexHooks.status.trusted")}
                            </span>
                          </>
                        ) : null}
                      </button>
                    </div>

                    {showCollapsible ? (
                      <div data-codex-hooks-plugins-list="" style={{ borderTop: `1px solid ${LINE}` }}>
                        {collapsibleItems.map((hook, idx) =>
                          renderHookRow(hook, idx, { hideTrustedLabel: allTrusted }),
                        )}
                      </div>
                    ) : null}
                  </div>
                ) : null}
              </div>
            );
          }

          return (
            <div
              key={groupKey}
              data-codex-hooks-group={groupKey}
              style={{
                borderTop: `1px solid ${LINE}`,
                paddingTop: 10,
                display: "flex",
                flexDirection: "column",
                gap: 6,
              }}
            >
              <span style={text(12, FAINT, 600)}>{tr(GROUP_TITLE_KEYS[groupKey])}</span>
              <div style={GROUP_SURFACE_STYLE}>
                {items.map((hook, idx) => renderHookRow(hook, idx))}
              </div>
            </div>
          );
        })}

        {allWarnings.length > 0 ? (
          <div style={{ paddingTop: 4, display: "flex", flexDirection: "column", gap: 4 }}>
            <span style={text(12, MUTED, 600)}>
              {tr("codexHooks.settings.warningsTitle", { count: String(allWarnings.length) })}
            </span>
            {allWarnings.map((warning, idx) => (
              <span key={idx} style={text(12, FAINT)}>
                {warning}
              </span>
            ))}
          </div>
        ) : null}

        {allErrors.length > 0 ? (
          <div style={{ paddingTop: 4, display: "flex", flexDirection: "column", gap: 4 }}>
            <span style={text(12, "var(--goat2-danger, #B51D2B)", 600)}>
              {tr("codexHooks.settings.errorsTitle", { count: String(allErrors.length) })}
            </span>
            {allErrors.map((errInfo, idx) => (
              <span key={idx} style={{ ...text(12, MUTED), overflowWrap: "anywhere", wordBreak: "normal" }}>
                {errInfo.path}: {errInfo.message}
              </span>
            ))}
          </div>
        ) : null}

        <ErrorLine error={noticeError} />
      </div>
    </Section>
  );
}
