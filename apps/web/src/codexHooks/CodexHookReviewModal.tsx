import { useState, type KeyboardEvent } from "react";
import { createPortal } from "react-dom";
import {
  codexHookHandlerSummary,
  codexHookSourceGroup,
  type CodexHookSourceGroupKey,
} from "@goat2/client";
import type { CodexHookMetadata, CodexHooksStatus } from "@goat2/contracts-rs";
import { Button } from "../components/ui/button";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { v1PortalRoot } from "../popup/base-ui/portalRoot.ts";

export interface CodexHookReviewModalProps {
  readonly open: boolean;
  readonly hooks: ReadonlyArray<CodexHookMetadata>;
  readonly status: CodexHooksStatus | null;
  readonly busyAction: string | null;
  readonly error: string | null;
  readonly onTrustAll: (hooks: ReadonlyArray<CodexHookMetadata>) => Promise<void>;
  readonly onTrustSelected: (selectedIds: ReadonlySet<string>) => Promise<void>;
  readonly onClose: () => void;
  readonly onOpenSettings?: (() => void) | undefined;
}

const SOURCE_LABEL_KEYS: Readonly<Record<CodexHookSourceGroupKey, WebTranslationKey>> = {
  projects: "codexHooks.source.projects",
  config: "codexHooks.source.config",
  plugins: "codexHooks.source.plugins",
  other: "codexHooks.source.other",
};

function handlerTypeLabelKey(handlerType: CodexHookMetadata["handlerType"]): WebTranslationKey {
  switch (handlerType) {
    case "command":
      return "codexHooks.handler.command";
    case "mcpTool":
      return "codexHooks.handler.mcpTool";
    case "prompt":
      return "codexHooks.handler.prompt";
    case "agent":
      return "codexHooks.handler.agent";
  }
}

export function CodexHookReviewModal(props: CodexHookReviewModalProps) {
  const t = useWebT();
  const [deselected, setDeselected] = useState<ReadonlySet<string>>(() => new Set());
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(() => new Set());

  if (!props.open) return null;

  const busy = props.busyAction !== null;
  const hooks = props.hooks;
  const selectedIds = new Set<string>();
  for (const hook of hooks) {
    if (!deselected.has(hook.hookId)) selectedIds.add(hook.hookId);
  }
  const selectedCount = selectedIds.size;
  const allSelected = hooks.length > 0 && selectedCount === hooks.length;

  const toggleAll = () => {
    if (allSelected) {
      setDeselected(new Set(hooks.map((h) => h.hookId)));
    } else {
      setDeselected(new Set());
    }
  };

  const toggleOne = (hookId: string) => {
    setDeselected((prev) => {
      const next = new Set(prev);
      if (next.has(hookId)) next.delete(hookId);
      else next.add(hookId);
      return next;
    });
  };

  const toggleDetails = (hookId: string) => {
    setExpanded((prev) => {
      const next = new Set(prev);
      if (next.has(hookId)) next.delete(hookId);
      else next.add(hookId);
      return next;
    });
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key === "Escape" && !busy) {
      event.stopPropagation();
      props.onClose();
    }
  };

  const noticeText =
    props.status === "conflict"
      ? t("codexHooks.notice.conflict")
      : props.status === "overridden"
        ? t("codexHooks.notice.overridden")
        : props.error;

  const dialog = (
    <div
      data-codex-hook-review-modal=""
      role="dialog"
      aria-modal="true"
      aria-labelledby="codex-hook-review-title"
      tabIndex={-1}
      onKeyDown={handleKeyDown}
      style={{
        position: "fixed",
        inset: 0,
        zIndex: 1000,
        display: "flex",
        alignItems: "center",
        justifyContent: "center",
        padding: 16,
        backgroundColor: "rgba(0, 0, 0, 0.52)",
        backdropFilter: "blur(2px)",
      }}
      onClick={(ev) => {
        if (ev.target === ev.currentTarget && !busy) props.onClose();
      }}
    >
      <div
        style={{
          width: "100%",
          maxWidth: 620,
          maxHeight: "82vh",
          display: "flex",
          flexDirection: "column",
          borderRadius: 14,
          backgroundColor: "var(--goat2-surface, #FFFFFF)",
          color: "var(--goat2-ink, #0D0D0D)",
          border: "1px solid var(--goat2-border-strong, #DFDFDF)",
          boxShadow: "0 20px 56px rgba(0, 0, 0, 0.36)",
          overflow: "hidden",
        }}
      >
        <div
          style={{
            padding: "18px 20px 14px",
            borderBottom: "1px solid var(--goat2-line, #F0F0F0)",
            display: "flex",
            alignItems: "flex-start",
            justifyContent: "space-between",
            gap: 12,
          }}
        >
          <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <h2
              id="codex-hook-review-title"
              style={{ margin: 0, fontSize: 16, fontWeight: 600, lineHeight: "22px" }}
            >
              {t("codexHooks.modal.title")}
            </h2>
            <p
              style={{
                margin: 0,
                fontSize: 13,
                lineHeight: "18px",
                color: "var(--goat2-muted, #5D5D5D)",
              }}
            >
              {t("codexHooks.modal.subtitle")}
            </p>
          </div>
          <Button
            size="xs"
            variant="ghost"
            disabled={busy}
            aria-label={t("codexHooks.modal.close")}
            onClick={props.onClose}
          >
            ×
          </Button>
        </div>

        {noticeText ? (
          <div
            role="alert"
            data-codex-hook-modal-alert=""
            style={{
              margin: "12px 20px 0",
              padding: "10px 12px",
              borderRadius: 8,
              fontSize: 12,
              lineHeight: "17px",
              backgroundColor: "var(--goat2-surface-muted, #F5F5F5)",
              border: "1px solid var(--goat2-border-strong, #DFDFDF)",
              color: "var(--goat2-danger, #D83A3A)",
            }}
          >
            {noticeText}
          </div>
        ) : null}

        {hooks.length > 1 ? (
          <div
            style={{
              padding: "10px 20px",
              borderBottom: "1px solid var(--goat2-line, #F0F0F0)",
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
            }}
          >
            <label
              style={{
                display: "inline-flex",
                alignItems: "center",
                gap: 8,
                fontSize: 12,
                fontWeight: 500,
                color: "var(--goat2-muted, #5D5D5D)",
                cursor: busy ? "default" : "pointer",
              }}
            >
              <input
                type="checkbox"
                checked={allSelected}
                disabled={busy}
                onChange={toggleAll}
                style={{ accentColor: "var(--goat2-ink, #0D0D0D)" }}
              />
              {t("codexHooks.modal.selectAll", { count: String(hooks.length) })}
            </label>
          </div>
        ) : null}

        <div
          style={{
            flex: 1,
            overflowY: "auto",
            padding: "12px 20px",
            display: "flex",
            flexDirection: "column",
            gap: 10,
          }}
        >
          {hooks.map((hook) => {
            const isSelected = selectedIds.has(hook.hookId);
            const isExpanded = expanded.has(hook.hookId);
            const sourceGroup = codexHookSourceGroup(hook.source);
            const badgeKey: WebTranslationKey =
              hook.trustStatus === "modified"
                ? "codexHooks.status.modified"
                : "codexHooks.status.untrusted";
            return (
              <div
                key={hook.hookId}
                data-codex-hook-review-row={hook.hookId}
                style={{
                  borderRadius: 10,
                  border: "1px solid var(--goat2-border-strong, #DFDFDF)",
                  backgroundColor: "var(--goat2-surface-muted, #F7F7F7)",
                  padding: "12px 14px",
                  display: "flex",
                  flexDirection: "column",
                  gap: 8,
                }}
              >
                <div
                  style={{
                    display: "flex",
                    alignItems: "flex-start",
                    justifyContent: "space-between",
                    gap: 10,
                  }}
                >
                  <label
                    style={{
                      display: "flex",
                      alignItems: "flex-start",
                      gap: 10,
                      flex: 1,
                      minWidth: 0,
                      cursor: busy ? "default" : "pointer",
                    }}
                  >
                    <input
                      type="checkbox"
                      checked={isSelected}
                      disabled={busy}
                      onChange={() => toggleOne(hook.hookId)}
                      style={{ marginTop: 3, accentColor: "var(--goat2-ink, #0D0D0D)" }}
                    />
                    <div style={{ display: "flex", flexDirection: "column", gap: 4, minWidth: 0 }}>
                      <div style={{ display: "flex", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
                        <span style={{ fontSize: 13, fontWeight: 600 }}>{hook.eventName}</span>
                        <span
                          style={{
                            fontSize: 11,
                            fontWeight: 500,
                            padding: "1px 6px",
                            borderRadius: 99,
                            border: "1px solid var(--goat2-border-strong, #DFDFDF)",
                            color: "var(--goat2-ink, #0D0D0D)",
                          }}
                        >
                          {t(badgeKey)}
                        </span>
                        <span
                          style={{
                            fontSize: 11,
                            color: "var(--goat2-faint, #8F8F8F)",
                          }}
                        >
                          {t(SOURCE_LABEL_KEYS[sourceGroup])}
                        </span>
                      </div>
                      <code
                        style={{
                          fontFamily: "ui-monospace, Menlo, monospace",
                          fontSize: 12,
                          lineHeight: "17px",
                          color: "var(--goat2-muted, #5D5D5D)",
                          wordBreak: "break-all",
                        }}
                      >
                        {codexHookHandlerSummary(hook)}
                      </code>
                    </div>
                  </label>
                  <Button
                    size="xs"
                    variant="ghost"
                    disabled={busy}
                    onClick={() => toggleDetails(hook.hookId)}
                  >
                    {isExpanded ? t("codexHooks.modal.hideDetails") : t("codexHooks.modal.details")}
                  </Button>
                </div>

                {isExpanded ? (
                  <dl
                    style={{
                      margin: "2px 0 0 24px",
                      paddingTop: 8,
                      borderTop: "1px solid var(--goat2-line, #E6E6E6)",
                      display: "grid",
                      gridTemplateColumns: "110px 1fr",
                      gap: "4px 10px",
                      fontSize: 12,
                      lineHeight: "17px",
                    }}
                  >
                    <dt style={{ color: "var(--goat2-faint, #8F8F8F)" }}>{t("codexHooks.detail.event")}</dt>
                    <dd style={{ margin: 0 }}>{hook.eventName}</dd>
                    <dt style={{ color: "var(--goat2-faint, #8F8F8F)" }}>{t("codexHooks.detail.handlerType")}</dt>
                    <dd style={{ margin: 0 }}>{t(handlerTypeLabelKey(hook.handlerType))}</dd>
                    {hook.handlerType === "command" ? (
                      <>
                        <dt style={{ color: "var(--goat2-faint, #8F8F8F)" }}>{t("codexHooks.detail.command")}</dt>
                        <dd style={{ margin: 0, fontFamily: "ui-monospace, Menlo, monospace", wordBreak: "break-all" }}>
                          {hook.command}
                        </dd>
                      </>
                    ) : hook.handlerType === "mcpTool" ? (
                      <>
                        <dt style={{ color: "var(--goat2-faint, #8F8F8F)" }}>{t("codexHooks.detail.mcpTool")}</dt>
                        <dd style={{ margin: 0, fontFamily: "ui-monospace, Menlo, monospace" }}>
                          {hook.server}.{hook.tool}
                        </dd>
                      </>
                    ) : null}
                    {hook.matcher ? (
                      <>
                        <dt style={{ color: "var(--goat2-faint, #8F8F8F)" }}>{t("codexHooks.detail.matcher")}</dt>
                        <dd style={{ margin: 0, fontFamily: "ui-monospace, Menlo, monospace" }}>{hook.matcher}</dd>
                      </>
                    ) : null}
                    <dt style={{ color: "var(--goat2-faint, #8F8F8F)" }}>{t("codexHooks.detail.timeout")}</dt>
                    <dd style={{ margin: 0 }}>
                      {t("codexHooks.detail.timeoutValue", { seconds: String(hook.timeoutSec) })}
                      {hook.handlerType === "command" && hook.async ? ` · ${t("codexHooks.detail.async")}` : ""}
                    </dd>
                    <dt style={{ color: "var(--goat2-faint, #8F8F8F)" }}>{t("codexHooks.detail.path")}</dt>
                    <dd style={{ margin: 0, fontFamily: "ui-monospace, Menlo, monospace", wordBreak: "break-all" }}>
                      {hook.sourcePath}
                    </dd>
                    {hook.statusMessage ? (
                      <>
                        <dt style={{ color: "var(--goat2-faint, #8F8F8F)" }}>{t("codexHooks.detail.statusMessage")}</dt>
                        <dd style={{ margin: 0 }}>{hook.statusMessage}</dd>
                      </>
                    ) : null}
                  </dl>
                ) : null}
              </div>
            );
          })}
        </div>

        <div
          style={{
            padding: "12px 20px",
            borderTop: "1px solid var(--goat2-line, #F0F0F0)",
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 8,
            flexWrap: "wrap",
          }}
        >
          <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
            <Button size="sm" variant="ghost" disabled={busy} onClick={props.onClose}>
              {t("codexHooks.modal.notNow")}
            </Button>
            {props.onOpenSettings ? (
              <Button size="sm" variant="ghost" disabled={busy} onClick={props.onOpenSettings}>
                {t("codexHooks.modal.openSettings")}
              </Button>
            ) : null}
          </div>
          <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
            {selectedCount > 0 && selectedCount < hooks.length ? (
              <Button
                size="sm"
                variant="outline"
                disabled={busy}
                data-codex-hooks-allow-selected=""
                onClick={() => void props.onTrustSelected(selectedIds)}
              >
                {t("codexHooks.modal.allowSelected", { count: String(selectedCount) })}
              </Button>
            ) : null}
            <Button
              size="sm"
              variant="default"
              disabled={busy || hooks.length === 0}
              data-codex-hooks-allow-all=""
              onClick={() => void props.onTrustAll(hooks)}
            >
              {busy
                ? t("codexHooks.banner.trusting")
                : t("codexHooks.modal.allowAll", { count: String(hooks.length) })}
            </Button>
          </div>
        </div>
      </div>
    </div>
  );

  return typeof document !== "undefined" ? createPortal(dialog, v1PortalRoot()) : dialog;
}

export default CodexHookReviewModal;
