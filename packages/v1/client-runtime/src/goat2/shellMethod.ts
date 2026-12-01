import {
  ORCHESTRATION_V2_WS_METHODS,
  type OrchestrationProjectShell,
  type OrchestrationV2Command,
  type OrchestrationV2GetTurnItemInput,
  type OrchestrationV2ShellStreamItem,
  type OrchestrationV2SubscribeShellInput,
  type OrchestrationV2SubscribeThreadInput,
  type OrchestrationV2ThreadForkInput,
  type OrchestrationV2ThreadShell,
} from "@goat/contracts";
import type { DecisionItem, Project, ThreadCard } from "@goat2/contracts-rs";
import { Effect, Stream } from "effect";
import { dispatchGoat2Command, forkGoat2Thread, getGoat2TurnItem } from "./commandMethod.ts";
import { registerGoat2DecisionMethods } from "./decisionMethod.ts";
import type { HostFrame } from "./frames.ts";
import { folderProjectIdOf, folderProjectShell, projectThreadShell, realProjectShells } from "./shellProjection.ts";
import { subscribeGoat2Thread } from "./threadMethod.ts";
import { Goat2SubscriptionError, type makeGoat2Wire } from "./wire.ts";

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;
type Signal = { source: "cards" | "projects" | "inbox"; frame: HostFrame } | { source: "projects-refused" | "inbox-refused" | "timeout" };

const dockOf = (inbox: readonly DecisionItem[]) => {
  const docks = new Map<string, string>();
  for (const item of inbox) if (!item.machine && item.status === "open" && item.dock?.requestId) docks.set(item.dock.threadId, item.dock.requestId);
  return docks;
};

/**
 * v1 subscribeShell over GOAT 2 cards (M-B S2b). Cursorless: every subscription starts a fresh cards stream and
 * answers with one authoritative snapshot at the first cards_caught_up (after projects and inbox, or 3 s), then deltas.
 *
 * Sequences are this stream's own counter, not cardSeq: v1's reducer (state/shellReducer.ts:139,238) drops a delta
 * whose sequence is not above the snapshot's, while GOAT 2 republishes a fenced card at the same cardSeq and can send
 * several changes per cardSeq. A snapshot always replaces the shell (state/shell.ts applyItems), so a counter that
 * restarts per subscription is safe. Cursor resume (the next slice) maps its own positions to CardCursor.
 * Each frame costs O(1) cards plus the touched folder project; never a full reprojection.
 * The fold follows GOAT 2 web: apps/web/src/host/store.ts:266-301, client.ts:637-648.
 */
export function subscribeGoat2Shell(wire: Wire, _input: OrchestrationV2SubscribeShellInput): Stream.Stream<OrchestrationV2ShellStreamItem, unknown> {
  return Stream.unwrap(Effect.map(wire.hello, () => {
    const optional = (source: "projects" | "inbox") => wire.subscribe({ type: source === "projects" ? "subscribe_projects" : "subscribe_inbox" }).pipe(
      Stream.map((frame): Signal => ({ source, frame })),
      Stream.catch(error => error instanceof Goat2SubscriptionError
        ? Stream.fromEffect(Effect.logWarning("GOAT 2 " + source + " subscription refused: " + error.message).pipe(Effect.as({ source: source === "projects" ? "projects-refused" as const : "inbox-refused" as const })))
        : Stream.fail(error)),
    );
    const signals = Stream.mergeAll([
      wire.subscribe({ type: "subscribe_cards", after: null }).pipe(Stream.map((frame): Signal => ({ source: "cards", frame }))),
      optional("projects"), optional("inbox"),
      Stream.fromEffect(Effect.sleep("3 seconds").pipe(Effect.as({ source: "timeout" as const }))),
    ], { concurrency: "unbounded" });

    const cards = new Map<string, ThreadCard>();
    const shells = new Map<string, OrchestrationV2ThreadShell>();
    const folders = new Map<string, Map<string, ThreadCard>>();
    const folderShells = new Map<string, OrchestrationProjectShell>();
    let realProjects: Map<string, OrchestrationProjectShell> = new Map();
    let inbox: DecisionItem[] = [];
    let docks = new Map<string, string>();
    let readyProjects = false, readyInbox = false, caughtUp = false, live = false, timedOut = false;
    let sequence = 0;
    const next = () => ++sequence;

    const joinFolder = (card: ThreadCard) => { const id = folderProjectIdOf(card); if (id) { const group = folders.get(id) ?? new Map(); group.set(card.id, card); folders.set(id, group); } return id; };
    const leaveFolder = (card: ThreadCard) => { const id = folderProjectIdOf(card); if (id) { const group = folders.get(id); group?.delete(card.id); if (group?.size === 0) folders.delete(id); } return id; };
    const refreshFolder = (id: string | null, out: OrchestrationV2ShellStreamItem[]) => {
      if (!id) return;
      const group = folders.get(id);
      const shell = group ? folderProjectShell(id, group.values()) : null;
      const before = folderShells.get(id);
      if (shell) {
        folderShells.set(id, shell);
        if (live && JSON.stringify(before) !== JSON.stringify(shell)) out.push({ kind: "project.updated", sequence: next(), project: shell });
      } else if (before) {
        folderShells.delete(id);
        if (live) out.push({ kind: "project.removed", sequence: next(), projectId: before.id });
      }
    };
    // The archive is v1's own bounded query (state/shellReducer.ts:161-177): the live shell only holds active rows,
    // and an archived card leaves it as a removal. The archive list (getArchivedShellSnapshot) is a later slice.
    const reproject = (id: string, out: OrchestrationV2ShellStreamItem[], computed?: OrchestrationV2ThreadShell | null) => {
      const card = cards.get(id);
      const before = shells.get(id);
      const shell = computed !== undefined ? computed : card ? projectThreadShell(card, cards, inbox) : null;
      if (shell) shells.set(id, shell); else shells.delete(id);
      if (!live) return;
      const visible = shell !== null && shell.archivedAt === null;
      const wasVisible = before !== undefined && before.archivedAt === null;
      if (wasVisible && !visible) out.push({ kind: "thread.removed", sequence: next(), location: "active", threadId: before.id });
      if (visible) out.push({ kind: "thread.updated", sequence: next(), location: "active", thread: shell });
    };
    const snapshot = (): OrchestrationV2ShellStreamItem => {
      const threads = [...shells.values()];
      return { kind: "snapshot", snapshot: {
        schemaVersion: 2, snapshotSequence: next(),
        projects: [...realProjects.values(), ...[...folderShells.values()].sort((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0))],
        threads: threads.filter((t) => t.archivedAt === null), archivedThreads: [],
      } };
    };
    // Only cards that project join a folder, so one bad card never takes its folder (and its valid peers) down.
    const rebuild = () => {
      shells.clear(); folders.clear(); folderShells.clear();
      for (const card of cards.values()) {
        const shell = projectThreadShell(card, cards, inbox);
        if (shell) { shells.set(card.id, shell); joinFolder(card); }
      }
      for (const id of folders.keys()) refreshFolder(id, []);
    };

    return signals.pipe(Stream.flatMap(signal => {
      const out: OrchestrationV2ShellStreamItem[] = [];
      if (signal.source === "timeout") timedOut = true;
      else if (signal.source === "projects-refused") readyProjects = true;
      else if (signal.source === "inbox-refused") readyInbox = true;
      else if (signal.source === "projects") {
        if (signal.frame.type !== "projects") return Stream.empty;
        const nextProjects: Map<string, OrchestrationProjectShell> = new Map(realProjectShells(signal.frame.projects as Project[]).map((p) => [p.id, p]));
        if (live) {
          for (const [id, p] of realProjects) if (!nextProjects.has(id)) out.push({ kind: "project.removed", sequence: next(), projectId: p.id });
          for (const [id, p] of nextProjects) if (JSON.stringify(realProjects.get(id)) !== JSON.stringify(p)) out.push({ kind: "project.updated", sequence: next(), project: p });
        }
        realProjects = nextProjects; readyProjects = true;
      } else if (signal.source === "inbox") {
        if (signal.frame.type !== "inbox") return Stream.empty;
        inbox = signal.frame.items; readyInbox = true;
        const nextDocks = dockOf(inbox);
        const touched = new Set<string>();
        for (const [thread, request] of nextDocks) if (docks.get(thread) !== request) touched.add(thread);
        for (const thread of docks.keys()) if (!nextDocks.has(thread)) touched.add(thread);
        docks = nextDocks;
        for (const id of touched) if (cards.has(id)) reproject(id, out);
      } else if ("frame" in signal) {
        const f = signal.frame;
        if (f.type === "cards_reset") {
          if (f.machine) return Stream.empty; // includeRemote is off on the phone router
          cards.clear(); shells.clear(); folders.clear(); folderShells.clear(); caughtUp = false; live = false;
        } else if (f.type === "cards_caught_up") caughtUp = true;
        else if (f.type === "card_changed") {
          if (f.card.machine) return Stream.empty;
          const previous = cards.get(f.card.id);
          if (previous && previous.cardSeq > f.card.cardSeq) return Stream.empty;
          const oldFolder = previous ? leaveFolder(previous) : null;
          cards.set(f.card.id, f.card);
          const shell = projectThreadShell(f.card, cards, inbox);
          const newFolder = shell ? joinFolder(f.card) : null;
          // A new folder project goes out before the thread that names it.
          refreshFolder(newFolder, out);
          reproject(f.card.id, out, shell);
          if (oldFolder !== newFolder) refreshFolder(oldFolder, out);
        } else if (f.type === "card_removed") {
          if (f.machine) return Stream.empty;
          const previous = cards.get(f.threadId);
          if (!previous) return Stream.empty;
          cards.delete(f.threadId);
          reproject(f.threadId, out);
          refreshFolder(leaveFolder(previous), out);
        } else return Stream.empty;
      }
      if (!live && caughtUp && ((readyProjects && readyInbox) || timedOut)) {
        rebuild();
        live = true;
        out.push(snapshot(), { kind: "synchronized" });
      }
      return Stream.fromIterable(out);
    }));
  }));
}

export const registerGoat2Methods = () => ({
  [ORCHESTRATION_V2_WS_METHODS.subscribeShell]: (wire: Wire, input: unknown) =>
    subscribeGoat2Shell(wire, input as OrchestrationV2SubscribeShellInput),
  [ORCHESTRATION_V2_WS_METHODS.subscribeThread]: (wire: Wire, input: unknown) =>
    subscribeGoat2Thread(wire, input as OrchestrationV2SubscribeThreadInput),
  [ORCHESTRATION_V2_WS_METHODS.dispatchCommand]: (wire: Wire, input: unknown) =>
    dispatchGoat2Command(wire, input as OrchestrationV2Command),
  [ORCHESTRATION_V2_WS_METHODS.forkThread]: (wire: Wire, input: unknown) =>
    forkGoat2Thread(wire, input as OrchestrationV2ThreadForkInput),
  [ORCHESTRATION_V2_WS_METHODS.getTurnItem]: (wire: Wire, input: unknown) =>
    getGoat2TurnItem(wire, input as OrchestrationV2GetTurnItemInput),
  ...registerGoat2DecisionMethods(),
});
