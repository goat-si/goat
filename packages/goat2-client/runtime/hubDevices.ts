import {
  childReadyProofIsCurrent,
  withoutUnprovenReady,
  type ChildReadyNextAction,
  type ChildReadyStep,
  type OpenCodexChildBootstrapStatus,
  type OpenCodexChildSetup,
} from "@goat2/contracts";

// The leaf labels and save-error sentences are in @goat2/client/hub-devices; the list and the Child setup
// presentation are here because they read @goat2/contracts values.

/**
 * Settings → Hub's one device list: the machines the hub reaches (hub nodes) and the machines
 * linked to its OpenCodex (hub devices), joined by name, with the Home's progress making a cloud
 * machine its Child. Web and mobile render the same rows.
 */

export type ChildSetupReason = NonNullable<OpenCodexChildBootstrapStatus["reason"]>;
type ChildSetupStepOutcome = OpenCodexChildSetup["steps"][number]["state"];

export interface ChildSetup {
  readonly state: OpenCodexChildBootstrapStatus["state"];
  readonly tone: "progress" | "success" | "warning" | "destructive";
  /** "OpenCodex Child setup blocked: npm missing", "Linked · Codex not verified", "Ready". */
  readonly label: string;
  /** What the Home said happened, when it said. */
  readonly detail: string | null;
  readonly checkedAt: number;
  /** The SSH alias the Home's setup command takes; never a display label. */
  readonly host: string | null;
  readonly steps: ReadonlyArray<{
    readonly label: string;
    readonly outcome: ChildSetupStepOutcome;
  }>;
  readonly nextAction: ChildReadyNextAction;
  /** Whether nextAction is a command this client may send; guidance is never actionable. */
  readonly actionable: boolean;
  /** The button for an actionable nextAction. */
  readonly actionLabel: string | null;
  /** What a person does when the next step is theirs, such as updating GOAT. */
  readonly guidance: string | null;
  /** The Child's own request through Home that makes it Ready. */
  readonly proof: { readonly model: string; readonly completedAt: number } | null;
}

const CHILD_REASON_LABEL: Record<ChildSetupReason, string> = {
  home_unavailable: "the hub's OpenCodex cannot install it",
  platform_unsupported: "platform not supported",
  goat_runtime_missing: "GOAT isn't installed there yet; GOAT installs it first, then retries",
  npm_missing: "npm missing",
  install_failed: "install failed",
  ocx_unusable: "OpenCodex does not run there",
  runtime_unhealthy: "OpenCodex not answering",
  unreachable: "machine unreachable",
  link_failed: "link failed",
  consent_revoked: "turned off because the session that allowed it lost access",
  setup_step_timeout: "A setup step timed out. Retry setup.",
};

const CHILD_STATE = {
  running: { tone: "progress", label: "Setting up as OpenCodex Child" },
  child: { tone: "warning", label: "Linked · Codex not verified" },
  degraded: { tone: "warning", label: "OpenCodex Child degraded" },
  blocked: { tone: "destructive", label: "OpenCodex Child setup blocked" },
} as const satisfies Record<ChildSetup["state"], Pick<ChildSetup, "tone" | "label">>;

const CHILD_STEP_LABEL: Record<ChildReadyStep, string> = {
  goat_available: "Prepare GOAT",
  opencodex_running: "Start OpenCodex",
  link_established: "Link to Home",
  codex_installed: "Install Codex",
  instance_routed: "Route Codex through Home",
  inference_verified: "Verify a request through Home",
};

/** A button label for the actions a client sends, and guidance text for the rest. */
const CHILD_NEXT_STEP_LABEL = {
  none: null,
  continue_setup: "Continue setup",
  retry: "Continue setup",
  reconnect_home: "Repair link",
  review_settings: "Review this Child's provider settings, then refresh status.",
  update_goat: "Update GOAT on Home and this Child, then refresh status.",
} as const satisfies Record<ChildReadyNextAction, string | null>;

export interface ChildSetupText {
  readonly reasons: Readonly<Record<ChildSetupReason, string>>;
  readonly states: Readonly<Record<ChildSetup["state"], string>>;
  readonly steps: Readonly<Record<ChildReadyStep, string>>;
  readonly actions: Readonly<Record<ChildReadyNextAction, string | null>>;
  readonly ready: string;
  readonly unavailable: string;
  readonly withReason: (state: string, reason: string) => string;
}
const DEFAULT_CHILD_TEXT: ChildSetupText = {
  reasons: CHILD_REASON_LABEL,
  states: {
    running: CHILD_STATE.running.label,
    child: CHILD_STATE.child.label,
    degraded: CHILD_STATE.degraded.label,
    blocked: CHILD_STATE.blocked.label,
  },
  actions: CHILD_NEXT_STEP_LABEL,
  steps: CHILD_STEP_LABEL,
  ready: "Ready",
  unavailable: "Setup status unavailable. Refresh status.",
  withReason: (state, reason) => `${state}: ${reason}`,
};

const SENDABLE_ACTIONS: ReadonlySet<ChildReadyNextAction> = new Set([
  "continue_setup",
  "retry",
  "reconnect_home",
]);

function currentProof(setup: OpenCodexChildSetup, checkedAt: number) {
  const proof = setup.proof;
  return proof !== undefined &&
    setup.attribution === "home_zero_local_accounts" &&
    proof.operationId === setup.operationId &&
    proof.destinationEnvironmentId === setup.destinationEnvironmentId &&
    proof.homeEnvironmentId === setup.homeEnvironmentId &&
    proof.instanceId === setup.instanceId &&
    childReadyProofIsCurrent(proof, checkedAt)
    ? { model: proof.model, completedAt: proof.completedAt }
    : null;
}

/**
 * One machine's progress from linked to Ready. `current` is false when the latest status read
 * failed: a Ready shown then could be stale, so it is withheld with any action until a refresh.
 */
function presentChildReadiness(
  status: OpenCodexChildBootstrapStatus | undefined,
  host: string | null = null,
  current = true,
  text: ChildSetupText = DEFAULT_CHILD_TEXT,
): ChildSetup | null {
  if (status === undefined) return null;
  const setup = status.setup === undefined ? undefined : withoutUnprovenReady(status.setup);
  // Nested setup supersedes the outer recovery fields an older record carried.
  const failure = setup === undefined ? status.failure : setup.failure;
  const proposed =
    setup?.nextAction ??
    status.nextAction ??
    (status.state === "child" || status.state === "degraded" ? "continue_setup" : "none");
  // Update guidance needs the typed refusal or nested setup; a bare outer field proves nothing.
  const nextAction: ChildReadyNextAction = !current
    ? "none"
    : failure?.code === "remote_outdated"
      ? "update_goat"
      : proposed === "update_goat" && setup === undefined
        ? "none"
        : proposed;
  const actionable =
    SENDABLE_ACTIONS.has(nextAction) && (setup !== undefined || status.actionable !== false);
  const steps = setup?.steps ?? [];
  const failed = failure !== undefined || steps.some((step) => step.state === "failed");
  const proof =
    current &&
    status.state === "child" &&
    setup?.readiness === "ready" &&
    !failed &&
    steps.every((step) => step.state === "succeeded")
      ? currentProof(setup, status.checkedAt)
      : null;
  const running = steps.find((step) => step.state === "running");
  const moving =
    status.state === "running" || running !== undefined || setup?.readiness === "verifying";
  const base = CHILD_STATE[status.state];
  const reason = status.reason === undefined ? null : text.reasons[status.reason];
  return {
    state: status.state,
    tone: !current
      ? "warning"
      : proof !== null
        ? "success"
        : failed
          ? "destructive"
          : moving
            ? "progress"
            : base.tone,
    label: !current
      ? text.unavailable
      : proof !== null
        ? text.ready
        : running !== undefined
          ? `${text.steps[running.step]}…`
          : reason === null
            ? text.states[status.state]
            : text.withReason(text.states[status.state], reason),
    detail: failure?.message.trim() || status.message?.trim() || null,
    checkedAt: status.checkedAt,
    host,
    steps: steps.map((step) => ({ label: text.steps[step.step], outcome: step.state })),
    nextAction,
    actionable,
    actionLabel: actionable ? text.actions[nextAction] : null,
    guidance: SENDABLE_ACTIONS.has(nextAction) ? null : text.actions[nextAction],
    proof,
  };
}

/** Fleet's unfinished-setup alert: null once the machine is linked, verified or not. */
export function presentChildSetup(status: OpenCodexChildBootstrapStatus | undefined) {
  const setup = presentChildReadiness(status);
  if (setup === null || setup.state === "child" || setup.tone === "success") return null;
  return { ...setup, tone: setup.tone };
}

