import { useState } from "react";
import {
  codexHookHandlerSummary,
  codexHookNeedsReview,
  groupCodexHooksBySource,
  type CodexHookSourceGroupKey,
} from "@goat2/client";
import type { CodexHookMetadata } from "@goat2/contracts-rs";
import { useCodexHooks } from "../codexHooks/store.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useHostCapability } from "../host/hostCapabilityHook.ts";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { useSettingsMachineScope } from "../settings/settingsScope.tsx";
import { Button, ErrorLine, FAINT, INK, LINE, MUTED, Row, Section, Toggle, text } from "./ui.tsx";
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
  const busy = snapshot.busyAction !== null;
  const grouped = groupCodexHooksBySource(result?.entries ?? []);
  const allWarnings = (result?.entries ?? []).flatMap((entry) => entry.warnings);
  const allErrors = (result?.entries ?? []).flatMap((entry) => entry.errors);
  const totalHooks =
    grouped.projects.length +
    grouped.config.length +
    grouped.plugins.length +
    grouped.other.length;

  const toggleExpand = (hookId: string) => {
    setExpanded((prev) => {
      const next = new Set(prev);
      if (next.has(hookId)) next.delete(hookId);
      else next.add(hookId);
      return next;
    });
  };

  const noticeError =
    result?.status === "conflict"
      ? tr("codexHooks.notice.conflict")
      : result?.status === "overridden"
        ? tr("codexHooks.notice.overridden")
        : snapshot.error;

  return (
    <Section title={tr("codexHooks.settings.sectionTitle")}>
      <div data-codex-hooks-settings="">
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
          <div style={{ padding: "10px 0", ...text(12, FAINT) }}>
            {tr("codexHooks.settings.loading")}
          </div>
        ) : result?.status === "unsupported" ? (
          <div style={{ padding: "10px 0", ...text(12, FAINT) }}>
            {tr("codexHooks.settings.unsupported")}
          </div>
        ) : totalHooks === 0 && snapshot.loadState === "ready" ? (
          <div style={{ padding: "10px 0", ...text(12, FAINT) }}>
            {tr("codexHooks.settings.empty")}
          </div>
        ) : null}

        {GROUP_ORDER.map((groupKey) => {
          const items = grouped[groupKey];
          if (items.length === 0) return null;
          return (
            <div
              key={groupKey}
              data-codex-hooks-group={groupKey}
              style={{
                borderTop: `1px solid ${LINE}`,
                paddingTop: 10,
                paddingBottom: 6,
                display: "flex",
                flexDirection: "column",
                gap: 8,
              }}
            >
              <span style={text(12, FAINT, 500)}>{tr(GROUP_TITLE_KEYS[groupKey])}</span>
              {items.map((hook) => {
                const needsReview = codexHookNeedsReview(hook);
                const isExpanded = expanded.has(hook.hookId);
                const toggleDisabled = busy || hook.isManaged || needsReview;
                return (
                  <div
                    key={hook.hookId}
                    data-codex-hook-item={hook.hookId}
                    style={{
                      display: "flex",
                      flexDirection: "column",
                      gap: 6,
                      padding: "10px 12px",
                      borderRadius: 10,
                      border: "1px solid var(--goat2-border-strong, #DFDFDF)",
                      backgroundColor: "var(--goat2-surface-muted, #F7F7F7)",
                    }}
                  >
                    <div
                      style={{
                        display: "flex",
                        alignItems: "center",
                        justifyContent: "space-between",
                        gap: 10,
                      }}
                    >
                      <div style={{ display: "flex", flexDirection: "column", gap: 3, minWidth: 0, flex: 1 }}>
                        <div style={{ display: "flex", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
                          <span style={text(13, INK, 500)}>{hook.eventName}</span>
                          <span
                            data-codex-hook-status={hook.trustStatus}
                            style={{
                              ...text(11, needsReview ? INK : MUTED, 500),
                              padding: "1px 6px",
                              borderRadius: 99,
                              border: "1px solid var(--goat2-border-strong, #DFDFDF)",
                            }}
                          >
                            {tr(trustStatusLabelKey(hook))}
                          </span>
                        </div>
                        <code
                          style={{
                            fontFamily: "ui-monospace, Menlo, monospace",
                            fontSize: 12,
                            color: MUTED,
                            wordBreak: "break-all",
                          }}
                        >
                          {codexHookHandlerSummary(hook)}
                        </code>
                        {snapshot.lastDisabledHookId === hook.hookId && !hook.enabled ? (
                          <span style={text(11, FAINT)}>
                            {tr("codexHooks.settings.appliesNextTurn")}
                          </span>
                        ) : null}
                      </div>
                      <div style={{ display: "flex", alignItems: "center", gap: 8, flexShrink: 0 }}>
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
                        <Button
                          actionId={`details-hook-${hook.hookId}`}
                          disabled={busy}
                          onClick={() => toggleExpand(hook.hookId)}
                        >
                          {isExpanded ? tr("codexHooks.modal.hideDetails") : tr("codexHooks.modal.details")}
                        </Button>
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
                        style={{
                          paddingTop: 6,
                          borderTop: `1px solid ${LINE}`,
                          display: "flex",
                          flexDirection: "column",
                          gap: 3,
                          ...text(12, MUTED),
                        }}
                      >
                        <div>
                          <span style={text(12, FAINT)}>{tr("codexHooks.detail.path")}: </span>
                          <span style={{ fontFamily: "ui-monospace, Menlo, monospace", wordBreak: "break-all" }}>
                            {hook.sourcePath}
                          </span>
                        </div>
                        {hook.matcher ? (
                          <div>
                            <span style={text(12, FAINT)}>{tr("codexHooks.detail.matcher")}: </span>
                            <span style={{ fontFamily: "ui-monospace, Menlo, monospace" }}>{hook.matcher}</span>
                          </div>
                        ) : null}
                        <div>
                          <span style={text(12, FAINT)}>{tr("codexHooks.detail.timeout")}: </span>
                          <span>
                            {tr("codexHooks.detail.timeoutValue", { seconds: String(hook.timeoutSec) })}
                            {hook.handlerType === "command" && hook.async ? ` · ${tr("codexHooks.detail.async")}` : ""}
                          </span>
                        </div>
                      </div>
                    ) : null}
                  </div>
                );
              })}
            </div>
          );
        })}

        {allWarnings.length > 0 ? (
          <div style={{ paddingTop: 8, display: "flex", flexDirection: "column", gap: 4 }}>
            <span style={text(12, MUTED, 500)}>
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
          <div style={{ paddingTop: 8, display: "flex", flexDirection: "column", gap: 4 }}>
            <span style={text(12, MUTED, 500)}>
              {tr("codexHooks.settings.errorsTitle", { count: String(allErrors.length) })}
            </span>
            {allErrors.map((errInfo, idx) => (
              <span key={idx} style={text(12, FAINT)}>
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
