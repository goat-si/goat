// Routines of one or more computers as one store (#7636): each computer's scheduled tasks are read and changed there
// (host_status remoteRoutines). Two computers can use the same task id, so another computer's routine carries its node id in
// front; a change finds its computer by it and sends the computer's own id.
import "../../i18n/groups/settingsRoutines.ts";
import type { HostClient } from "../../host/client.ts";
import { remoteRoutinesClient } from "../../host/remoteBotsClient.ts";
import { webT } from "../../i18n/index.ts";
import { routineBotOptions } from "./botOptions.ts";
import { createHostRoutinesStore } from "./hostAdapter.ts";
import type {
  RoutineBotOption,
  RoutineComputer,
  RoutineComputerStatus,
  RoutineEntry,
  RoutinesListResult,
  RoutinesMutationResult,
  RoutinesStorePort,
} from "./types.ts";

/** How long the page waits for one computer before it shows the others without it. */
export const COMPUTER_ANSWER_MS = 12_000;

/** What the page says instead of a list when a computer is not connected. */
export function unreachableText(computer: RoutineComputer): string {
  return webT(
    computer.state === "switched_off" ? "settings.routines.computers.switchedOff" : "settings.routines.computers.offline",
    { machine: computer.name },
  );
}

/** What the page says when this computer's own host is too old to ask `name`. */
export const homeOutdatedText = (name: string): string => webT("settings.routines.computers.homeOutdated", { machine: name });

/** The client that reaches one computer's routines. */
export function computerRoutinesClient(client: HostClient, computer: RoutineComputer): HostClient {
  return computer.isLocal ? client : remoteRoutinesClient(client, computer.ref);
}

function withinAnswerTime<T>(asked: Promise<T>, late: () => T): Promise<T> {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => resolve(late()), COMPUTER_ANSWER_MS);
    asked.then(resolve, reject).finally(() => clearTimeout(timer));
  });
}

/** One computer's list, or why there is none. An offline computer is asked nothing. */
export async function readComputerRoutines(client: HostClient, computer: RoutineComputer): Promise<RoutinesListResult> {
  if (!computer.online) return { ok: false, kind: "disconnected", message: unreachableText(computer) };
  const asked = createHostRoutinesStore(computerRoutinesClient(client, computer)).listRoutines();
  return computer.isLocal ? asked : withinAnswerTime<RoutinesListResult>(asked, () => (
    { ok: false, kind: "error", message: webT("settings.routines.computers.noAnswer", { machine: computer.name }) }
  ));
}

async function readBots(client: HostClient, computer: RoutineComputer): Promise<readonly RoutineBotOption[] | null> {
  if (computer.isLocal) return null;
  if (!computer.online) return [];
  // Without its bots a routine still shows; its owner then reads as another thread.
  const result = await withinAnswerTime(client.command({ type: "list_bots", machine: computer.ref }).catch(() => null), () => null);
  const bots = result?.ok ? result.value?.bots ?? [] : [];
  return routineBotOptions(Object.fromEntries(bots.map((bot) => [bot.botId, bot])));
}

const idOn = (computer: RoutineComputer, id: string) => (computer.isLocal ? id : computer.nodeId + "/" + id);

/** The store of `computers`: one, or all of them in the given order. */
export function createComputersRoutinesStore(client: HostClient, computers: readonly RoutineComputer[]): RoutinesStorePort {
  const stores = new Map(computers.map((computer) => [computer.nodeId, createHostRoutinesStore(computerRoutinesClient(client, computer))]));
  const local = computers.find((computer) => computer.isLocal);
  const tag = (computer: RoutineComputer, routine: RoutineEntry): RoutineEntry => ({
    ...routine,
    id: idOn(computer, routine.id),
    computer,
    ...(!computer.isLocal && routine.schedule.type === "webhook"
      ? { schedule: { ...routine.schedule, webhookUrlUnavailableReason: webT("settings.routines.computers.webhookThere", { machine: computer.name }) } }
      : {}),
  });
  const tagged = (computer: RoutineComputer, result: RoutinesMutationResult<RoutineEntry>): RoutinesMutationResult<RoutineEntry> =>
    result.ok && result.routine ? { ...result, routine: tag(computer, result.routine) } : result;
  /** The computer a routine is on, its store and the id it has there. */
  const owner = (id: string) => {
    const remote = computers.find((computer) => !computer.isLocal && id.startsWith(computer.nodeId + "/"));
    const computer = remote ?? local;
    const store = computer && stores.get(computer.nodeId);
    return computer && store ? { computer, store, id: remote ? id.slice(remote.nodeId.length + 1) : id } : null;
  };
  const gone = () => ({ ok: false as const, code: "not_found" as const, message: webT("settings.routines.error.updateFailed") });

  return {
    async listRoutines() {
      const answers = await Promise.all(computers.map(async (computer) => {
        const [result, bots] = await Promise.all([
          readComputerRoutines(client, computer).catch((error: unknown): RoutinesListResult => ({
            ok: false, kind: "error", ...(error instanceof Error ? { message: error.message } : {}),
          })),
          readBots(client, computer),
        ]);
        return { computer, result, bots };
      }));
      // Nothing answered: the page says why instead of showing an empty list.
      const first = answers[0];
      if (first && !answers.some((answer) => answer.result.ok)) return first.result;
      const statuses: RoutineComputerStatus[] = answers.map(({ computer, result, bots }) => ({
        computer,
        bots,
        problem: result.ok ? null : result.message ?? webT("settings.routines.computers.noAnswer", { machine: computer.name }),
      }));
      const localAnswer = answers.find((answer) => answer.computer.isLocal)?.result;
      return {
        ok: true,
        routines: answers.flatMap(({ computer, result }) => (result.ok ? result.routines.map((routine) => tag(computer, routine)) : [])),
        ...(localAnswer?.ok && localAnswer.timeZone ? { timeZone: localAnswer.timeZone } : {}),
        computers: statuses,
      };
    },
    async createRoutine({ computerId, ...input }) {
      // A named computer that is not here is refused: another one would run the routine where nobody asked for it.
      const computer = computerId === undefined ? local ?? computers[0] : computers.find((item) => item.nodeId === computerId);
      const store = computer && stores.get(computer.nodeId);
      if (!computer || !store) return { ok: false, code: "not_found", message: webT("settings.routines.error.createFailed") };
      return tagged(computer, await store.createRoutine(input));
    },
    async updateRoutine(id, input) {
      const on = owner(id);
      return on ? tagged(on.computer, await on.store.updateRoutine(on.id, input)) : gone();
    },
    async setRoutineEnabled(id, enabled) {
      const on = owner(id);
      return on ? tagged(on.computer, await on.store.setRoutineEnabled(on.id, enabled)) : gone();
    },
    async runRoutineNow(id) {
      const on = owner(id);
      return on ? tagged(on.computer, await on.store.runRoutineNow(on.id)) : gone();
    },
    async deleteRoutine(id) {
      const on = owner(id);
      return on ? on.store.deleteRoutine(on.id) : gone();
    },
    async testGateScript(id, input) {
      const on = owner(id);
      return (await on?.store.testGateScript?.(on.id, input)) ?? gone();
    },
    async rotateWebhookSecret(id) {
      const on = owner(id);
      return (await on?.store.rotateWebhookSecret?.(on.id)) ?? gone();
    },
    async replaceWebhookSigningSecret(id, secret, schedule) {
      const on = owner(id);
      const result = await on?.store.replaceWebhookSigningSecret?.(on.id, secret, schedule);
      return on && result ? tagged(on.computer, result) : gone();
    },
    async setWebhookCaptureMode(id, captureMode, schedule) {
      const on = owner(id);
      const result = await on?.store.setWebhookCaptureMode?.(on.id, captureMode, schedule);
      return on && result ? tagged(on.computer, result) : gone();
    },
    async sendWebhookTestEvent(id) {
      const on = owner(id);
      return (await on?.store.sendWebhookTestEvent?.(on.id)) ?? gone();
    },
    async listWebhookDeliveries(id, limit) {
      const on = owner(id);
      return (await on?.store.listWebhookDeliveries?.(on.id, limit)) ?? gone();
    },
    async getWebhookDelivery(id, deliveryId) {
      const on = owner(id);
      return (await on?.store.getWebhookDelivery?.(on.id, deliveryId)) ?? gone();
    },
    async replayWebhookDelivery(id, deliveryId) {
      const on = owner(id);
      return (await on?.store.replayWebhookDelivery?.(on.id, deliveryId)) ?? gone();
    },
  };
}
