// The session's stand-ins, shared by its test files: one place keeps the mocks every file needs.
import { act, useLayoutEffect } from "react";
import { createRoot, type Root } from "react-dom/client";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import {
  resolveGoatBotHomeSelection,
  type GoatBotEnvironmentInput,
} from "@goat2/client-runtime/goatBot";
import {
  type BotProfile,
  EnvironmentId,
  type ChannelTaskId,
  ProjectId,
  ThreadId,
  type ChannelBotRef,
} from "@goat2/contracts";
import * as Option from "effect/Option";
import { vi } from "vite-plus/test";

const harness = vi.hoisted(() => ({
  environments: [] as ReadonlyArray<GoatBotEnvironmentInput>,
  botRef: null as ChannelBotRef | null,
  loaded: true,
  poolRoute: undefined as unknown,
  pickedEnvironmentId: null as EnvironmentId | null,
  account: null as string | null,
  prefsLoading: false,
  permitted: true,
  sessionState: null as AsyncResult.AsyncResult<unknown, unknown> | null,
  supportsTaskThreads: false,
  configMissing: false,
  /** Whether the host takes input tied to a task (a GOAT 2 host does not). */
  taskScopedIngest: true,
  listedTaskIds: [] as ReadonlyArray<string>,
  /** A computer's work list per bot ("env/main", "env/scout"); a missing key is not read yet. */
  lists: {} as Record<string, ReadonlyArray<string>>,
  /** When true, missing list keys simulate an in-flight reconnect query (waiting: true). */
  listPending: false,
  run: vi.fn(),
  save: vi.fn(),
  items: [] as ReadonlyArray<unknown>,
  itemReads: [] as Array<string | null>,
  /** The real GOAT Bot timeline hold per thread, fed the raw items as the store's atom is. */
  holds: new Map<string | null, (next: never) => unknown>(),
  /** Where the conversation's history stands, as the thread store reports it. */
  historyStatus: "live" as string,
  /** The error the thread store keeps for the conversation's stream, or null. */
  historyError: null as unknown,
  openAsks: false,
  workerShell: null as object | null,
  shellReads: [] as Array<string | null>,
  upload: vi.fn(),
  transfer: vi.fn(),
  verify: vi.fn(),
  release: vi.fn(async (_attachments: ReadonlyArray<unknown>) => {}),
  key: vi.fn(() => "request"),
  refresh: vi.fn(),
  /** The computer's connection when a test replaces it (a new generation), and the main bot's shell. */
  connection: null as unknown,
  botShell: null as object | null,
  shellLive: false,
}));
vi.mock("expo-file-system", () => ({
  File: class {
    constructor(readonly uri: string) {}
    upload(url: string, options: unknown) {
      return harness.transfer(this.uri, url, options);
    }
  },
  Paths: { document: { uri: "file:///documents" } },
  UploadType: { BINARY_CONTENT: 0 },
}));
const preparedConnection = Symbol("prepared connection");
vi.mock("@goat2/client-runtime/state/attachments", async (original) => ({
  ...(await original<typeof import("@goat2/client-runtime/state/attachments")>()),
  runAttachmentUploadCycle: harness.upload,
  verifyPersistedAttachmentUpload: harness.verify,
}));
vi.mock("../../state/assets", () => ({ assetEnvironment: { createUrl: {} } }));
vi.mock("../../state/attachments", () => ({
  attachmentEnvironment: { createUploadUrl: {}, remove: {} },
}));
vi.mock("../../state/session", () => ({
  readEnvironmentScope: () => true,
  environmentSession: {
    preparedConnectionValueAtom: () => preparedConnection,
    sessionStateAtom: () => sessionStateAtom,
  },
}));
vi.mock("../../state/use-composer-drafts", () => ({
  releaseUnusedComposerAttachmentFiles: harness.release,
}));
const connection = AsyncResult.success({ phase: "connected", generation: 1 });
vi.mock("@effect/atom-react", () => ({
  useAtomValue: (atom: Atom.Atom<unknown>) =>
    atom === permissionAtom
      ? harness.permitted
      : atom === taskIngestAtom
        ? harness.taskScopedIngest
        : atom === sessionStateAtom
          ? (harness.sessionState ?? defaultSessionState)
          : atom === connectionAtom
            ? (harness.connection ?? connection)
            : atom === historyStatusAtom
              ? harness.historyStatus
              : atom === historyErrorAtom
                ? harness.historyError
                : listAnswer(threadsAtoms.get(atom as Atom.Atom<unknown>)),
  useAtomSet: () => harness.save,
  useAtomRefresh: () => harness.refresh,
}));
vi.mock("@goat2/client-runtime/state/runtime", () => ({
  runAtomCommand: harness.run,
  squashAtomCommandFailure: () => new Error("failed"),
}));
vi.mock("../../connection/catalog", () => ({
  environmentCatalog: { stateAtom: () => connectionAtom },
}));
vi.mock("../../state/atom-registry", () => ({
  get appAtomRegistry() {
    return registry;
  },
}));
// One stand-in detail atom for every worker ref, so a test can play the screen that loads it.
vi.mock("../../state/threads", () => ({
  environmentThreadDetails: {
    threadAtom: () => detailAtom,
    statusAtom: () => historyStatusAtom,
    errorAtom: () => historyErrorAtom,
  },
}));
vi.mock("../../state/channels", () => ({
  readPoolBot: "readPoolBot",
  channelEnvironment: {
    ensureBot: { permissionAtom: () => permissionAtom },
    ingest: {
      permissionAtom: (_environmentId: string, input?: { taskId?: string }) =>
        input?.taskId === undefined ? permissionAtom : taskIngestAtom,
    },
    listBotThreads: (target: { environmentId: string; input: { botId?: string } }) =>
      threadsAtomFor(`${target.environmentId}/${target.input.botId ?? "main"}`),
  },
}));
vi.mock("../../state/preferences", () => ({ updateMobilePreferencesAtom: {} }));
vi.mock("../../state/use-thread-detail", async () => {
  const { createGoatBotTimelineHold } = await import("@goat2/client-runtime/state/threads");
  const empty = [] as const;
  return {
    useThreadVisibleTurnItems: (target: { threadId: string | null }) => {
      harness.itemReads.push(target.threadId);
      return harness.items;
    },
    useGoatBotTimelineVisibleTurnItems: (target: { threadId: string | null }) => {
      harness.itemReads.push(target.threadId);
      // The real detail hook selects a constant empty atom when no conversation is authorized.
      if (target.threadId === null) return empty;
      let hold = harness.holds.get(target.threadId);
      if (hold === undefined) {
        hold = createGoatBotTimelineHold() as (next: never) => unknown;
        harness.holds.set(target.threadId, hold);
      }
      return hold(harness.items as never);
    },
  };
});
vi.mock("../../state/entities", () => ({
  useThreadShell: (ref: { threadId: string } | null) => {
    harness.shellReads.push(ref?.threadId ?? null);
    if (ref?.threadId === "bot" && harness.botShell !== null) return harness.botShell;
    return ref?.threadId === "worker-1" && harness.workerShell !== null
      ? { source: harness.workerShell }
      : null;
  },
  useServerConfigs: () =>
    new Map(
      (harness.configMissing ? [] : harness.environments).map(({ environmentId }) => [
        environmentId,
        {
          environment: {
            capabilities: {
              goatBotTaskThreads: harness.supportsTaskThreads,
              goatBotOpenAsks: harness.openAsks,
            },
          },
        },
      ]),
    ),
}));
vi.mock("../../state/shell", () => ({
  useEnvironmentShellReadiness: () => ({ status: harness.shellLive ? "live" : "loading" }),
}));
vi.mock("../../lib/uuid", () => ({ uuidv4: () => harness.key() }));
vi.mock("./useMobileGoatBotHomeMode", () => ({
  useMobileGoatBotHomeMode: () => ({
    ...harness,
    home: resolveGoatBotHomeSelection(harness.environments, harness.botRef),
  }),
}));
import { useMobileGoatBotSession } from "./useMobileGoatBotSession";

const permissionAtom = Atom.make(true);
const taskIngestAtom = Atom.make(true);
const defaultSessionState = AsyncResult.success({ scopes: ["orchestration.operate"] });
const sessionStateAtom = Atom.make<unknown>(defaultSessionState);
const connectionAtom = Atom.make(connection);
const detailAtom = Atom.make<unknown>(null);
const historyStatusAtom = Atom.make<unknown>("live");
const historyErrorAtom = Atom.make<unknown>(null);
const threadsAtoms = new Map<Atom.Atom<unknown>, string>();
const threadsByScope = new Map<string, Atom.Atom<unknown>>();
function threadsAtomFor(scope: string) {
  let atom = threadsByScope.get(scope);
  if (!atom) {
    atom = Atom.make<unknown>(AsyncResult.initial());
    threadsByScope.set(scope, atom);
    threadsAtoms.set(atom, scope);
  }
  return atom;
}
// One answer per list, as the query keeps its value until the list changes.
const answers = new WeakMap<ReadonlyArray<string>, unknown>();
function rowsOf(ids: ReadonlyArray<string>) {
  const answer =
    answers.get(ids) ??
    AsyncResult.success({ rows: ids.map((taskId) => ({ kind: "task", task: { taskId } })) });
  answers.set(ids, answer);
  return answer;
}
/** A scope's own list when a test sets one; otherwise listedTaskIds, unread while empty. */
function listAnswer(scope: string | undefined) {
  if (scope === undefined) return AsyncResult.initial(false);
  const own = harness.lists[scope];
  if (own !== undefined) return rowsOf(own);
  return harness.listedTaskIds.length > 0
    ? rowsOf(harness.listedTaskIds)
    : AsyncResult.initial(harness.listPending);
}
const registry = Object.assign(AtomRegistry.make(), {
  get: (atom: unknown) =>
    atom === preparedConnection ? Option.some({ httpBaseUrl: "https://example.test" }) : connection,
});
let root: Root | null = null;
/** The session as the last render returned it, and the task and member the next render asks for. */
export const view = {
  session: undefined as unknown as ReturnType<typeof useMobileGoatBotSession>,
  taskId: undefined as ChannelTaskId | null | undefined,
  member: null as BotProfile | null,
  main: null as BotProfile | null,
  directRoster: undefined as { refreshing: boolean; isCurrent: () => boolean } | undefined,
  /** A chat tab (#4246) the screen shows instead of the bot's session thread. */
  chatThreadId: null as ThreadId | null,
  /** Whether the chat is focused, and its route with the owner of a sheet straight above it. */
  visible: true,
  ownSheet: null as { routeKey: string; coveringOwner: string | null } | null,
};
function Consumer() {
  const value = useMobileGoatBotSession(
    view.visible, view.taskId, view.member, view.chatThreadId, view.main, view.directRoster, view.ownSheet,
  );
  // oxlint-disable-next-line goat/react-effect-budget -- Hands the committed session to the test.
  useLayoutEffect(() => {
    view.session = value;
  }, [value]);
  return null;
}
export async function render() {
  const mounted = (root ??= createRoot(document.createElement("div")));
  await act(async () => {
    mounted.render(<Consumer />);
  });
}
export function environment(id: string, connected = true): GoatBotEnvironmentInput {
  return {
    environmentId: EnvironmentId.make(id),
    label: id,
    connected,
    primary: false,
    supportsChannelLedger: true,
  };
}
export function bot(environmentId: EnvironmentId): ChannelBotRef {
  return { environmentId, projectId: ProjectId.make("project"), threadId: ThreadId.make("bot") };
}
/** Every test starts here: no computers, no bot, nothing listed. */
export function setupSession() {
  view.taskId = undefined;
  view.member = null;
  view.main = null;
  view.directRoster = undefined;
  harness.poolRoute = undefined;
  harness.pickedEnvironmentId = null;
  harness.account = null;
  view.chatThreadId = null;
  view.visible = true;
  view.ownSheet = null;
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  threadsAtoms.clear();
  threadsByScope.clear();
  harness.environments = [];
  harness.botRef = null;
  harness.loaded = true;
  harness.prefsLoading = false;
  harness.permitted = true;
  harness.sessionState = AsyncResult.success({ authenticated: true, permissions: ["orchestration:read", "orchestration:operate"] });
  harness.supportsTaskThreads = harness.openAsks = false;
  harness.configMissing = false;
  harness.taskScopedIngest = true;
  harness.listedTaskIds = [];
  harness.lists = {};
  harness.listPending = false;
  harness.items = [];
  harness.itemReads.length = 0;
  harness.holds.clear();
  harness.historyStatus = "live";
  harness.historyError = null;
  harness.shellReads.length = 0;
  harness.workerShell = null;
  harness.connection = null;
  harness.botShell = null;
  harness.shellLive = false;
  harness.refresh.mockReset();
  harness.save.mockReset();
  harness.upload.mockReset();
  harness.transfer.mockReset();
  harness.verify.mockReset();
  harness.release.mockReset().mockResolvedValue(undefined);
  harness.key.mockReset().mockReturnValue("request");
  harness.run.mockReset().mockImplementation(async (_registry, command, { environmentId }) => ({
    _tag: "Success",
    value: command === "readPoolBot" ? { bot: bot(environmentId), waitingCount: 0 } : bot(environmentId),
  }));
}
export async function unmountSession() {
  await act(async () => root?.unmount());
  root = null;
}
export { harness, registry, detailAtom };
