// Which computers' routines the page shows (#7636): the Settings computer picker with this page's words, the store behind
// the choice, and, for an empty computer, the ones that do have routines.
import { useState, useSyncExternalStore } from "react";
import type { HostClient } from "../../host/client.ts";
import { useWebT } from "../../i18n/index.ts";
import { SettingsScopeSentence, useSettingsMachineScope } from "../settingsScope.tsx";
import type { ResolvedSettingsMachineScope } from "../settingsScopeContext.ts";
import { createComputersRoutinesStore, homeOutdatedText, readComputerRoutines } from "./computerRoutines.ts";
import type { RoutineComputer, RoutinesStorePort } from "./types.ts";

/** The page's view of the choice; null when only this computer's routines can be shown. */
export interface RoutinesScope {
  /** The one computer shown, or null for all of them. */
  readonly computer: RoutineComputer | null;
  readonly computers: readonly RoutineComputer[];
  readonly select: (nodeId: string | null) => void;
  readonly client: HostClient;
}

/** The chosen computer is not known yet: the page waits instead of showing another computer's list first. Nothing can be
 * changed meanwhile, because a page without a list offers no change. */
export function waitingRoutinesStore(client: HostClient): RoutinesStorePort {
  const never = () => new Promise<never>(() => {});
  return {
    listRoutines: () => (client.getSnapshot().connection === "open" ? never() : Promise.resolve({ ok: false, kind: "disconnected" })),
    createRoutine: never,
    updateRoutine: never,
    setRoutineEnabled: never,
    runRoutineNow: never,
    deleteRoutine: never,
  };
}

function shownComputers(scope: ResolvedSettingsMachineScope): readonly RoutineComputer[] {
  if (scope.kind === "all") return scope.machines;
  return scope.kind === "environment" && scope.machine ? [scope.machine] : [];
}

function storeFor(client: HostClient, scope: ResolvedSettingsMachineScope, reachesOthers: boolean): RoutinesStorePort {
  if (scope.kind === "loading") return waitingRoutinesStore(client);
  const unavailable = (message: string): RoutinesStorePort =>
    ({ ...waitingRoutinesStore(client), listRoutines: () => Promise.resolve({ ok: false, kind: "unavailable", message }) });
  if (scope.kind === "unavailable") return unavailable(scope.message);
  if (!reachesOthers) return unavailable(homeOutdatedText(scope.label));
  return createComputersRoutinesStore(client, shownComputers(scope));
}

/** Changes when the choice, a name or a connection does, so the page reads again exactly then. */
const scopeSignature = (scope: ResolvedSettingsMachineScope): string =>
  [scope.kind, ...shownComputers(scope).map((computer) => [computer.nodeId, computer.name, computer.state].join(" "))].join("|");

/** `reachesOthers` false: this computer's older host cannot ask the chosen one, so the page says that and keeps the
 * choice; showing this computer's routines under another one's name would let a click change the wrong ones. */
export function useRoutinesScope(
  client: HostClient,
  reachesOthers: boolean,
): { readonly store: RoutinesStorePort | null; readonly scope: RoutinesScope | null } {
  const ctx = useSettingsMachineScope();
  if (!ctx) throw new Error("useRoutinesScope needs a SettingsScopeProvider");
  const signature = scopeSignature(ctx.scope) + (reachesOthers ? "" : "|here only");
  const [bound, setBound] = useState(() => ({ client, signature, store: storeFor(client, ctx.scope, reachesOthers) }));
  let active = bound;
  if (bound.client !== client || bound.signature !== signature) {
    active = { client, signature, store: storeFor(client, ctx.scope, reachesOthers) };
    setBound(active);
  }
  // One computer in the fleet, or the only one an older host can ask, and it is this one: the page as it always was.
  const onlyHere = ctx.scope.kind === "environment" && ctx.scope.isLocal && (!ctx.visible || !reachesOthers);
  if (onlyHere) return { store: null, scope: null };
  return {
    store: active.store,
    scope: {
      computer: ctx.scope.kind === "environment" ? ctx.scope.machine : null,
      computers: ctx.machines,
      select: ctx.selectMachine,
      client,
    },
  };
}

export function RoutinesComputerPicker() {
  const webT = useWebT();
  return (
    <SettingsScopeSentence
      compact
      words={{
        sentence: webT("settings.routines.computers.shown"),
        all: webT("settings.routines.computers.all"),
        local: webT("settings.routines.computers.this"),
      }}
    />
  );
}

export interface RoutinesElsewhere {
  readonly computer: RoutineComputer;
  readonly count: number;
}

interface ElsewhereWatch {
  readonly subscribe: (onChange: () => void) => () => void;
  readonly read: () => readonly RoutinesElsewhere[];
}

const NOWHERE: readonly RoutinesElsewhere[] = [];

/** Asks each of `others` once, when the page starts to look, and keeps those with routines in the fleet's order. */
function watchElsewhere(client: HostClient | undefined, others: readonly RoutineComputer[]): ElsewhereWatch {
  const counts = new Map<string, number>();
  const watchers = new Set<() => void>();
  let found = NOWHERE;
  let asked = false;
  const ask = (from: HostClient) => {
    asked = true;
    for (const computer of others) {
      void readComputerRoutines(from, computer).then((result) => {
        if (!result.ok || result.routines.length === 0) return;
        counts.set(computer.nodeId, result.routines.length);
        found = others.flatMap((item) => { const count = counts.get(item.nodeId); return count ? [{ computer: item, count }] : []; });
        for (const changed of watchers) changed();
      }, () => {});
    }
  };
  return {
    subscribe(onChange) {
      watchers.add(onChange);
      if (client && !asked) ask(client);
      return () => { watchers.delete(onChange); };
    },
    read: () => found,
  };
}

/** The other connected computers that have routines, asked only while `scope` shows one computer without any. */
export function useRoutinesElsewhere(scope: RoutinesScope | null, empty: boolean): readonly RoutinesElsewhere[] {
  const others = empty && scope?.computer ? scope.computers.filter((item) => item.online && item.nodeId !== scope.computer?.nodeId) : [];
  const key = others.map((item) => item.nodeId + " " + item.name).join("|");
  const client = scope?.client;
  const [bound, setBound] = useState(() => ({ client, key, watch: watchElsewhere(client, others) }));
  let active = bound;
  if (bound.client !== client || bound.key !== key) {
    active = { client, key, watch: watchElsewhere(client, others) };
    setBound(active);
  }
  return useSyncExternalStore(active.watch.subscribe, active.watch.read, () => NOWHERE);
}
