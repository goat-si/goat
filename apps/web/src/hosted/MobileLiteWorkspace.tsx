// M6 Mobile (<768px) Opt-In Lite Emergency Workspace — Recessed Precision / Layered Neutral (#364 §3, #443).
import { SummaryPreview } from "../CardPreview.tsx";
import { useState, type CSSProperties, type FormEvent } from "react";
import "../auth/recessedOnboarding.css";
import "./mobileLiteThread.css";
import { confirmDialog } from "../surfaces.ts";
import { useWebT } from "../i18n/index.ts";
import {
  CheckIcon,
  ExternalLinkIcon,
  MessageSquareIcon,
  SendIcon,
  ServerIcon,
  ShieldCheckIcon,
} from "../solarEntry.ts";
import { HostedConnectionPill, HostedHostSwitcher } from "./HostedConnectionPill.tsx";
import {
  hostedTimeText,
  buildNativeAppDeepLink,
  decideHostedLiteApproval,
  selectHostedNode,
  sendHostedLiteQuickReply,
  sortHostsOnlineFirst,
  toggleHostedFleetPause,
  type HostedConnectionPath,
  type HostedHostEntry,
  type HostedLiteApproval,
  type HostedLiteThread,
} from "./hostedRuntime.ts";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";

export type MobileLiteTab = "chat" | "approvals" | "fleet";

const FONT = "var(--font-sans)";
const MONO = "var(--font-mono)";
const INK = "var(--onb-fg-primary)";
const MUTED = "var(--onb-fg-muted)";
const BORDER = "var(--onb-border-subtle)";
const INPUT_BORDER = "var(--onb-border-bevel)";
const SURFACE = "var(--onb-well)";
const SURFACE_SUBTLE = "var(--onb-code-well)";
const READY = "var(--signal-success, var(--goat2-status-ready))";
const WARN = "var(--signal-warning, var(--goat2-status-warn))";
const DANGER = "var(--signal-danger, var(--goat2-danger))";

const TOUCH_BTN: CSSProperties = {
  display: "inline-flex",
  alignItems: "center",
  justifyContent: "center",
  gap: 6,
  minHeight: 44,
  minWidth: 44,
  padding: "8px 14px",
  borderRadius: "var(--radius-control)",
  border: `1px solid ${INPUT_BORDER}`,
  backgroundColor: SURFACE,
  color: INK,
  fontFamily: FONT,
  fontSize: 13,
  fontWeight: 500,
  cursor: "pointer",
  boxSizing: "border-box",
};

export function MobileLiteWorkspace({
  path,
  relayHost,
  activeNodeId,
  hosts,
  threads,
  approvals,
  initialTab = "chat",
  onSelectNode,
  onOpenNativeApp,
}: {
  readonly path: HostedConnectionPath;
  readonly relayHost: string;
  readonly activeNodeId: string | null;
  readonly hosts: ReadonlyArray<HostedHostEntry>;
  readonly threads: ReadonlyArray<HostedLiteThread>;
  readonly approvals: ReadonlyArray<HostedLiteApproval>;
  readonly initialTab?: MobileLiteTab;
  readonly onSelectNode?: (nodeId: string) => void;
  readonly onOpenNativeApp?: (href: string) => void;
}) {
  const imeForm = useImeSafeFormProps();
  const tr = useWebT();
  const [tab, setTab] = useState<MobileLiteTab>(initialTab);
  const [selectedThreadId, setSelectedThreadId] = useState<string>(threads[0]?.threadId ?? "");
  const [replyDraft, setReplyDraft] = useState("");
  const deepLink = buildNativeAppDeepLink(activeNodeId, selectedThreadId || null);

  const effectiveThreadId =
    threads.some((t) => t.threadId === selectedThreadId) ? selectedThreadId : (threads[0]?.threadId ?? "");
  const pendingApprovalsCount = approvals.filter((a) => !a.decision).length;
  const sortedHosts = sortHostsOnlineFirst(hosts);

  const handleQuickReply = (event: FormEvent<HTMLFormElement>): void => {
    event.preventDefault();
    if (!effectiveThreadId || !replyDraft.trim()) return;
    sendHostedLiteQuickReply(effectiveThreadId, replyDraft);
    setReplyDraft("");
  };

  const handleFleetToggle = async (host: HostedHostEntry): Promise<void> => {
    if (!host.paused) {
      const ok = await confirmDialog(
        `${tr("hosted.mobileFleetStopConfirmTitle", { host: host.name })} ${tr("hosted.mobileFleetStopConfirmBody", { host: host.name })}`,
        { variant: "destructive" },
      );
      if (!ok) return;
    }
    toggleHostedFleetPause(host.nodeId);
  };

  return (
    <div
      data-hosted-mobile-lite=""
      style={{
        minHeight: "100dvh",
        width: "100%",
        boxSizing: "border-box",
        backgroundColor: SURFACE,
        color: INK,
        display: "flex",
        flexDirection: "column",
        fontFamily: FONT,
      }}
    >
      <header
        data-hosted-mobile-topbar=""
        style={{
          position: "sticky",
          top: 0,
          zIndex: 30,
          minHeight: 56,
          padding: "calc(6px + env(safe-area-inset-top, 0px)) 12px 6px",
          backgroundColor: SURFACE,
          borderBottom: `1px solid ${BORDER}`,
          display: "flex",
          flexWrap: "wrap",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 6,
          boxSizing: "border-box",
        }}
      >
        <div style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: 6, minWidth: 0 }}>
          <HostedHostSwitcher
            hosts={hosts}
            activeNodeId={activeNodeId}
            compact
            popoverAlign="left"
            {...(onSelectNode ? { onSelectNode } : {})}
          />
          <HostedConnectionPill
            path={path}
            relayHost={relayHost}
            activeNodeId={activeNodeId}
            compact
            popoverAlign="left"
            {...(onOpenNativeApp ? { onOpenNativeApp } : {})}
          />
        </div>
        <a
          href={deepLink}
          data-hosted-mobile-open-app=""
          onClick={(e) => {
            if (onOpenNativeApp) {
              e.preventDefault();
              onOpenNativeApp(deepLink);
            }
          }}
          style={{
            display: "inline-flex",
            alignItems: "center",
            justifyContent: "center",
            gap: 4,
            minHeight: 44,
            minWidth: 44,
            padding: "0 12px",
            borderRadius: "calc(var(--radius-control) - 2px)",
            border: `1px solid ${INPUT_BORDER}`,
            backgroundColor: SURFACE_SUBTLE,
            color: INK,
            fontSize: 12,
            fontWeight: 500,
            textDecoration: "none",
            flexShrink: 0,
            boxSizing: "border-box",
          }}
        >
          <ExternalLinkIcon size={12} />
          <span>{tr("hosted.mobileTopbarApp")}</span>
        </a>
      </header>

      <main
        role="tabpanel"
        id={`hosted-mobile-panel-${tab}`}
        aria-labelledby={`hosted-mobile-tab-${tab}`}
        style={{
          flex: 1,
          padding: "14px 14px 20px",
          display: "flex",
          flexDirection: "column",
          gap: 12,
          boxSizing: "border-box",
        }}
      >
        {tab === "chat" ? (
          <div data-hosted-mobile-chat="" style={{ display: "flex", flexDirection: "column", gap: 12, flex: 1 }}>
            <h1 style={{ margin: 0, fontSize: 16, fontWeight: 600, color: INK }}>
              {tr("hosted.mobileTabChat")}
            </h1>
            {threads.length === 0 ? (
              <div
                style={{
                  border: `1px solid ${BORDER}`,
                  borderRadius: "var(--radius-control)",
                  padding: 16,
                  backgroundColor: SURFACE_SUBTLE,
                  fontSize: 13,
                  color: MUTED,
                }}
              >
                {tr("hosted.mobileChatEmpty")}
              </div>
            ) : (
              <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
                {threads.map((thread) => {
                  const isSelected = thread.threadId === effectiveThreadId;
                  return (
                    <div
                      key={thread.threadId}
                      style={{
                        width: "100%",
                        minHeight: 56,
                        padding: "11px 12px",
                        borderRadius: "var(--radius-control)",
                        border: `1px solid ${isSelected ? INK : BORDER}`,
                        backgroundColor: isSelected ? SURFACE_SUBTLE : SURFACE,
                        textAlign: "left",
                        position: "relative",
                        display: "flex",
                        flexDirection: "column",
                        gap: 4,
                        boxSizing: "border-box",
                      }}
                    >
                      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                        <button
                          type="button"
                          className="lite-thread-select"
                          data-hosted-mobile-thread={thread.threadId}
                          aria-pressed={isSelected}
                          onClick={() => setSelectedThreadId(thread.threadId)}
                          style={{ fontSize: 13, fontWeight: 600, color: INK, cursor: "pointer", padding: 0, background: "none", border: 0, textAlign: "left" }}
                        >{thread.title}</button>
                        <span style={{ fontSize: 12, color: MUTED, fontVariantNumeric: "tabular-nums", whiteSpace: "nowrap" }}>
                          {hostedTimeText(thread.updatedLabel, tr)}
                        </span>
                      </div>
                      <div style={{ fontSize: 12, color: MUTED, lineHeight: "17px" }}><SummaryPreview text={thread.preview} /></div>
                      <div style={{ display: "flex", alignItems: "center", gap: 8, fontSize: 12, color: MUTED }}>
                        <span>{thread.hostName}</span>
                        <span
                          style={{
                            display: "inline-flex",
                            alignItems: "center",
                            gap: 5,
                            color: INK,
                            fontWeight: 500,
                          }}
                        >
                          <span
                            aria-hidden="true"
                            style={{
                              width: 6,
                              height: 6,
                              borderRadius: "50%",
                              backgroundColor:
                                thread.status === "needs_you" ? WARN : thread.status === "running" ? READY : MUTED,
                              flexShrink: 0,
                            }}
                          />
                          <span>
                            {thread.status === "needs_you"
                              ? tr("hosted.mobileThreadNeedsYou")
                              : thread.status === "running"
                                ? tr("hosted.mobileThreadRunning")
                                : tr("hosted.mobileThreadIdle")}
                          </span>
                        </span>
                      </div>
                    </div>
                  );
                })}
              </div>
            )}

            <form {...imeForm}
              onSubmit={handleQuickReply}
              data-hosted-mobile-reply-form=""
              style={{
                marginTop: "auto",
                display: "flex",
                gap: 8,
                paddingTop: 8,
                borderTop: `1px solid ${BORDER}`,
              }}
            >
              <input
                type="text"
                value={replyDraft}
                onChange={(e) => setReplyDraft(e.target.value)}
                disabled={!effectiveThreadId}
                aria-label={tr("hosted.mobileQuickReplyLabel")}
                placeholder={tr("hosted.mobileQuickReplyPlaceholder")}
                data-hosted-mobile-reply-input=""
                style={{
                  flex: 1,
                  minHeight: 44,
                  padding: "0 12px",
                  borderRadius: "var(--radius-control)",
                  border: `1px solid ${INPUT_BORDER}`,
                  backgroundColor: SURFACE,
                  color: INK,
                  fontFamily: FONT,
                  fontSize: 16,
                  boxSizing: "border-box",
                }}
              />
              <button
                type="submit"
                disabled={!effectiveThreadId || !replyDraft.trim()}
                data-hosted-mobile-reply-send=""
                style={{
                  ...TOUCH_BTN,
                  border: `1px solid ${INK}`,
                  backgroundColor: INK,
                  color: SURFACE,
                  opacity: !effectiveThreadId || !replyDraft.trim() ? 0.5 : 1,
                }}
              >
                <SendIcon size={14} />
                <span>{tr("hosted.mobileSend")}</span>
              </button>
            </form>
          </div>
        ) : null}

        {tab === "approvals" ? (
          <div data-hosted-mobile-approvals="" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
            <h1 style={{ margin: 0, fontSize: 16, fontWeight: 600, color: INK }}>
              {tr("hosted.mobileTabApprovals")}
            </h1>
            {approvals.length === 0 ? (
              <div
                style={{
                  border: `1px solid ${BORDER}`,
                  borderRadius: "var(--radius-control)",
                  padding: 16,
                  backgroundColor: SURFACE_SUBTLE,
                  fontSize: 13,
                  color: MUTED,
                }}
              >
                {tr("hosted.mobileApprovalsEmpty")}
              </div>
            ) : (
              approvals.map((item) => (
                <article
                  key={item.approvalId}
                  data-hosted-mobile-approval={item.approvalId}
                  style={{
                    border: `1px solid ${BORDER}`,
                    borderRadius: "var(--radius-control)",
                    padding: 14,
                    backgroundColor: SURFACE,
                    display: "flex",
                    flexDirection: "column",
                    gap: 10,
                  }}
                >
                  <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, flexWrap: "wrap" }}>
                    <code
                      style={{
                        fontFamily: MONO,
                        fontSize: 12,
                        padding: "2px 7px",
                        borderRadius: "var(--radius-mark)",
                        border: `1px solid ${BORDER}`,
                        backgroundColor: SURFACE_SUBTLE,
                        color: INK,
                      }}
                    >
                      {item.toolName}
                    </code>
                    <span style={{ fontSize: 12, color: MUTED }}>{item.hostName}</span>
                  </div>
                  <div style={{ fontSize: 13, fontWeight: 600, color: INK }}>{item.threadTitle}</div>
                  <div style={{ fontSize: 12, lineHeight: "18px", color: MUTED }}>{item.summary}</div>

                  {item.decision ? (
                    <div
                      data-hosted-mobile-approval-status={item.decision}
                      style={{
                        display: "inline-flex",
                        alignItems: "center",
                        gap: 6,
                        fontSize: 12,
                        fontWeight: 500,
                        color: INK,
                      }}
                    >
                      <span
                        aria-hidden="true"
                        style={{
                          width: 6,
                          height: 6,
                          borderRadius: "50%",
                          backgroundColor: item.decision === "allowed" ? READY : DANGER,
                          flexShrink: 0,
                        }}
                      />
                      <CheckIcon size={13} style={{ color: MUTED }} />
                      <span>
                        {item.decision === "allowed"
                          ? tr("hosted.mobileApprovalAllowed")
                          : tr("hosted.mobileApprovalDenied")}
                      </span>
                    </div>
                  ) : (
                    <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 8 }}>
                      <button
                        type="button"
                        data-hosted-mobile-approve={item.approvalId}
                        onClick={() => decideHostedLiteApproval(item.approvalId, "allowed")}
                        style={{
                          ...TOUCH_BTN,
                          border: `1px solid ${INK}`,
                          backgroundColor: INK,
                          color: SURFACE,
                        }}
                      >
                        {tr("hosted.mobileApproveAction")}
                      </button>
                      <button
                        type="button"
                        data-hosted-mobile-deny={item.approvalId}
                        onClick={() => decideHostedLiteApproval(item.approvalId, "denied")}
                        style={TOUCH_BTN}
                      >
                        {tr("hosted.mobileDenyAction")}
                      </button>
                    </div>
                  )}
                </article>
              ))
            )}
          </div>
        ) : null}

        {tab === "fleet" ? (
          <div data-hosted-mobile-fleet="" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
            <h1 style={{ margin: 0, fontSize: 16, fontWeight: 600, color: INK }}>
              {tr("hosted.mobileTabFleet")}
            </h1>
            {sortedHosts.length === 0 ? (
              <div
                style={{
                  border: `1px solid ${BORDER}`,
                  borderRadius: "var(--radius-control)",
                  padding: 16,
                  backgroundColor: SURFACE_SUBTLE,
                  fontSize: 13,
                  color: MUTED,
                }}
              >
                {tr("hosted.noKnownHosts")}
              </div>
            ) : (
              sortedHosts.map((host) => (
                <article
                  key={host.nodeId}
                  data-hosted-mobile-host={host.nodeId}
                  style={{
                    border: `1px solid ${BORDER}`,
                    borderRadius: "var(--radius-control)",
                    padding: 14,
                    backgroundColor: SURFACE,
                    display: "flex",
                    flexDirection: "column",
                    gap: 10,
                  }}
                >
                  <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                    <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
                      <span style={{ fontSize: 14, fontWeight: 600, color: INK }}>{host.name}</span>
                      <span style={{ fontSize: 12, color: MUTED }}>{host.os}</span>
                    </div>
                    <span
                      style={{
                        display: "inline-flex",
                        alignItems: "center",
                        gap: 6,
                        fontSize: 12,
                        color: MUTED,
                        fontVariantNumeric: "tabular-nums",
                      }}
                    >
                      <span
                        aria-hidden="true"
                        style={{
                          width: 7,
                          height: 7,
                          borderRadius: "50%",
                          backgroundColor: host.paused ? WARN : host.online ? READY : MUTED,
                        }}
                      />
                      <span>
                        {host.paused
                          ? tr("hosted.mobileFleetPaused")
                          : host.online
                            ? tr("hosted.hostOnline")
                            : tr("hosted.hostAsleepAgo", { time: hostedTimeText(host.lastSeenLabel, tr) })}
                      </span>
                    </span>
                  </div>

                  <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                    <span style={{ fontSize: 12, color: MUTED, fontVariantNumeric: "tabular-nums" }}>
                      {tr("hosted.mobileFleetThreadsCount", { count: String(host.runningThreads) })}
                    </span>
                    <div style={{ display: "flex", gap: 8 }}>
                      {host.online && host.nodeId !== activeNodeId ? (
                        <button
                          type="button"
                          data-hosted-mobile-host-select={host.nodeId}
                          onClick={() => (onSelectNode ? onSelectNode(host.nodeId) : selectHostedNode(host.nodeId))}
                          style={TOUCH_BTN}
                        >
                          {tr("hosted.mobileFleetUseHost")}
                        </button>
                      ) : null}
                      {host.online ? (
                        <button
                          type="button"
                          data-hosted-mobile-host-toggle={host.nodeId}
                          onClick={() => {
                            void handleFleetToggle(host);
                          }}
                          style={TOUCH_BTN}
                        >
                          {host.paused ? tr("hosted.mobileFleetResumeAction") : tr("hosted.mobileFleetStopAction")}
                        </button>
                      ) : null}
                    </div>
                  </div>
                </article>
              ))
            )}
          </div>
        ) : null}
      </main>

      <nav
        role="tablist"
        aria-label={tr("hosted.mobileNavLabel")}
        data-hosted-mobile-bottom-nav=""
        style={{
          position: "sticky",
          bottom: 0,
          zIndex: 30,
          backgroundColor: SURFACE,
          borderTop: `1px solid ${BORDER}`,
          padding: "6px 8px calc(6px + env(safe-area-inset-bottom, 0px))",
          display: "grid",
          gridTemplateColumns: "repeat(3, 1fr)",
          gap: 6,
          boxSizing: "border-box",
        }}
      >
        {(
          [
            { id: "chat", label: tr("hosted.mobileTabChat"), icon: <MessageSquareIcon size={16} />, badge: 0 },
            {
              id: "approvals",
              label: tr("hosted.mobileTabApprovals"),
              icon: <ShieldCheckIcon size={16} />,
              badge: pendingApprovalsCount,
            },
            { id: "fleet", label: tr("hosted.mobileTabFleet"), icon: <ServerIcon size={16} />, badge: 0 },
          ] as const
        ).map((item) => {
          const active = tab === item.id;
          return (
            <button
              key={item.id}
              id={`hosted-mobile-tab-${item.id}`}
              type="button"
              role="tab"
              aria-selected={active}
              aria-controls={`hosted-mobile-panel-${item.id}`}
              data-hosted-mobile-tab={item.id}
              onClick={() => setTab(item.id)}
              style={{
                display: "flex",
                flexDirection: "column",
                alignItems: "center",
                justifyContent: "center",
                gap: 3,
                minHeight: 48,
                padding: "4px 6px",
                borderRadius: "var(--radius-control)",
                border: `1px solid ${active ? INPUT_BORDER : "transparent"}`,
                backgroundColor: active ? SURFACE_SUBTLE : "transparent",
                color: active ? INK : MUTED,
                fontFamily: FONT,
                fontSize: 12,
                fontWeight: active ? 600 : 500,
                cursor: "pointer",
              }}
            >
              <span style={{ display: "inline-flex", alignItems: "center", gap: 4 }}>
                {item.icon}
                {item.badge > 0 ? (
                  <span
                    data-hosted-mobile-approvals-badge=""
                    style={{
                      minWidth: 18,
                      height: 18,
                      padding: "0 5px",
                      borderRadius: 999,
                      backgroundColor: INK,
                      color: SURFACE,
                      fontSize: 12,
                      fontWeight: 600,
                      fontVariantNumeric: "tabular-nums",
                      display: "inline-flex",
                      alignItems: "center",
                      justifyContent: "center",
                    }}
                  >
                    {item.badge}
                  </span>
                ) : null}
              </span>
              <span>{item.label}</span>
            </button>
          );
        })}
      </nav>
    </div>
  );
}
