// GOAT 2 seam (lane F, needs-you dock): GOAT 2's open requests -> v1's pending approvals and questions,
// the shapes v1's composer panels read (ComposerPendingApprovalPanel / Actions, ComposerPendingUserInputPanel).
// Oldest first, as v1 shows them (approvals before questions is the dock's choice).
// - approval: request.opened kind approval + its approval_request item (kind, prompt, reason, the engine's options).
// - question: kind question + its user_input_request item (v1's question shape, copied from v1 in the contracts).
//   One without any item (itemId null: goat_ask without questions) is its summary, answered in the person's own words.
// - decision (bot): a one-question user input; each option's consequence is its description and the recommended one
//   is marked. Answers go back as decided + optionId. When the host takes typed answers (host_status decisionFreeText,
//   lane goat2_decision_free_text) the question also takes the person's own words, v1's "Or write your own answer"
//   (DecisionUserInputForm.tsx:108-129 @916b5ccc1b2; v1's DecisionDurableForm.tsx is choice-only), sent as answered + text.
// - signin: an interactive sign-in confirmation drawer answered with outcome accept or cancel and NO answers payload
//   (so credentials are never persisted into RequestResolved in the thread log; typed credentials belong strictly in
//   provider_auth_respond / answer_secret_request).
// Requests are dismissible; recovered message-mode questions continue in a new run. Every
// question / decision accepts cancel (P2-E). Feedback on decline does not reach engines yet: supportsFeedback false.
// The waiting item is the request's own (a runless engine ask carries it on request.opened) or the item.completed line
// it names. A request whose item is not loaded yet (an older page) fails closed: it docks with its summary, can only be
// dismissed, and no answer is built for it (unloaded); the dock loads older pages to find the item. An approval whose text
// may not be whole (approvalText.ts) can only be declined.
import { RuntimeRequestId, type ProviderApprovalOption, type ProviderRequestKind } from "@goat2/contracts";
import { isKnownTurnItem, type CodeCellApprovalMeta, type RequestHandoff, type RequestSecret } from "@goat2/contracts-rs";
import type {
  ThreadPendingApproval,
  ThreadPendingUserInput,
  ThreadUserInputQuestion,
} from "../lib/threadRequests.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { webT } from "../i18n/index.ts";
import { workspaceRefusalOfText } from "../workspace-transfer/workspaceRefusal.ts";
import type { RequestOpened, TurnItem } from "../host/wire.ts";
import type { ComputerUseApprovalCategory } from "../cua/cuaCopy.ts";
import { askText, textEndsInEngine, textWasCut } from "./approvalText.ts";

export type Goat2OpenRequest = RequestOpened & {
  readonly at?: string;
  readonly requiredProfile?: string | null;
};

export interface ComputerUseApprovalMeta {
  readonly requestId: string;
  readonly category: ComputerUseApprovalCategory;
  readonly target: string;
  readonly actionLabel: string | null;
  readonly detail: string | null;
  readonly allowAlways: boolean;
  readonly acceptAlwaysDecision: "acceptAlways" | "acceptForSession";
  readonly inputMode?: "background" | "foreground_only" | "mixed" | null;
}

export interface ComputerUsePermissionDockItem {
  readonly requestId: RuntimeRequestId;
  readonly createdAt: string;
  readonly missingPermissions: string | null;
  readonly helperUnreachable: boolean;
  readonly detail: string | null;
}

export interface ComputerUseResumeDockItem {
  readonly requestId: RuntimeRequestId;
  readonly createdAt: string;
  readonly summary: string;
  readonly detail: string | null;
}

export interface Goat2DockSecretEntry {
  readonly request: Goat2OpenRequest;
  readonly secret: RequestSecret;
}

export interface Goat2DockHandoffEntry {
  readonly request: Goat2OpenRequest;
  readonly handoff: RequestHandoff;
}

export interface Goat2DockRequests {
  readonly approvals: ReadonlyArray<ThreadPendingApproval>;
  readonly userInputs: ReadonlyArray<ThreadPendingUserInput>;
  /** Computer Use approvals rendered with ComputerUseApprovalDock (requestId -> metadata). */
  readonly computerUseApprovals: ReadonlyMap<string, ComputerUseApprovalMeta>;
  /** Computer Use permission-needed prompts rendered with ComputerUsePermissionDock. */
  readonly computerUsePermissions: ReadonlyArray<ComputerUsePermissionDockItem>;
  /** Computer Use human-input pause prompts ("Paused, you used the screen") rendered with ComputerUseResumeDock. */
  readonly computerUseResumes: ReadonlyArray<ComputerUseResumeDockItem>;
  /** Bot decisions: request id -> the option ids offered (each option's value is its id). */
  readonly decisionOptionIds: ReadonlyMap<string, ReadonlyMap<string, string>>;
  /** Bot decisions that also take a typed answer (the host's decisionFreeText). */
  readonly decisionFreeText: ReadonlySet<string>;
  /** Bot decisions that declare a requiredProfile (e.g. "person", "owner"). */
  readonly decisionRequiredProfiles: ReadonlyMap<string, string>;
  /** Code Mode (`goat_run`) approval metadata: request id -> blocked call / script blob context. */
  readonly codeCellApprovals: ReadonlyMap<string, CodeCellApprovalMeta>;
  /** GOAT 2 resend asks (answered resend / dropped). */
  readonly resendRequests: ReadonlySet<string>;
  /** Provider sign-in asks (confirmed with outcome accept or cancelled with outcome cancel; never sends answers). */
  readonly signinRequests: ReadonlySet<string>;
  /** Secret asks answered (including decline) strictly via answer_secret_request. */
  readonly secretRequests: ReadonlyMap<string, Goat2DockSecretEntry>;
  /** Handoff asks supporting Take over plus accept / cancel outcomes without answers payloads. */
  readonly handoffRequests: ReadonlyMap<string, Goat2DockHandoffEntry>;
  /** Questions that never had an item: the summary is the question, and its own request id names the answer. */
  readonly summaryQuestions: ReadonlySet<string>;
  /** Requests whose waiting item is not loaded: shown, dismissible, never answered. */
  readonly unloaded: ReadonlySet<string>;
}

export const DECISION_QUESTION_ID = "decision";
/** Approval decisions this client can send (contracts RequestOutcomeKnown); an engine may offer newer ones. */
export const KNOWN_APPROVAL_DECISIONS: ReadonlySet<string> = new Set([
  "accept",
  "acceptForSession",
  "acceptAlways",
  "decline",
  "cancel",
]);
/** Code Mode (`goat_run`) approvals allow single-call decisions only (D-2026-12-01-R §9.5 #3). */
export const SINGLE_CALL_APPROVAL_DECISIONS: ReadonlySet<string> = new Set([
  "accept",
  "decline",
  "cancel",
]);
// Built at call time so the button labels follow the current language.
function defaultApprovalOptions(): ReadonlyArray<ProviderApprovalOption> {
  return [
    { decision: "cancel", label: webT("dock.approval.option.cancel") },
    { decision: "decline", label: webT("dock.approval.option.decline") },
    { decision: "acceptForSession", label: webT("dock.approval.option.acceptForSession") },
    { decision: "accept", label: webT("dock.approval.option.accept") },
  ];
}
function defaultSingleCallApprovalOptions(): ReadonlyArray<ProviderApprovalOption> {
  return [
    { decision: "cancel", label: webT("dock.approval.option.cancel") },
    { decision: "decline", label: webT("dock.approval.option.decline") },
    { decision: "accept", label: webT("dock.approval.option.accept") },
  ];
}
export const RESEND_QUESTION_ID = "resend";
export const SIGNIN_QUESTION_ID = "signin";
export const SECRET_QUESTION_ID = "secret";
export const HANDOFF_QUESTION_ID = "handoff";
// Stable answer values (sent as the option value); the visible labels come from the catalog.
const RESEND_LABEL = "Resend";
const DROP_LABEL = "Drop";
export const SIGNIN_ACCEPT_LABEL = "Continue";
export const SIGNIN_CANCEL_LABEL = "Cancel";

const CUA_APPROVAL_KINDS: ReadonlySet<string> = new Set([
  "computer_use",
  "computer_use_app",
  "computer_use_site",
  "computer_use_sensitive",
  "computer_use_bring_to_front",
]);

const CUA_PERMISSION_REQUEST_KINDS: ReadonlySet<string> = new Set([
  "computer_use_permission",
  "permission_needed",
]);

const HELPER_UNREACHABLE_PATTERN =
  /helper\s+(?:did\s+not|didn't)\s+(?:answer|respond)|helper[_\s-]+unreachable|timed\s*out/i;
const CUA_PERMISSION_TEXT_PATTERN =
  /accessibility|screen\s*(?:&|and)?\s*(?:system\s+audio\s+)?recording|computer[\s-]use\s+permission|helper\s+(?:did\s+not|didn't)\s+(?:answer|respond)|wayland[_\s-]*portal|desktop\s+portal|at[\s_-]*spi|toolkit-accessibility|uac[_\s-]*secure[_\s-]*desktop|secure\s+desktop|session[\s_-]*0|uia[_\s-]*helper|ui\s+automation/i;
const CUA_HUMAN_PAUSE_PATTERN =
  /paused,\s*you\s+used\s+the\s+screen|stopped\s+sending\s+input\s+to\s+apps\s+when\s+you\s+used\s+the\s+mouse\s+or\s+keyboard/i;
const CUA_SUMMARY_APP_PATTERN = /^allow\s+computer\s+use\s+for\s+([^:\n]+?)(?::|\s*$)/i;
// The title the host writes on its own app card (goat2-host-core cua/desk/approval.rs): it holds the app's name.
const CUA_HOST_APP_TITLE_PATTERN = /^Allow GOAT to use ([^\n]+)\?$/;
const CUA_CONTEXT_APP_PATTERN =
  /requested\s+(?:additional\s+)?computer\s+use(?:\s+access)?\s+for\s+apps:\s*([^\n.]+)/i;
const CUA_APPROVAL_TEXT_PATTERN = /^(?:allow|request(?:ed)?)\s+computer\s+use\b/i;
const BRING_TO_FRONT_PATTERN = /bring\s+.*to\s+(?:the\s+)?front|bring[_\s-]+to[_\s-]+front|activate\s+window/i;
const SENSITIVE_VERB_PATTERN = /\b(send|buy|purchase|pay|checkout|delete|remove|submit)\b/i;
const SITE_TARGET_PATTERN = /^https?:\/\/|^[a-z0-9-]+(?:\.[a-z0-9-]+)+(?::\d+)?(?:\/|$)/i;

// The description of the same card, from the desk or from computer_use.request, which adds the agent's purpose. A card
// that says more (an expiry, a single call) does not match and stays as the host wrote it.
const CUA_HOST_APP_DETAIL_PATTERN =
  /^GOAT's computer use wants to read and control ([^\n]+) for this conversation\.(?:\nPurpose: ([^\n]+)\n| )Approve: this run only\. Always allow this session: [^\n]+$/;

/** The host's own description in the interface language, with the agent's purpose as it wrote it. */
function computerUseAppDetail(reason: string): string {
  const [, app, purpose] = CUA_HOST_APP_DETAIL_PATTERN.exec(reason) ?? [];
  if (!app) return reason;
  const detail = webT("cua.approvalDock.appDetail", { app });
  return purpose ? detail + "\n" + purpose : detail;
}

/** The app's name on a card: "Finder" from the host's title, else the id the request names. */
function computerUseAppName(r: Goat2OpenRequest): string {
  const app = r.computerUseApp?.app?.trim() ?? "";
  if (!app || !r.requestId.startsWith("cua_")) return app;
  return CUA_HOST_APP_TITLE_PATTERN.exec(r.summary.trim())?.[1]?.trim() || app;
}

function extractComputerUseTarget(r: Goat2OpenRequest): { readonly target: string; readonly isAppTarget: boolean } | null {
  const structured = computerUseAppName(r);
  if (structured) return { target: structured, isAppTarget: true };
  const fromSummary = CUA_SUMMARY_APP_PATTERN.exec(r.summary.trim())?.[1]?.trim();
  if (fromSummary) return { target: fromSummary, isAppTarget: true };
  const fromContext = r.context ? CUA_CONTEXT_APP_PATTERN.exec(r.context)?.[1]?.trim() : undefined;
  if (fromContext) return { target: fromContext, isAppTarget: true };
  if (
    r.requestId.startsWith("cua_") ||
    CUA_APPROVAL_TEXT_PATTERN.test(r.summary.trim()) ||
    (r.context ? CUA_APPROVAL_TEXT_PATTERN.test(r.context.trim()) : false)
  ) {
    return { target: webT("cua.target.desktop"), isAppTarget: true };
  }
  return null;
}

export function knownOptions(
  options: ReadonlyArray<{ readonly decision: string; readonly label: string }>,
  allowed: ReadonlySet<string> = KNOWN_APPROVAL_DECISIONS,
): ReadonlyArray<ProviderApprovalOption> {
  const known = options.filter((o) => allowed.has(o.decision)) as unknown as ReadonlyArray<ProviderApprovalOption>;
  return known.length > 0 ? known : [{ decision: "cancel", label: webT("dock.approval.dismiss") }];
}

function question(q: {
  id: string;
  header: string;
  question: string;
  options: ReadonlyArray<{ label: string; description: string; value?: string; preview?: string }>;
  multiSelect?: boolean;
  allowCustomAnswer?: boolean;
  initialAnswer?: string;
  required?: boolean;
}): ThreadUserInputQuestion {
  return {
    ...q,
    options: q.options.map((o) => ({ ...o })),
    multiSelect: q.multiSelect ?? false,
  } as ThreadUserInputQuestion;
}

function extractMissingPermissions(text: string): string | null {
  const waylandPortal = /wayland[_\s-]*portal|(?:xdg[-_\s]*)?desktop\s+portal|screen\s+sharing\s+portal/i.test(text);
  const atSpi = /\bat[\s_-]*spi\b|toolkit-accessibility/i.test(text);
  const uacSecureDesktop = /uac[_\s-]*secure[_\s-]*desktop|secure[\s_-]+desktop|\buac\b/i.test(text);
  const session0 = /\bsession[\s_-]*0\b/i.test(text);
  const uiaHelper = /uia[_\s-]*helper|cua-driver-uia|\bui\s+automation\b/i.test(text);
  const nonMacParts: string[] = [];
  if (waylandPortal) nonMacParts.push(webT("cua.permissionName.waylandPortal"));
  if (atSpi) nonMacParts.push(webT("cua.permissionName.atSpi"));
  if (uacSecureDesktop) nonMacParts.push(webT("cua.permissionName.uacSecureDesktop"));
  if (session0) nonMacParts.push(webT("cua.permissionName.session0"));
  if (uiaHelper) nonMacParts.push(webT("cua.permissionName.uiaHelper"));
  if (nonMacParts.length > 0) return nonMacParts.join(", ");

  const accessibility = /accessibility/i.test(text);
  const screenRecording = /screen\s*(?:&|and)?\s*(?:system\s+audio\s+)?recording|screen\s*capture/i.test(text);
  if (accessibility && screenRecording) return webT("cua.permissionName.accessibilityAndScreenRecording");
  if (accessibility) return webT("cua.permissionName.accessibility");
  if (screenRecording) return webT("cua.permissionName.screenRecording");
  return null;
}

function classifyComputerUseCategory(input: {
  readonly requestKind: string;
  readonly hasAppField: boolean;
  readonly target: string;
  readonly prompt: string | undefined;
  readonly reason: string | undefined;
  readonly summary: string;
}): ComputerUseApprovalCategory {
  if (input.requestKind === "computer_use_site") return "site";
  if (input.requestKind === "computer_use_sensitive") return "sensitive_action";
  if (input.requestKind === "computer_use_bring_to_front") return "bring_to_front";
  const combined = `${input.prompt ?? ""} ${input.reason ?? ""} ${input.summary}`;
  if (BRING_TO_FRONT_PATTERN.test(combined)) return "bring_to_front";
  if (!input.hasAppField && SITE_TARGET_PATTERN.test(input.target)) return "site";
  return "app";
}

function extractSensitiveActionLabel(prompt: string | undefined, reason: string | undefined): string | null {
  const source = (prompt ?? reason ?? "").trim();
  if (!source) return null;
  const match = SENSITIVE_VERB_PATTERN.exec(source);
  if (!match) return null;
  return source.length <= 64 ? source : match[1] ?? null;
}

function buildComputerUseApprovalMeta(
  r: Goat2OpenRequest,
  a: {
    readonly requestKind: string;
    readonly prompt?: string;
    readonly reason?: string;
    readonly options?: ReadonlyArray<{ readonly decision: string; readonly label: string }>;
  },
  inferredTarget?: { readonly target: string; readonly isAppTarget: boolean } | null,
): ComputerUseApprovalMeta | null {
  const appName = computerUseAppName(r);
  const isCuaKind = CUA_APPROVAL_KINDS.has(a.requestKind);
  const resolvedInferred = inferredTarget === undefined ? extractComputerUseTarget(r) : inferredTarget;
  if (!appName && !isCuaKind && !resolvedInferred) return null;

  const target = appName || (isCuaKind ? a.prompt?.trim() : undefined) || resolvedInferred?.target || a.prompt?.trim() || r.summary.trim() || webT("cua.target.desktop");
  const hasAppField =
    appName.length > 0 ||
    a.requestKind === "computer_use_app" ||
    resolvedInferred?.isAppTarget === true;
  const category = classifyComputerUseCategory({
    requestKind: a.requestKind,
    hasAppField,
    target,
    prompt: a.prompt,
    reason: a.reason,
    summary: r.summary,
  });

  const actionLabel =
    category === "sensitive_action"
      ? extractSensitiveActionLabel(a.prompt, a.reason)
      : null;

  const offered = a.options && a.options.length > 0 ? a.options.map((o) => o.decision) : null;
  // Host actor.rs accepts Accept | AcceptForSession | Decline | Cancel for RequestKind::Approval;
  // only send acceptAlways when the engine/item explicitly offered it in options.
  const hasAcceptAlways = offered ? offered.includes("acceptAlways") : false;
  const hasAcceptForSession = offered ? offered.includes("acceptForSession") : true;
  const allowAlways = r.codeCellApproval
    ? false
    : offered !== null
      ? hasAcceptAlways || hasAcceptForSession
      : category !== "sensitive_action";
  const acceptAlwaysDecision: "acceptAlways" | "acceptForSession" = hasAcceptAlways
    ? "acceptAlways"
    : "acceptForSession";

  const detail =
    a.reason && a.reason.trim().length > 0 && a.reason.trim() !== target
      ? r.computerUseApp && r.requestId.startsWith("cua_")
        ? computerUseAppDetail(a.reason.trim())
        : a.reason.trim()
      : null;

  const rawInputMode = (r as { readonly inputMode?: unknown }).inputMode;
  const inputMode: "background" | "foreground_only" | "mixed" | null =
    rawInputMode === "background" || rawInputMode === "foreground_only" || rawInputMode === "mixed"
      ? rawInputMode
      : null;

  return {
    requestId: r.requestId,
    category,
    target,
    actionLabel,
    detail,
    allowAlways,
    acceptAlwaysDecision,
    ...(inputMode !== null ? { inputMode } : {}),
  };
}

interface FixedChoiceRequest {
  readonly requestId: RuntimeRequestId;
  readonly createdAt: string;
  readonly summary: string;
  readonly context?: string | null | undefined;
}

const summaryWithContext = ({ summary, context }: FixedChoiceRequest): string =>
  context?.trim() ? summary + "\n\n" + context.trim() : summary;

/** A resend hold's two answers, for the dock and the inbox. The host refuses cancel for it, so it is not dismissible. A message
 * kept from an AI account for its Google Workspace data says so: no engine failed. */
export function resendUserInput(request: FixedChoiceRequest): ThreadPendingUserInput {
  const kept = workspaceRefusalOfText(request.context) !== null;
  return {
    requestId: request.requestId,
    createdAt: request.createdAt,
    questions: [
      question({
        id: RESEND_QUESTION_ID,
        header: webT(kept ? "dock.resend.workspaceHeader" : "dock.resend.header"),
        question: kept ? localizeHostError(request.context ?? "") : summaryWithContext(request),
        options: [
          { label: webT("dock.resend.resend"), value: RESEND_LABEL, description: webT("dock.resend.resendDescription") },
          { label: webT("dock.resend.drop"), value: DROP_LABEL, description: webT("dock.resend.dropDescription") },
        ],
        allowCustomAnswer: false,
      }),
    ],
    responseCapability: "live",
    dismissible: false,
  };
}

/** The outcome a resend hold's chosen option sends, or null when neither option is chosen. */
export function resendOutcome(chosen: unknown): { readonly outcome: "resend" | "dropped" } | null {
  return chosen === RESEND_LABEL ? { outcome: "resend" } : chosen === DROP_LABEL ? { outcome: "dropped" } : null;
}

/** A sign-in's accept and cancel, for the dock and the inbox. */
export function signinUserInput(request: FixedChoiceRequest): ThreadPendingUserInput {
  return {
    requestId: request.requestId,
    createdAt: request.createdAt,
    questions: [
      question({
        id: SIGNIN_QUESTION_ID,
        header: webT("dock.signin.header"),
        question: summaryWithContext(request),
        options: [
          { label: webT("dock.signin.continue"), value: SIGNIN_ACCEPT_LABEL, description: webT("dock.signin.acceptDescription") },
          { label: webT("dock.signin.cancel"), value: SIGNIN_CANCEL_LABEL, description: webT("dock.signin.cancelDescription") },
        ],
        allowCustomAnswer: false,
      }),
    ],
    responseCapability: "live",
    dismissible: true,
  };
}

/**
 * An itemId names an item, which can be on an older page. Without one there never was an item to wait for. A question that
 * a restart reopened, or that carries its own questions, is answered by those and never by its summary.
 */
const isSummaryQuestion = (r: Goat2OpenRequest): boolean =>
  (r.itemId === null || r.itemId === undefined) && r.responseMode !== "message" && !r.restartQuestions?.length;

export function dockRequests(
  open: ReadonlyArray<Goat2OpenRequest>,
  items: Readonly<Record<string, TurnItem>>,
  settings: { readonly decisionFreeText?: boolean } = {},
): Goat2DockRequests {
  const approvals: ThreadPendingApproval[] = [];
  const userInputs: ThreadPendingUserInput[] = [];
  const computerUseApprovals = new Map<string, ComputerUseApprovalMeta>();
  const computerUsePermissions: ComputerUsePermissionDockItem[] = [];
  const computerUseResumes: ComputerUseResumeDockItem[] = [];
  const decisionOptionIds = new Map<string, ReadonlyMap<string, string>>();
  const decisionFreeText = new Set<string>();
  const decisionRequiredProfiles = new Map<string, string>();
  const codeCellApprovals = new Map<string, CodeCellApprovalMeta>();
  const resendRequests = new Set<string>();
  const signinRequests = new Set<string>();
  const secretRequests = new Map<string, Goat2DockSecretEntry>();
  const handoffRequests = new Map<string, Goat2DockHandoffEntry>();
  const summaryQuestions = new Set<string>();
  const unloaded = new Set<string>();

  // Shown and declinable, never approved: the end of a command can be what matters.
  const incompleteApproval = (request: Omit<ThreadPendingApproval, "responseCapability" | "options">): ThreadPendingApproval => ({
    ...request,
    options: [{ decision: "decline", label: webT("dock.approval.option.decline") }],
    responseCapability: "live",
    supportsFeedback: false,
  });

  const notLoaded = (requestId: RuntimeRequestId, createdAt: string, header: string, summary: string) => {
    unloaded.add(requestId);
    userInputs.push({
      requestId,
      createdAt,
      questions: [
        question({
          id: `unloaded:${requestId}`,
          header,
          question: summary,
          options: [],
          allowCustomAnswer: false,
        }),
      ],
      responseCapability: "not_resumable",
      dismissible: true,
    });
  };

  for (const r of open) {
    // Usage limits are recovery notices, not questions requiring an answer.
    if (r.kind === "usage_limit") continue;
    const requestId = RuntimeRequestId.make(r.requestId);
    const createdAt = r.at ?? "";
    const item = r.item ?? items[r.requestId];

    if (CUA_PERMISSION_REQUEST_KINDS.has(r.kind)) {
      const combined = `${r.summary} ${r.context ?? ""}`;
      computerUsePermissions.push({
        requestId,
        createdAt,
        missingPermissions: extractMissingPermissions(combined),
        helperUnreachable: HELPER_UNREACHABLE_PATTERN.test(combined),
        detail: r.context?.trim() || null,
      });
      continue;
    }

    if (r.kind === "approval") {
      const a = item && isKnownTurnItem(item) && item.type === "approval_request" ? item : null;
      if (!a) {
        const directText = `${r.summary} ${r.context ?? ""}`;
        const codeCellMeta = r.codeCellApproval;
        if (r.computerUseApp?.app?.trim()) {
          if (codeCellMeta) {
            codeCellApprovals.set(r.requestId, codeCellMeta);
          }
          const cuaMeta = buildComputerUseApprovalMeta(r, {
            requestKind: "computer_use_app",
            prompt: r.summary,
            ...(r.context ? { reason: r.context } : {}),
          });
          if (cuaMeta) {
            computerUseApprovals.set(r.requestId, cuaMeta);
            approvals.push({
              requestId,
              requestKind: "command" as ProviderRequestKind,
              createdAt,
              detail: r.summary,
              ...(r.context ? { reason: r.context } : {}),
              options: codeCellMeta ? defaultSingleCallApprovalOptions() : defaultApprovalOptions(),
              responseCapability: "live",
              supportsFeedback: false,
            });
            continue;
          }
        }
        if (r.requestId.startsWith("cua_") && CUA_HUMAN_PAUSE_PATTERN.test(directText)) {
          computerUseResumes.push({
            requestId,
            createdAt,
            summary: r.summary.trim() || webT("cua.resumeDock.headline"),
            detail: r.context?.trim() || null,
          });
          continue;
        }
        if (r.requestId.startsWith("cua_") && CUA_PERMISSION_TEXT_PATTERN.test(directText)) {
          computerUsePermissions.push({
            requestId,
            createdAt,
            missingPermissions: extractMissingPermissions(directText),
            helperUnreachable: HELPER_UNREACHABLE_PATTERN.test(directText),
            detail: r.context?.trim() || null,
          });
          continue;
        }
        // Item-less approval (itemId is null/omitted, e.g. MCP computer_use.request / computer_use.update /
        // request.ask(approval)): no TurnItem exists in older pages, so dock directly as a live approval
        // instead of flattening into an unanswerable "not_resumable" user-input card with 0 buttons.
        if (r.itemId === null || r.itemId === undefined) {
          if (codeCellMeta) {
            codeCellApprovals.set(r.requestId, codeCellMeta);
          }
          const inferredCua = extractComputerUseTarget(r);
          if (inferredCua) {
            const detailText =
              r.context?.trim() ||
              (r.summary.trim() && r.summary.trim() !== inferredCua.target ? r.summary.trim() : undefined);
            const cuaMeta = buildComputerUseApprovalMeta(
              r,
              {
                requestKind: "computer_use_app",
                prompt: inferredCua.target,
                ...(detailText ? { reason: detailText } : {}),
              },
              inferredCua,
            );
            if (cuaMeta) {
              computerUseApprovals.set(r.requestId, cuaMeta);
            }
          }
          const asked = computerUseApprovals.has(r.requestId) ? { text: r.summary, note: r.context, cut: false } : askText(r.summary, r.context);
          const shown = { requestId, requestKind: "permission" as ProviderRequestKind, createdAt, detail: asked.text, ...(asked.note ? { reason: asked.note } : {}) };
          if (asked.cut) {
            approvals.push(incompleteApproval({ ...shown, incomplete: "cut" }));
            continue;
          }
          approvals.push({
            ...shown,
            options: codeCellMeta ? defaultSingleCallApprovalOptions() : defaultApprovalOptions(),
            responseCapability: "live",
            supportsFeedback: false,
          });
          continue;
        }
        unloaded.add(r.requestId);
        approvals.push(incompleteApproval({ requestId, requestKind: "permission" as ProviderRequestKind, createdAt, detail: r.summary, ...(r.context ? { reason: r.context } : {}), incomplete: "loadable" }));
        continue;
      }
      const permCombined = `${r.summary} ${a.prompt ?? ""} ${a.reason ?? ""}`;
      if (r.requestId.startsWith("cua_") && CUA_HUMAN_PAUSE_PATTERN.test(permCombined)) {
        computerUseResumes.push({
          requestId,
          createdAt,
          summary: r.summary.trim() || a.prompt?.trim() || webT("cua.resumeDock.headline"),
          detail: a.reason?.trim() || r.context?.trim() || null,
        });
        continue;
      }
      if (a.requestKind === "permission" && CUA_PERMISSION_TEXT_PATTERN.test(permCombined)) {
        computerUsePermissions.push({
          requestId,
          createdAt,
          missingPermissions: extractMissingPermissions(permCombined),
          helperUnreachable: HELPER_UNREACHABLE_PATTERN.test(permCombined),
          detail: a.reason?.trim() || null,
        });
        continue;
      }
      const cuaMeta = buildComputerUseApprovalMeta(r, a);
      if (cuaMeta) {
        computerUseApprovals.set(r.requestId, cuaMeta);
      }
      // Without a prompt the summary is all that says what is asked. Codex names only the kind there, as the card does.
      const asked = cuaMeta || a.prompt?.trim() ? null : askText(r.summary, r.context);
      const askedText = asked ? (asked.text.trim() === a.requestKind ? "" : asked.text.trim()) : a.prompt;
      const reason = a.reason || asked?.note;
      const isItemCut = !cuaMeta && [a.prompt, a.reason].some(textWasCut);
      if (isItemCut || asked?.cut) {
        const canLoad = isItemCut && r.itemId && ![a.prompt, a.reason].some(textEndsInEngine);
        approvals.push(incompleteApproval({ requestId, requestKind: a.requestKind as ProviderRequestKind, createdAt, detail: askedText ?? "", ...(reason ? { reason } : {}), incomplete: canLoad ? "loadable" : "cut" }));
        continue;
      }
      const codeCellMeta = r.codeCellApproval;
      if (codeCellMeta) {
        codeCellApprovals.set(r.requestId, codeCellMeta);
      }
      const options =
        Array.isArray(a.options) && a.options.length > 0
          ? knownOptions(a.options, codeCellMeta ? SINGLE_CALL_APPROVAL_DECISIONS : KNOWN_APPROVAL_DECISIONS)
          : codeCellMeta
            ? defaultSingleCallApprovalOptions()
            : defaultApprovalOptions();
      approvals.push({
        requestId,
        requestKind: a.requestKind as ProviderRequestKind,
        createdAt,
        ...(askedText ? { detail: askedText } : {}),
        ...(reason ? { reason } : {}),
        // Only decisions this client knows are offered: a newer one is never sent. If the engine offered only newer
        // ones, the person can still dismiss (cancel), never approve something the engine did not offer.
        // Code Mode (`goat_run`) approvals strip session/always decisions so approval applies to 1 call only.
        options,
        responseCapability: "live",
        supportsFeedback: false,
      });
    } else if (r.kind === "question") {
      const q = item && isKnownTurnItem(item) && item.type === "user_input_request" ? item : null;
      if (!q && !item && isSummaryQuestion(r)) {
        summaryQuestions.add(r.requestId);
        userInputs.push({
          requestId,
          createdAt,
          questions: [
            question({
              id: r.requestId,
              header: webT("dock.question.header"),
              question: summaryWithContext({ requestId, createdAt, summary: r.summary, context: r.context }),
              options: [],
              allowCustomAnswer: true,
            }),
          ],
          responseCapability: "live",
          dismissible: true,
        });
        continue;
      }
      if (!q) {
        notLoaded(requestId, createdAt, webT("dock.question.header"), r.summary);
        continue;
      }
      userInputs.push({
        requestId,
        createdAt,
        questions: q.questions.map(question),
        responseCapability: "live",
        dismissible: true,
        ...(r.responseMode === "message" ? { responseMode: "message" as const } : {}),
        ...(r.resumedAfterRestart ? { resumedAfterRestart: true } : {}),
      });
    } else if (r.kind === "decision") {
      const options = r.options ?? [];
      const requiredProfile =
        typeof r.requiredProfile === "string" && r.requiredProfile.trim().length > 0
          ? r.requiredProfile.trim()
          : null;
      if (requiredProfile) {
        decisionRequiredProfiles.set(r.requestId, requiredProfile);
      }
      decisionOptionIds.set(r.requestId, new Map(options.map((o) => [o.id, o.id])));
      const freeText = settings.decisionFreeText === true;
      if (freeText) decisionFreeText.add(r.requestId);
      userInputs.push({
        requestId,
        createdAt,
        questions: [
          question({
            id: DECISION_QUESTION_ID,
            header: requiredProfile
              ? webT("dock.decision.headerProfile", { profile: requiredProfile })
              : webT("dock.decision.header"),
            question: r.context ? `${r.summary}\n\n${r.context}` : r.summary,
            // The option id is the answer (v1 option value), so two options with one label stay apart.
            options: options.map((o) => ({
              label: o.label,
              value: o.id,
              description:
                o.id === r.recommended
                  ? webT("dock.decision.recommended", { consequence: o.consequence })
                  : o.consequence,
            })),
            allowCustomAnswer: freeText,
          }),
        ],
        responseCapability: "live",
        dismissible: true,
      });
    } else if (r.kind === "resend") {
      resendRequests.add(r.requestId);
      userInputs.push(resendUserInput({ requestId, createdAt, summary: r.summary, context: r.context }));
    } else if (r.kind === "signin") {
      signinRequests.add(r.requestId);
      userInputs.push(signinUserInput({ requestId, createdAt, summary: r.summary, context: r.context }));
    } else if (r.kind === "secret") {
      if (!r.secret) {
        notLoaded(requestId, createdAt, webT("dock.secret.header"), r.summary);
        continue;
      }
      secretRequests.set(r.requestId, { request: r, secret: r.secret });
      userInputs.push({
        requestId,
        createdAt,
        questions: [
          question({
            id: SECRET_QUESTION_ID,
            header: webT("dock.secret.header"),
            question: r.secret.label.trim() || r.summary,
            options: [],
            allowCustomAnswer: false,
          }),
        ],
        responseCapability: "live",
        dismissible: true,
      });
    } else if (r.kind === "handoff") {
      if (!r.handoff) {
        notLoaded(requestId, createdAt, webT("dock.handoff.header"), r.summary);
        continue;
      }
      handoffRequests.set(r.requestId, { request: r, handoff: r.handoff });
      userInputs.push({
        requestId,
        createdAt,
        questions: [
          question({
            id: HANDOFF_QUESTION_ID,
            header: webT("dock.handoff.header"),
            question: r.handoff.title.trim() || r.summary,
            options: [],
            allowCustomAnswer: false,
          }),
        ],
        responseCapability: "live",
        dismissible: true,
      });
    } else {
      // A request kind from a newer host: shown with its summary, can only be dismissed (cancel), never answered.
      notLoaded(requestId, createdAt, webT("dock.request.header"), r.summary);
    }
  }
  return {
    approvals,
    userInputs,
    computerUseApprovals,
    computerUsePermissions,
    computerUseResumes,
    decisionOptionIds,
    decisionFreeText,
    decisionRequiredProfiles,
    codeCellApprovals,
    resendRequests,
    signinRequests,
    secretRequests,
    handoffRequests,
    summaryQuestions,
    unloaded,
  };
}

export type Goat2Resolve =
  | { readonly outcome: "answered"; readonly answers: Record<string, string | string[]>; readonly text?: string }
  | { readonly outcome: "answered"; readonly text: string }
  | { readonly outcome: "decided"; readonly optionId: string }
  | { readonly outcome: "resend" | "dropped" }
  | { readonly outcome: "accept" | "cancel" };

/**
 * The resolve_request body for v1's built answers (buildPendingUserInputAnswers), or null if a decision's choice is
 * unknown. A decision that takes typed answers sends the person's own words as answered + text: the dock passes its
 * drafts, so typed words are words even when they equal an option id; without drafts (the inbox's built answers) an
 * answer that is not an option id is the person's words.
 */
export function resolveBody(
  requestId: string,
  answers: Record<string, unknown>,
  dock: Goat2DockRequests,
  drafts?: Readonly<Record<string, { readonly customAnswer?: string | undefined } | undefined>>,
): Goat2Resolve | null {
  if (dock.unloaded.has(requestId)) return null;
  // Secret requests (including decline) are handled exclusively via answer_secret_request, never resolve_request.
  if (dock.secretRequests.has(requestId)) return null;
  // Handoffs resolve directly via accept / cancel outcomes, never through resolve_request.answers.
  if (dock.handoffRequests.has(requestId)) return null;
  if (dock.signinRequests.has(requestId)) {
    // Sign-in requests never carry answers in resolve_request (actor.rs writes answers to the thread log
    // and passes answers: None to the engine). Only explicit accept/cancel confirmation is permitted.
    const chosen = answers[SIGNIN_QUESTION_ID];
    if (chosen === SIGNIN_ACCEPT_LABEL) return { outcome: "accept" };
    if (chosen === SIGNIN_CANCEL_LABEL) return { outcome: "cancel" };
    return null;
  }
  if (dock.resendRequests.has(requestId)) {
    return resendOutcome(answers[RESEND_QUESTION_ID]);
  }
  if (dock.summaryQuestions.has(requestId)) {
    // The host hands the text to the agent. The answers go with it because a thread on an older machine refuses text alone.
    const words = answers[requestId];
    return typeof words === "string" && words.trim().length > 0 ? { outcome: "answered", text: words, answers: { [requestId]: words } } : null;
  }
  const decision = dock.decisionOptionIds.get(requestId);
  if (decision) {
    const freeText = dock.decisionFreeText.has(requestId);
    const typedDraft = drafts?.[DECISION_QUESTION_ID]?.customAnswer?.trim() ?? "";
    if (freeText && typedDraft.length > 0) return { outcome: "answered", text: typedDraft };
    const chosen = answers[DECISION_QUESTION_ID];
    const optionId = typeof chosen === "string" ? decision.get(chosen) : undefined;
    if (optionId) return { outcome: "decided", optionId };
    const typed = drafts === undefined && typeof chosen === "string" ? chosen.trim() : "";
    return freeText && typed.length > 0 ? { outcome: "answered", text: typed } : null;
  }
  const out: Record<string, string | string[]> = {};
  for (const [k, v] of Object.entries(answers)) {
    if (typeof v === "string" || (Array.isArray(v) && v.every((x) => typeof x === "string"))) {
      out[k] = v as string | string[];
    }
  }
  return { outcome: "answered", answers: out };
}
