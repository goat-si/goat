import { useSyncExternalStore } from "react";
import { useHostSelector } from "../host/HostProvider.tsx";
import { webT } from "../i18n/index.ts";
import type { HostClient } from "../host/client.ts";
import { readWelcomeSettings, watchWelcomeSettings, type WelcomeSettings } from "../onboarding/welcomeSettings.ts";
import { readFreshIdentityObserved, watchFreshIdentityObserved } from "../onboarding/freshIdentitySignal.ts";
import type { Selection } from "../providers/defaultSelection.ts";

type State = { kind: "loading" | "legacy" | "needs-choice" | "preference" | "saving" | "ready" | "error"; error?: string; selected?: Selection; canChoose?: boolean; offline?: boolean };
const LEGACY: State = { kind: "legacy" };
type WelcomeBotModel = State & { canRetry: boolean; retry: () => void; choose: (selection: Selection) => Promise<boolean>; release: () => void; isBlocked: () => boolean };
const stores = new WeakMap<HostClient, Map<string, ReturnType<typeof createStore>>>();

// Remembers across reloads that this main bot still owes a model choice, so a send typed before the settings read
// answers cannot leave with the host's bootstrap model (the J0 gate no longer covers the composer after naming).
const pendingChoiceKey = (botId: string) => `goat2.welcome.pendingChoice:${botId}`;
function readPendingChoice(botId: string): boolean {
  try { return window.localStorage.getItem(pendingChoiceKey(botId)) === "1"; } catch { return false; }
}
function writePendingChoice(botId: string, pending: boolean): void {
  try {
    if (pending) window.localStorage.setItem(pendingChoiceKey(botId), "1");
    else window.localStorage.removeItem(pendingChoiceKey(botId));
  } catch { /* storage unavailable: the settings read still decides once it answers */ }
}

// A single store per client and bot keeps Settings and Bot Home behind the same pending update.
function createStore(client: HostClient, botId: string) {
  let state: State = { kind: "loading" };
  let settings: WelcomeSettings | null = null;
  let personChosen = false;
  let started = false;
  // A host without client settings cannot store the welcome state: a fresh (unnamed) machine still asks for a pick.
  let unsupported = false;
  // A connected read that failed is real uncertainty: keep holding sends until a read answers.
  let readFailed = false;
  let lastConnection: string | null = null;
  let priorState: State = LEGACY;
  let revision = 0;
  let settingsRevision = 0;
  const listeners = new Set<() => void>();
  const publish = (next: State) => { state = next; for (const listener of listeners) listener(); };
  const choose = async (selection: Selection) => {
    if (state.kind === "saving") return false;
    const mine = ++revision;
    publish({ kind: "saving", selected: selection });
    try {
      const result = await client.command({ type: "update_bot", botId, defaultModelSelection: selection });
      if (mine !== revision) return false;
      if (!result.ok) { publish({ kind: "error", error: result.error?.message ?? webT("modelChip.error.changeFailed"), canChoose: true }); return false; }
      personChosen = true;
      writePendingChoice(botId, false);
      if (settings) settings = { ...settings, mainBotModelChosenByPerson: true };
      publish({ kind: "ready", selected: result.value?.bot?.defaultModelSelection ?? selection });
      return true;
    } catch (error) {
      if (mine === revision) publish({ kind: "error", error: error instanceof Error ? error.message : webT("modelChip.error.changeFailed"), canChoose: true });
      return false;
    }
  };
  const accept = (value: WelcomeSettings) => {
    settingsRevision += 1;
    unsupported = false;
    readFailed = false;
    if (personChosen && value.mainBotModelChosenByPerson !== true) { if (state.kind === "loading") publish(priorState); return; }
    settings = value;
    if (value.mainBotModelChosenByPerson === true) personChosen = true;
    if (state.kind === "saving") return;
    if ((!value.onboardingStartedAt && !value.onboardingCompletedAt && !readFreshIdentityObserved(client)) || value.mainBotModelChosenByPerson === true) { writePendingChoice(botId, false); publish(LEGACY); return; }
    writePendingChoice(botId, true);
    if (value.mainBotModelChosenByPerson !== false) { publish({ kind: "error", error: webT("modelChip.error.changeFailed") }); return; }
    if (!value.defaultModelSelection) { publish({ kind: "needs-choice", canChoose: true }); return; }
    publish({ kind: "preference", selected: value.defaultModelSelection, canChoose: true });
  };
  const withoutSettings = (): State => readFreshIdentityObserved(client) && !personChosen ? { kind: "needs-choice", canChoose: true } : LEGACY;
  const read = () => {
    const before = ++settingsRevision;
    if (state.kind !== "saving") { priorState = state; publish({ kind: "loading" }); }
    void readWelcomeSettings(client).then((result) => {
      if (before !== settingsRevision) return;
      if (result.ok) accept(result.value);
      else {
        unsupported = result.unsupported;
        readFailed = !result.unsupported;
        if (state.kind !== "saving") publish(result.unsupported ? withoutSettings() : { kind: "error", error: result.error });
      }
    }).catch((error: unknown) => {
      if (before !== settingsRevision) return;
      readFailed = true;
      if (state.kind !== "saving") publish({ kind: "error", error: error instanceof Error ? error.message : webT("modelChip.error.changeFailed") });
    });
  };
  const retry = () => { if (lastConnection === "open" && state.kind === "error" && !state.canChoose) read(); };
  const start = (connection: string) => {
    if (!started) {
      started = true;
      watchWelcomeSettings(client, accept);
      watchFreshIdentityObserved(client, () => {
        if (state.kind === "saving") return;
        if (settings) accept(settings);
        else if (unsupported && (state.kind === "legacy" || state.kind === "needs-choice")) publish(withoutSettings());
        else if (readFreshIdentityObserved(client) && state.kind === "legacy") publish({ kind: "error", error: webT("modelChip.error.changeFailed") });
        else publish(state);
      });
    }
    const was = lastConnection;
    lastConnection = connection;
    if (connection !== "open") {
      if (was === null || state.kind === "loading") {
        settingsRevision += 1;
        publish({ kind: "error", error: webT("settings.bot.offline"), offline: true });
      }
      return;
    }
    if (was === "open") return;
    read();
  };

  const subscriptions = new Map<string, (listener: () => void) => () => void>();
  const subscribeFor = (connection: string) => {
    let subscribe = subscriptions.get(connection);
    if (!subscribe) {
      subscribe = (listener) => { listeners.add(listener); start(connection); return () => { listeners.delete(listener); }; };
      subscriptions.set(connection, subscribe);
    }
    return subscribe;
  };
  // Send-first cold start: before the first settings answer (loading, or not connected yet) the main bot only holds a
  // send when something already says this person is mid-welcome (an unnamed machine, or settings that need a choice).
  const mayNeedChoice = () => readFailed || readFreshIdentityObserved(client) || (!personChosen && settings === null && readPendingChoice(botId)) || (!personChosen && settings !== null && settings.mainBotModelChosenByPerson !== true && Boolean(settings.onboardingStartedAt || settings.onboardingCompletedAt));
  const get = () => (state.kind === "loading" || (state.kind === "error" && state.offline === true)) && !mayNeedChoice() ? LEGACY : state;
  const release = () => publish(LEGACY);
  // One object per (state, eligible, connection): BotChat's pending rows depend on it, so a new object per render rebuilt
  // them on every render.
  let lastView: { state: State; eligible: boolean; connection: string; value: WelcomeBotModel } | null = null;
  const view = (current: State, eligible: boolean, connection: string): WelcomeBotModel => {
    if (lastView && lastView.state === current && lastView.eligible === eligible && lastView.connection === connection) return lastView.value;
    const value = { ...current, canRetry: eligible && connection === "open" && current.kind === "error" && !current.canChoose, retry, choose, release, isBlocked: () => eligible && get().kind !== "legacy" && get().kind !== "ready" };
    lastView = { state: current, eligible, connection, value };
    return value;
  };
  return { get, subscribeFor, choose, retry, release, view };
}

const subscribeInert = () => () => {};
const getInert = () => LEGACY;

export function useWelcomeBotModel(client: HostClient, botId: string, eligible: boolean) {
  let byBot = stores.get(client);
  if (!byBot) { byBot = new Map(); stores.set(client, byBot); }
  let store = byBot.get(botId);
  if (!store) { store = createStore(client, botId); byBot.set(botId, store); }
  const connection = useHostSelector((snapshot) => snapshot.connection, Object.is);
  const get = eligible ? store.get : getInert;
  const state = useSyncExternalStore(eligible ? store.subscribeFor(connection) : subscribeInert, get, get);
  return store.view(state, eligible, connection);
}
