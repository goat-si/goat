// Settings > Security & System > Agent approvals: what agents may do now without asking again, and what was decided on
// each machine.
//
// AgentApprovalsSection is the view. AgentApprovalsMain feeds it: the requests that wait for the person (the inbox), both
// kinds of "always allow" a person can give a connected app's request, for one target or for one bot
// (GET /api/connectors/snapshot, revoked over the same routes as in the Connectors Hub), and the task leases and receipts
// of this machine (controlApprovalsStore.ts), with Revoke and Undo.
import type { ApprovalDisplayField, ApprovalRiskClass, ControlLeaseView, ControlReceiptStatus, ControlReceiptView } from "@goat2/contracts-rs";
import { useState, useSyncExternalStore, type ReactNode } from "react";
import { localizeDurationText } from "../durationText.ts";
import { useWebLocale, useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { useInboxSummary } from "../inbox/inboxSummary.ts";
import { secondTick } from "../lib/clock.ts";
import {
  refreshConnectors,
  revokeBotReadOnlyAllow,
  revokeStandingGrant,
  useConnectorsSnapshot,
  type ConnectorMutationOutcome,
} from "../settings/connectors/connectorsStore.ts";
import { CARD_STYLE, CardHeader, DANGER_TEXT, FactRow, MONO_TEXT, StatusPill, type PillTone } from "../settings/projects/styles.tsx";
import { SettingsPageShell, SettingsSkeleton } from "../settings/SettingsPageShell.tsx";
import { uiDateTimeFormat } from "../uiDateTime.ts";
import "./agentApprovals.css";
import { refreshControlApprovals, revokeControlLease, undoControlRun, useControlApprovals } from "./controlApprovalsStore.ts";
import { INK, MUTED, text } from "./ui.tsx";

/** An action of a connected app that no longer asks. It has no end. */
export interface StandingPermissionView {
  readonly grantId: string;
  readonly app: string;
  readonly account: string;
  readonly action: string;
  /** Whom or what the action is allowed for, when it is not every target. */
  readonly target?: string;
  /** The one bot that may do it, when it is not every agent. */
  readonly bot?: string;
  readonly createdAtMs?: number;
}

/** Resolves only when the machine confirmed the change, and rejects otherwise. The row then says that it failed. */
type RowAction = (id: string) => void | Promise<unknown>;

export interface AgentApprovalsSectionProps {
  readonly activeLeases?: ReadonlyArray<ControlLeaseView>;
  readonly receipts?: ReadonlyArray<ControlReceiptView>;
  readonly onRevokeLease?: RowAction;
  readonly onUndoReceipt?: RowAction;
  readonly standing?: ReadonlyArray<StandingPermissionView>;
  readonly onRevokeStanding?: RowAction;
  /** Why the standing permissions have no Revoke button here. */
  readonly standingNote?: string;
  /** Says that task approvals and receipts are not listed here. */
  readonly tasksNote?: string;
  /** "ready" unless something on the page is still being read or could not be read. */
  readonly status?: "loading" | "ready" | "error";
  readonly onRetry?: () => void;
  /** Requests that wait for the person's answer. */
  readonly waitingCount?: number;
  readonly onOpenInbox?: () => void;
}

const RISK: Readonly<Record<ApprovalRiskClass, { readonly key: WebTranslationKey; readonly tone: PillTone }>> = {
  R1: { key: "settings.agentApprovals.risk.r1", tone: "muted" },
  R2: { key: "settings.agentApprovals.risk.r2", tone: "muted" },
  R3: { key: "settings.agentApprovals.risk.r3", tone: "warn" },
  R4: { key: "settings.agentApprovals.risk.r4", tone: "danger" },
};

const OUTCOME: Readonly<Record<ControlReceiptStatus, { readonly key: WebTranslationKey; readonly tone: PillTone }>> = {
  accepted: { key: "settings.agentApprovals.status.accepted", tone: "muted" },
  partial: { key: "settings.agentApprovals.status.partial", tone: "warn" },
  rejected: { key: "settings.agentApprovals.status.rejected", tone: "danger" },
  unknown_outcome: { key: "settings.agentApprovals.status.unknown", tone: "warn" },
};

const RECEIPTS_SHOWN = 5;

/**
 * Runs a row's action once at a time and remembers which rows it failed for. With `untilGone` a row that succeeded stays
 * pending until the list changes, so a slow refresh never offers the same action twice. Only for ids that never return.
 */
function useRowAction(run: RowAction | undefined, untilGone: boolean) {
  const [rows, setRows] = useState<Readonly<Record<string, "pending" | "failed">>>({});
  const settle = (id: string, state: "pending" | "failed" | null) =>
    setRows((current) =>
      state === null
        ? Object.fromEntries(Object.entries(current).filter(([row]) => row !== id))
        : { ...current, [id]: state },
    );
  const start = (id: string) => {
    if (!run || rows[id] === "pending") return;
    settle(id, "pending");
    // The executor runs now, so the click acts at once. A throw becomes a rejection.
    void new Promise((resolve) => resolve(run(id))).then(
      () => { if (!untilGone) settle(id, null); },
      () => settle(id, "failed"),
    );
  };
  return { rows, start };
}

function compactTimeLeft(ms: number): string {
  const seconds = Math.max(0, Math.ceil(ms / 1000));
  const hours = Math.floor(seconds / 3600);
  const minutes = Math.floor((seconds % 3600) / 60);
  if (hours > 0) return hours + "h " + minutes + "m";
  return minutes > 0 ? minutes + "m " + (seconds % 60) + "s" : seconds + "s";
}

const neverTicks = () => () => undefined;
const noTime = () => 0;

/** The current second while `on`. Without a task approval on the page no clock runs. */
function useSecondWhile(on: boolean): number {
  const read = on ? secondTick.getSnapshot : noTime;
  return useSyncExternalStore(on ? secondTick.subscribe : neverTicks, read, read);
}

function SignedFacts({ fields }: { readonly fields: ReadonlyArray<ApprovalDisplayField> }) {
  if (fields.length === 0) return null;
  return (
    <dl data-approval-signed="" style={{ display: "flex", flexDirection: "column", gap: 4, margin: 0 }}>
      {fields.map((field, index) => (
        <div key={index} style={{ display: "flex", flexWrap: "wrap", columnGap: 8 }}>
          <dt style={text(12, MUTED)}>{field.label}</dt>
          <dd style={{ ...text(12, INK), margin: 0, minWidth: 0, overflowWrap: "anywhere" }}>{field.value}</dd>
        </div>
      ))}
    </dl>
  );
}

function RowFailure({ children }: { readonly children: ReactNode }) {
  return <span role="alert" style={text(12, DANGER_TEXT)}>{children}</span>;
}

/** A title and its facts on the left, one action on the right, details below. */
function Row({ title, facts, action, children, ...data }: {
  readonly title: string;
  readonly facts: ReactNode;
  readonly action?: ReactNode;
  readonly children?: ReactNode;
} & Readonly<Record<`data-${string}`, string>>) {
  return (
    <li {...data} style={{ display: "flex", flexDirection: "column", gap: 8, minWidth: 0 }}>
      <div style={{ alignItems: "flex-start", display: "flex", gap: 12, justifyContent: "space-between" }}>
        <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 3, minWidth: 0 }}>
          <span style={{ ...text(13, INK, 600), overflowWrap: "anywhere" }}>{title}</span>
          {facts}
        </div>
        {action}
      </div>
      {children}
    </li>
  );
}

function Rows({ children }: { readonly children: ReactNode }) {
  return <ul style={{ display: "flex", flexDirection: "column", gap: 20, listStyle: "none", margin: 0, padding: 0 }}>{children}</ul>;
}

export function AgentApprovalsSection({
  activeLeases = [],
  receipts = [],
  onRevokeLease,
  onUndoReceipt,
  standing = [],
  onRevokeStanding,
  standingNote,
  tasksNote,
  status = "ready",
  onRetry,
  waitingCount = 0,
  onOpenInbox,
}: AgentApprovalsSectionProps) {
  const webT = useWebT();
  const locale = useWebLocale();
  const [showAll, setShowAll] = useState(false);
  const leaseAction = useRowAction(onRevokeLease, true);
  const standingAction = useRowAction(onRevokeStanding, false);
  const undoAction = useRowAction(onUndoReceipt, true);

  const now = useSecondWhile(activeLeases.length > 0);
  // An approval that ran out is not active, whatever the last list said.
  const leases = activeLeases.filter((lease) => lease.expiresAtMs > now);

  const history = [...receipts].sort((a, b) => b.decidedAtMs - a.decidedAtMs);
  const shownHistory = showAll ? history : history.slice(0, RECEIPTS_SHOWN);
  const when = uiDateTimeFormat({ dateStyle: "medium", timeStyle: "short" }, locale);
  const day = uiDateTimeFormat({ dateStyle: "medium" }, locale);
  // While it runs, the button's own words are its name, so a screen reader hears the change.
  const revokeButton = (id: string, target: string, action: ReturnType<typeof useRowAction>) => {
    const pending = action.rows[id] === "pending";
    return (
      <button
        type="button"
        className="goat2-approvals-button"
        data-approval-revoke={id}
        aria-label={pending ? undefined : webT("settings.agentApprovals.revokeFor", { target })}
        disabled={pending}
        onClick={() => action.start(id)}
      >
        {webT(pending ? "settings.agentApprovals.revoking" : "settings.connectors.revokeGrant")}
      </button>
    );
  };
  const nothingActive = leases.length === 0 && standing.length === 0;

  return (
    <section data-agent-approvals="" aria-label={webT("settings.agentApprovals.title")} style={{ display: "flex", flexDirection: "column", gap: 24 }}>
      <CardHeader title={webT("settings.agentApprovals.title")} description={webT("settings.agentApprovals.description")} />

      {waitingCount > 0 ? (
        <div data-approvals-waiting="" style={{ ...CARD_STYLE, alignItems: "center", flexDirection: "row", justifyContent: "space-between" }}>
          <span style={text(13, INK, 600)}>{webT("settings.agentApprovals.waiting", { count: waitingCount })}</span>
          {onOpenInbox ? (
            <button type="button" className="goat2-approvals-button" onClick={onOpenInbox}>{webT("settings.agentApprovals.openInbox")}</button>
          ) : null}
        </div>
      ) : null}

      {leases.length > 0 ? (
        <div data-approvals-leases="" style={CARD_STYLE}>
          <CardHeader title={webT("settings.agentApprovals.leasesTitle")} />
          <Rows>
            {leases.map((lease) => {
              const machines = lease.targetNodes.join(", ");
              const state = leaseAction.rows[lease.leaseId];
              return (
                <Row
                  key={lease.leaseId}
                  data-approval-lease={lease.leaseId}
                  title={machines}
                  facts={
                    <FactRow>
                      <StatusPill data-approval-risk={lease.riskClass} dot={RISK[lease.riskClass].tone !== "muted"} tone={RISK[lease.riskClass].tone} label={lease.riskClass + " · " + webT(RISK[lease.riskClass].key)} />
                      <span data-approval-time-left="" style={{ ...text(12, MUTED), fontVariantNumeric: "tabular-nums", whiteSpace: "nowrap" }}>
                        {webT("settings.agentApprovals.timeLeft", { time: localizeDurationText(compactTimeLeft(lease.expiresAtMs - now), locale) })}
                      </span>
                    </FactRow>
                  }
                  action={onRevokeLease ? revokeButton(lease.leaseId, machines, leaseAction) : null}
                >
                  {state === "failed" ? <RowFailure>{webT("settings.agentApprovals.revokeFailed")}</RowFailure> : null}
                  <SignedFacts fields={lease.signedDisplayFields} />
                  <details className="goat2-approvals-details">
                    <summary>{webT("settings.agentApprovals.details")}</summary>
                    <dl style={{ ...text(12, MUTED), display: "flex", flexDirection: "column", gap: 4, margin: "6px 0 0" }}>
                      <div><dt style={{ display: "inline" }}>{webT("settings.agentApprovals.leaseId")}</dt>{" "}<dd style={{ ...MONO_TEXT, display: "inline", margin: 0 }}>{lease.leaseId}</dd></div>
                      <div><dt style={{ display: "inline" }}>{webT("settings.agentApprovals.planHash")}</dt>{" "}<dd style={{ ...MONO_TEXT, display: "inline", margin: 0 }}>{lease.planHash}</dd></div>
                    </dl>
                  </details>
                </Row>
              );
            })}
          </Rows>
        </div>
      ) : null}

      {standing.length > 0 ? (
        <div data-approvals-standing="" style={CARD_STYLE}>
          <CardHeader
            title={webT("settings.agentApprovals.standingTitle")}
            description={standingNote ?? webT("settings.agentApprovals.standingDescription")}
          />
          <Rows>
            {standing.map((grant) => {
              const state = standingAction.rows[grant.grantId];
              const allowed = grant.target === undefined ? grant.action : grant.action + " → " + grant.target;
              const scope = grant.bot === undefined ? null : webT("settings.agentApprovals.onlyBot", { bot: grant.bot });
              const since = grant.createdAtMs === undefined ? null : webT("settings.agentApprovals.since", { date: day.format(grant.createdAtMs) });
              return (
                <Row
                  key={grant.grantId}
                  data-approval-standing={grant.grantId}
                  title={grant.app}
                  facts={
                    <>
                      <span style={{ ...text(12, INK), overflowWrap: "anywhere" }}>{allowed}</span>
                      <span style={{ ...text(12, MUTED), overflowWrap: "anywhere" }}>
                        {[grant.account, scope, since].filter((part) => part !== null).join(" · ")}
                      </span>
                    </>
                  }
                  action={onRevokeStanding ? revokeButton(grant.grantId, [grant.app, allowed, grant.bot].filter(Boolean).join(", "), standingAction) : null}
                >
                  {state === "failed" ? <RowFailure>{webT("settings.agentApprovals.revokeFailed")}</RowFailure> : null}
                </Row>
              );
            })}
          </Rows>
        </div>
      ) : null}

      {status === "loading" && nothingActive ? (
        <SettingsSkeleton rows={2} label={webT("settings.agentApprovals.loading")} dataAttr={{ "data-approvals-loading": "" }} />
      ) : status === "error" ? (
        <div data-approvals-error="" role="alert" style={{ ...CARD_STYLE, alignItems: "center", flexDirection: "row", justifyContent: "space-between" }}>
          <span style={text(13, INK)}>{webT("settings.agentApprovals.loadFailed")}</span>
          {onRetry ? <button type="button" className="goat2-approvals-button" onClick={onRetry}>{webT("settings.account.retryAction")}</button> : null}
        </div>
      ) : nothingActive && tasksNote === undefined ? (
        <div data-approvals-empty="" style={{ ...CARD_STYLE, gap: 4 }}>
          <span style={text(13, INK, 600)}>{webT("settings.agentApprovals.emptyTitle")}</span>
          <span style={text(12, MUTED)}>{webT("settings.agentApprovals.emptyDetail", { page: webT("settings.section.skillsMcp") })}</span>
        </div>
      ) : null}

      {tasksNote === undefined ? null : <span data-approvals-tasks-note="" style={text(12, MUTED)}>{tasksNote}</span>}

      {history.length > 0 ? (
        <div data-approvals-receipts="" style={CARD_STYLE}>
          <CardHeader title={webT("settings.agentApprovals.receiptsTitle")} />
          <Rows>
            {shownHistory.map((receipt) => {
              const state = undoAction.rows[receipt.receiptId];
              const machines = receipt.targetNodes.join(", ");
              // Undo needs a change that is known to have happened.
              const canUndo = (receipt.status === "accepted" || receipt.status === "partial") && receipt.undo === "available" && onUndoReceipt !== undefined;
              return (
                <Row
                  key={receipt.receiptId}
                  data-approval-receipt={receipt.receiptId}
                  title={machines}
                  facts={
                    <FactRow>
                      <StatusPill data-approval-status={receipt.status} dot={OUTCOME[receipt.status].tone !== "muted"} tone={OUTCOME[receipt.status].tone} label={webT(receipt.undo === "undone" ? "settings.agentApprovals.status.undone" : OUTCOME[receipt.status].key)} />
                      <time dateTime={new Date(receipt.decidedAtMs).toISOString()} style={{ ...text(12, MUTED), fontVariantNumeric: "tabular-nums" }}>{when.format(receipt.decidedAtMs)}</time>
                    </FactRow>
                  }
                  action={canUndo ? (
                    <button
                      type="button"
                      className="goat2-approvals-button"
                      data-approval-undo={receipt.receiptId}
                      aria-label={state === "pending" ? undefined : webT("settings.agentApprovals.undoFor", { target: machines })}
                      disabled={state === "pending"}
                      onClick={() => undoAction.start(receipt.receiptId)}
                    >
                      {webT(state === "pending" ? "settings.agentApprovals.undoing" : "settings.agentApprovals.undo")}
                    </button>
                  ) : null}
                >
                  {state === "failed" ? (
                    <RowFailure>
                      {/* The host counts a run as undone once one of its changes was taken back. */}
                      {receipt.undo === "undone" ? webT("settings.agentApprovals.undoPartial") : webT("settings.agentApprovals.undoFailed", { machine: machines })}
                    </RowFailure>
                  ) : null}
                  {receipt.status === "unknown_outcome" ? <span style={text(12, MUTED)}>{webT("settings.agentApprovals.unknownHint", { machine: machines })}</span> : null}
                  <SignedFacts fields={receipt.signedDisplayFields} />
                </Row>
              );
            })}
          </Rows>
          {history.length > shownHistory.length ? (
            <button type="button" className="goat2-approvals-button" data-approvals-show-all="" style={{ alignSelf: "flex-start" }} onClick={() => setShowAll(true)}>
              {webT("settings.agentApprovals.showAll", { count: history.length })}
            </button>
          ) : null}
        </div>
      ) : null}
    </section>
  );
}

export interface AgentApprovalsMainProps {
  /** The other machine that Settings apply to, or null for this one. */
  readonly remoteMachineId: string | null;
  /** Names for the bots in the permissions. An unknown one shows its id. */
  readonly bots?: ReadonlyArray<{ readonly id: string; readonly name: string }> | undefined;
  readonly onOpenInbox?: (() => void) | undefined;
}

interface StandingRow {
  readonly view: StandingPermissionView;
  readonly revoke: () => Promise<ConnectorMutationOutcome>;
}

/** The section with what this host answers today. */
export function AgentApprovalsMain({ remoteMachineId, bots = [], onOpenInbox }: AgentApprovalsMainProps) {
  const webT = useWebT();
  const waiting = useInboxSummary();
  const connectors = useConnectorsSnapshot(remoteMachineId, true);
  const tasks = useControlApprovals(remoteMachineId === null);
  const appNames = new Map((connectors.data?.connectors ?? []).map((connector) => [connector.id, connector.displayName]));
  const botNames = new Map(bots.map((bot) => [bot.id, bot.name]));
  const rows: ReadonlyArray<StandingRow> = [
    ...(connectors.data?.standingGrants ?? []).map((grant): StandingRow => ({
      view: {
        grantId: grant.grantId,
        app: appNames.get(grant.connectorId) ?? grant.connectorId,
        account: grant.accountId,
        action: grant.action,
        target: grant.recipientOrTarget,
        createdAtMs: grant.createdAtMs,
      },
      revoke: () => revokeStandingGrant(null, grant.grantId),
    })),
    // An older host sends no list of these.
    ...(connectors.data?.botReadOnlyAllows ?? []).map((allow): StandingRow => ({
      view: {
        grantId: JSON.stringify(["bot", allow.botId, allow.connectorId, allow.accountId, allow.toolName]),
        app: appNames.get(allow.connectorId) ?? allow.connectorId,
        account: allow.accountId,
        action: allow.toolName,
        bot: botNames.get(allow.botId) ?? allow.botId,
      },
      revoke: () => revokeBotReadOnlyAllow(null, allow),
    })),
  ];
  const revoke = async (grantId: string) => {
    const outcome = await rows.find((row) => row.view.grantId === grantId)?.revoke();
    if (!outcome?.ok) throw new Error(outcome?.code ?? "revoke_failed");
  };
  const connectorsStatus = connectors.status === "idle" ? "loading" : connectors.status;
  const failed = connectorsStatus === "error" || tasks.status === "error";
  const loading = connectorsStatus === "loading" || tasks.status === "loading";
  const retry = () => {
    if (connectorsStatus === "error") void refreshConnectors(remoteMachineId);
    if (tasks.status === "error") void refreshControlApprovals();
  };
  return (
    <SettingsPageShell dataPage="agent-approvals">
      <AgentApprovalsSection
        standing={rows.map((row) => row.view)}
        activeLeases={tasks.data?.leases ?? []}
        receipts={tasks.data?.receipts ?? []}
        onRevokeLease={revokeControlLease}
        onUndoReceipt={undoControlRun}
        status={failed ? "error" : loading ? "loading" : "ready"}
        onRetry={retry}
        // The inbox is this app's, so its count does not belong on another machine's page.
        waitingCount={remoteMachineId === null ? waiting.count : 0}
        {...(onOpenInbox ? { onOpenInbox } : {})}
        {...(tasks.status === "unavailable" ? { tasksNote: webT("settings.agentApprovals.tasksNote") } : {})}
        {...(remoteMachineId === null
          ? { onRevokeStanding: revoke }
          : { standingNote: webT("settings.agentApprovals.remoteNote") })}
      />
    </SettingsPageShell>
  );
}
