// Send with a cloud account chosen: the check, then the start, the handoff dialog or the panel that says what is missing.
import type { CloudAgentRepoTarget, CloudAgentSessionState } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { webT } from "../i18n/index.ts";
import { readNewThreadDraft } from "../newThreadDraft.ts";
import { toastManager } from "../components/ui/toast";
import { isAnotherStart, startCloudSession, type CloudAnswer } from "./cloudAgentClient.ts";
import { runCloudCheck, startDecision } from "./cloudCheck.ts";
import { openCloudDialog } from "./cloudDialogs.ts";
import { changeCloudChoices, changeCloudDraft, readCloudDraft, resetCloudDraft } from "./cloudDraftStore.ts";
import { loadCloudAccounts, readCloudAccounts } from "./cloudOverviews.ts";
import { cloudProviderMeta } from "./cloudProviders.ts";
import { keepCloudSession, refreshCloudSessions, rememberHolder } from "./cloudSessions.ts";
import { choiceGone, CLOUD_PROMPT_MAX, currentChoices, limitCents, limitLost, spawnInput, type CloudChoices } from "./cloudSpawn.ts";
import { capabilitiesOf, type CloudTarget } from "./cloudTargets.ts";
import { draftCheckout } from "./draftCheckout.ts";
import "../i18n/groups/cloudAgents.ts";

export interface ComposerCloudStart {
  readonly text: string;
  /** Files and references of the draft. They stay on this machine, so a cloud start cannot take them. */
  readonly attachments: number;
  readonly references: number;
}
/** message null: the panel or the dialog says it. */
export type ComposerCloudResult = { readonly sent: true } | { readonly sent: false; readonly message: string | null };

const held = (message: string | null): ComposerCloudResult => ({ sent: false, message });
/** The panel says what is missing, next to where a person can change it. */
const inPanel = (message: string | null, patch: { readonly openStart?: boolean } = {}): ComposerCloudResult => {
  changeCloudDraft({ ...patch, panelOpen: true });
  return held(message);
};

/** Why this text cannot go to a provider's cloud, or null. */
export function promptBlock(text: string): string | null {
  if (text.includes("[secret:")) return webT("cloudAgents.start.noSecrets");
  return [...text].length > CLOUD_PROMPT_MAX ? webT("cloudAgents.start.tooLong") : null;
}

export function startRequest(client: HostClient, input: { readonly target: CloudTarget; readonly prompt: string; readonly repos: ReadonlyArray<CloudAgentRepoTarget>; readonly choices: CloudChoices }) {
  return spawnInput({ ...input, capabilities: capabilitiesOf(readCloudAccounts(client), input.target) });
}

export const limitMessage = (target: CloudTarget): string => webT("cloudAgents.limit.unsupported", { provider: cloudProviderMeta(target.providerId).label });

export const choiceGoneMessage = (target: CloudTarget): string => webT("cloudAgents.option.choiceGone", { provider: cloudProviderMeta(target.providerId).label });

/** Starts the session and shows it. Every way to start one ends here. */
export async function startAndShow(client: HostClient, input: Parameters<typeof startRequest>[1]): Promise<CloudAnswer<CloudAgentSessionState>> {
  if (limitLost(input.choices, capabilitiesOf(readCloudAccounts(client), input.target))) {
    return { ok: false, reason: "limit_unsupported", message: limitMessage(input.target), outcome: "refused", judged: false };
  }
  // The accounts may have been read again since the last look, so this is asked right before the request is made.
  if (choiceGone(input.choices, capabilitiesOf(readCloudAccounts(client), input.target))) {
    return { ok: false, reason: "choice_gone", message: choiceGoneMessage(input.target), outcome: "refused", judged: false };
  }
  const answer = await startCloudSession(client, startRequest(client, input), input.target.machine);
  if (!answer.ok) {
    // The host may list the session as unknown. The sidebar shows it, so a person can look before starting another.
    if (answer.outcome !== "refused") void refreshCloudSessions(client);
    return answer;
  }
  rememberHolder(input.target.machine);
  keepCloudSession(client, input.target.machine, answer.value);
  toastManager.add({
    type: "success",
    title: webT("cloudAgents.start.started", { provider: cloudProviderMeta(input.target.providerId).label }),
    actionProps: {
      children: webT("cloudAgents.session.open"),
      onClick: () => openCloudDialog({ kind: "session", client, id: answer.value.id, machine: input.target.machine }),
    },
  });
  return answer;
}

/** Stops a start whose model or effort is gone. The composer names what is left, so the next Send is a choice. The open panel would cover
 *  the message. */
function stopForGoneChoice(client: HostClient, target: CloudTarget, choices: CloudChoices): ComposerCloudResult | null {
  const can = capabilitiesOf(readCloudAccounts(client), target);
  if (!choiceGone(choices, can)) return null;
  const { model, effort } = currentChoices(choices, can);
  changeCloudChoices({ model, effort });
  changeCloudDraft({ panelOpen: false });
  return held(choiceGoneMessage(target));
}

export async function startCloudFromComposer(client: HostClient, input: ComposerCloudStart): Promise<ComposerCloudResult> {
  const { target } = readCloudDraft();
  if (!target) return held(null);
  if (input.attachments > 0 || input.references > 0) return held(webT("cloudAgents.start.textOnly"));
  const refused = promptBlock(input.text);
  if (refused) return held(refused);
  // The account may have changed since the panel was open: a stale choice of machine never goes out (spawnInput), and one of model or
  // effort stops the start.
  await loadCloudAccounts(client, target.machine);
  const { choices } = readCloudDraft();
  if (limitLost(choices, capabilitiesOf(readCloudAccounts(client), target))) return inPanel(limitMessage(target));
  if (limitCents(choices.limit) === "invalid") return inPanel(webT("cloudAgents.limit.invalid"));
  const early = stopForGoneChoice(client, target, choices);
  if (early) return early;
  const checkout = draftCheckout(readNewThreadDraft());
  const check = checkout && !readCloudDraft().withoutRepository ? await runCloudCheck(client, target, checkout) : null;
  const draft = readCloudDraft();
  // While the check ran, the person may have picked something else. Nothing goes out for a choice they left.
  if (draft.target !== target || draft.choices !== choices) return held(null);
  // Another reader of the accounts may have learned of other models meanwhile.
  const late = stopForGoneChoice(client, target, choices);
  if (late) return late;
  const decision = startDecision(checkout, check, draft);
  if (decision.kind === "panel") return inPanel(null);
  if (decision.kind === "handoff" && checkout) {
    const started = await new Promise<boolean>((done) => openCloudDialog({
      kind: "handoff", client,
      request: { checkout, target, choices, prompt: input.text, title: "", thread: null, without: decision.skippable ? decision.repo : null, done },
    }));
    if (started) resetCloudDraft();
    return started ? { sent: true } : held(null);
  }
  const start = { target, prompt: input.text, repos: decision.kind === "start" ? decision.repos : [], choices };
  if (isAnotherStart(startRequest(client, start), target.machine)) return inPanel(null, { openStart: true });
  const answer = await startAndShow(client, start);
  if (!answer.ok) return held(answer.outcome === "refused" ? answer.message : webT("cloudAgents.start.unknown"));
  resetCloudDraft();
  return { sent: true };
}
