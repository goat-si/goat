import type {
  BotReadOnlyAllowRecord,
  ConnectorToolSummary,
  ToolApprovalTier,
  ToolApprovalTierRecord,
} from "@goat2/contracts-rs";
import { useId, useState, type ReactNode } from "react";
import { Button } from "../../components/ui/button.tsx";
import { useWebT } from "../../i18n/index.ts";
import {
  revokeBotReadOnlyAllow,
  setConnectorDefaultWriteTier,
  setConnectorToolTier,
  type ConnectorMutationOutcome,
} from "./connectorsStore.ts";

type WebT = ReturnType<typeof useWebT>;

const TIER_OPTIONS: ReadonlyArray<{
  readonly tier: ToolApprovalTier;
  readonly label: (t: WebT) => string;
  readonly description: (t: WebT) => string;
}> = [
  {
    tier: "always_allow",
    label: (t) => t("settings.connectors.toolTiers.tier.alwaysAllow"),
    description: (t) => t("settings.connectors.toolTiers.tier.alwaysAllowHint"),
  },
  {
    tier: "auto_review",
    label: (t) => t("settings.connectors.toolTiers.tier.autoReview"),
    description: (t) => t("settings.connectors.toolTiers.tier.autoReviewHint"),
  },
  {
    tier: "needs_approval",
    label: (t) => t("settings.connectors.toolTiers.tier.needsApproval"),
    description: (t) => t("settings.connectors.toolTiers.tier.needsApprovalHint"),
  },
  {
    tier: "blocked",
    label: (t) => t("settings.connectors.toolTiers.tier.blocked"),
    description: (t) => t("settings.connectors.toolTiers.tier.blockedHint"),
  },
];

function ChevronIcon({ expanded }: { readonly expanded: boolean }) {
  return (
    <svg
      width="14"
      height="14"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.75}
      strokeLinecap="round"
      strokeLinejoin="round"
      className={expanded ? "rotate-90" : undefined}
      aria-hidden="true"
    >
      <path d="m9 18 6-6-6-6" />
    </svg>
  );
}

function actionClassLabel(t: WebT, actionClass: ConnectorToolSummary["actionClass"]): string {
  if (actionClass === "read_only") return t("settings.connectors.toolTiers.class.readOnly");
  if (actionClass === "external_send") return t("settings.connectors.toolTiers.class.externalSend");
  if (actionClass === "high_risk_one_shot") return t("settings.connectors.toolTiers.class.highRisk");
  return t("settings.connectors.toolTiers.class.write");
}

function asksByDefault(tool: ConnectorToolSummary): boolean {
  return tool.actionClass === "external_send" || tool.actionClass === "high_risk_one_shot";
}

function InlineError({ message }: { readonly message: string | null }) {
  return message ? (
    <p role="alert" className="text-xs break-words text-destructive">
      {message}
    </p>
  ) : null;
}

/** Runs a mutation, reports its outcome, and always clears the pending state (outside the components, so
 * the React Compiler keeps them compiled). */
async function settle<T>(work: Promise<T>, report: (outcome: T) => void, done: () => void): Promise<void> {
  await work.then(report).finally(done);
}

function showFailure(
  t: WebT,
  outcome: ConnectorMutationOutcome,
  setError: (message: string | null) => void,
): void {
  setError(outcome.ok ? null : (outcome.message ?? t("settings.connectors.toolTiers.refused")));
}

export function DefaultWriteTierControl({
  remoteMachineId,
  value,
  disabled,
}: {
  readonly remoteMachineId: string | null;
  readonly value: ToolApprovalTier | undefined;
  readonly disabled: boolean;
}): ReactNode {
  const t = useWebT();
  const id = useId();
  const [error, setError] = useState<string | null>(null);
  const [pending, setPending] = useState(false);
  const selected = value === "needs_approval" || value === "auto_review" ? value : "default";

  const update = async (next: string) => {
    setPending(true);
    setError(null);
    await settle(
      setConnectorDefaultWriteTier(
        remoteMachineId,
        next === "default" ? null : (next as "needs_approval" | "auto_review"),
      ),
      (outcome) => showFailure(t, outcome, setError),
      () => setPending(false),
    );
  };

  return (
    <div
      data-default-write-tier=""
      className="flex flex-col gap-2 border-t border-border/60 px-3 py-3 sm:px-4"
    >
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="min-w-0 flex-1">
          <label htmlFor={id} className="text-sm font-medium text-foreground">
            {t("settings.connectors.toolTiers.defaultWrite.label")}
          </label>
          <p className="text-xs text-muted-foreground">
            {t("settings.connectors.toolTiers.defaultWrite.hint")}
          </p>
        </div>
        <select
          id={id}
          aria-label={t("settings.connectors.toolTiers.defaultWrite.label")}
          className="min-h-8 rounded-md border border-border bg-background px-2 text-xs text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
          value={selected}
          disabled={disabled || pending}
          onChange={(event) => void update(event.target.value)}
        >
          <option value="default">{t("settings.connectors.toolTiers.defaultWrite.current")}</option>
          <option value="needs_approval">{t("settings.connectors.toolTiers.tier.needsApproval")}</option>
          <option value="auto_review">{t("settings.connectors.toolTiers.tier.autoReview")}</option>
        </select>
      </div>
      <InlineError message={error} />
    </div>
  );
}

export function ToolApprovalTierPicker({
  connectorId,
  remoteMachineId,
  tools,
  tiers,
  botReadOnlyAllows,
  defaultWriteTier,
  disabled,
}: {
  readonly connectorId: string;
  readonly remoteMachineId: string | null;
  readonly tools: ReadonlyArray<ConnectorToolSummary>;
  readonly tiers: ReadonlyArray<ToolApprovalTierRecord>;
  readonly botReadOnlyAllows: ReadonlyArray<BotReadOnlyAllowRecord>;
  readonly defaultWriteTier: ToolApprovalTier | undefined;
  readonly disabled: boolean;
}): ReactNode {
  const t = useWebT();
  const detailsId = useId();
  const [expanded, setExpanded] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [pendingKey, setPendingKey] = useState<string | null>(null);
  const tierByTool = new Map(
    tiers.filter((tier) => tier.connectorId === connectorId).map((tier) => [tier.toolName, tier.tier]),
  );
  const allows = botReadOnlyAllows.filter((allow) => allow.connectorId === connectorId);
  const askCount = tools.filter((tool) => {
    const tier = tierByTool.get(tool.toolName) ?? (tool.actionClass === "read_only" ? undefined : defaultWriteTier);
    return tier === "needs_approval" || (tier === undefined && asksByDefault(tool));
  }).length;

  const updateTier = async (toolName: string, tier: ToolApprovalTier | null) => {
    const key = `${toolName}:${tier ?? "default"}`;
    setPendingKey(key);
    setError(null);
    await settle(
      setConnectorToolTier(remoteMachineId, { connectorId, toolName, tier }),
      (outcome) => showFailure(t, outcome, setError),
      () => setPendingKey(null),
    );
  };

  const revokeAllow = async (record: BotReadOnlyAllowRecord) => {
    setPendingKey(`allow:${record.botId}:${record.accountId}:${record.toolName}`);
    setError(null);
    await settle(
      revokeBotReadOnlyAllow(remoteMachineId, record),
      (outcome) => showFailure(t, outcome, setError),
      () => setPendingKey(null),
    );
  };

  return (
    <div data-tool-approvals={connectorId} className="border-t border-border/50 pt-2">
      <button
        type="button"
        aria-expanded={expanded}
        aria-controls={detailsId}
        data-tool-approvals-toggle={connectorId}
        onClick={() => setExpanded((current) => !current)}
        className="flex min-h-8 w-full items-center justify-between gap-3 rounded-md px-2 py-1 text-left hover:bg-muted focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
      >
        <span className="min-w-0">
          <span className="block text-sm font-medium text-foreground">
            {t("settings.connectors.toolTiers.title")}
          </span>
          <span className="block text-xs text-muted-foreground">
            {t("settings.connectors.toolTiers.summary", { tools: tools.length, ask: askCount })}
          </span>
        </span>
        <ChevronIcon expanded={expanded} />
      </button>
      {expanded ? (
        <div id={detailsId} className="flex flex-col gap-3 px-2 pt-3">
          <InlineError message={error} />
          {tools.length === 0 ? (
            <p className="text-xs text-muted-foreground">{t("settings.connectors.toolTiers.empty")}</p>
          ) : (
            tools.map((tool) => {
              const storedTier = tierByTool.get(tool.toolName);
              const effectiveTier =
                storedTier ??
                (tool.actionClass === "read_only" ? "always_allow" : defaultWriteTier) ??
                (asksByDefault(tool) ? "needs_approval" : undefined);
              return (
                <div
                  key={tool.toolName}
                  data-tool-approval-tool={tool.toolName}
                  className="flex flex-col gap-2 border-t border-border/40 pt-3 first:border-t-0 first:pt-0"
                >
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="min-w-0 break-words font-mono text-xs font-medium text-foreground">
                      {tool.toolName}
                    </span>
                    <span className="text-xs text-muted-foreground">
                      {actionClassLabel(t, tool.actionClass)}
                    </span>
                  </div>
                  <div
                    role="group"
                    aria-label={t("settings.connectors.toolTiers.groupAria", { tool: tool.toolName })}
                    className="grid grid-cols-1 gap-1 rounded-lg bg-muted/50 p-1 sm:grid-cols-2"
                  >
                    {TIER_OPTIONS.map((option) => {
                      const readOnlyBlocked =
                        option.tier === "always_allow" && tool.actionClass !== "read_only";
                      const selected = effectiveTier === option.tier;
                      return (
                        <button
                          key={option.tier}
                          type="button"
                          aria-pressed={selected}
                          data-tool-tier={option.tier}
                          disabled={disabled || pendingKey !== null || readOnlyBlocked}
                          onClick={() => void updateTier(tool.toolName, option.tier)}
                          className={`min-w-0 rounded-md px-3 py-2 text-left focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-50 ${
                            selected
                              ? "bg-foreground text-background"
                              : "text-foreground hover:bg-background"
                          }`}
                        >
                          <span className="block text-sm font-semibold">{option.label(t)}</span>
                          <span className={`block text-xs ${selected ? "text-background" : "text-muted-foreground"}`}>
                            {readOnlyBlocked
                              ? t("settings.connectors.toolTiers.readOnlyOnly")
                              : option.description(t)}
                          </span>
                        </button>
                      );
                    })}
                  </div>
                  {storedTier ? (
                    <div>
                      <Button
                        size="sm"
                        variant="outline"
                        disabled={disabled || pendingKey !== null}
                        onClick={() => void updateTier(tool.toolName, null)}
                      >
                        {t("settings.connectors.toolTiers.useCurrentRules")}
                      </Button>
                    </div>
                  ) : null}
                </div>
              );
            })
          )}
          {allows.length > 0 ? (
            <div className="flex flex-col gap-2 border-t border-border/50 pt-3">
              <div>
                <h5 className="text-sm font-medium text-foreground">
                  {t("settings.connectors.toolTiers.botAllowsTitle")}
                </h5>
                <p className="text-xs text-muted-foreground">
                  {t("settings.connectors.toolTiers.botAllowsHint")}
                </p>
              </div>
              {allows.map((allow) => (
                <div
                  key={`${allow.botId}:${allow.accountId}:${allow.toolName}`}
                  className="flex flex-wrap items-center justify-between gap-2 text-xs"
                >
                  <span className="min-w-0 break-words text-foreground">
                    <span className="font-medium">{allow.botId}</span>
                    <span className="text-muted-foreground"> · {allow.accountId} · </span>
                    <span className="font-mono">{allow.toolName}</span>
                  </span>
                  <Button
                    size="sm"
                    variant="outline"
                    disabled={disabled || pendingKey !== null}
                    onClick={() => void revokeAllow(allow)}
                  >
                    {t("settings.connectors.toolTiers.remove")}
                  </Button>
                </div>
              ))}
            </div>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
