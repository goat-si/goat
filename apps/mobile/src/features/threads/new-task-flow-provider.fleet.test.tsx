// Owner P0 2026-12-12: New Thread's "on <machine>" listed only the machines paired to the phone, never the paired
// host's linked Pen 2 fleet. These drive NewTaskFlowProvider with a home host that relays mac-studio and lidge.
import { RegistryContext, useAtomValue } from "@effect/atom-react";
import type { EnvironmentProject } from "@goat2/client-runtime/state/shell";
import { EnvironmentId, ProjectId, type VcsListRefsResult } from "@goat2/contracts";
import * as Cause from "effect/Cause";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import { act, useLayoutEffect } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";
import type { ComposerDraft } from "../../state/use-composer-drafts";

const mocks = vi.hoisted(() => ({
  projects: vi.fn(),
  refs: vi.fn(),
  drafts: vi.fn(),
  snapshot: vi.fn(),
  createDraft: vi.fn(),
  retargetDraft: vi.fn(),
  writeSettings: vi.fn(),
  writeText: vi.fn(),
  alert: vi.fn(),
  registry: vi.fn(),
  readFleetOptions: vi.fn(),
  hold: vi.fn(),
  release: vi.fn(),
  queued: vi.fn(),
  snapshots: { value: [] as unknown[] },
}));
vi.mock("@goat2/client/fleet-interest", () => ({
  getMobileFleetSnapshots: () => mocks.snapshots.value,
  subscribeMobileFleetSnapshots: () => () => {},
  holdMobileMachineInterest: (...args: unknown[]) => {
    mocks.hold(...args);
    return mocks.release;
  },
}));
vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: (command: { fleetOptions?: true }) =>
    command?.fleetOptions ? mocks.readFleetOptions : vi.fn(),
}));
vi.mock("../../state/atom-registry", () => ({
  appAtomRegistry: {
    get: (atom: Atom.Atom<unknown>) => mocks.registry().get(atom),
    set: (atom: Atom.Writable<unknown, unknown>, value: unknown) =>
      mocks.registry().set(atom, value),
  },
}));
const homeConfig = { providers: [{ instanceId: "home-codex" }], scratchWorkspaceRoot: "/scratch" };
vi.mock("../../state/entities", () => ({
  useProjects: mocks.projects,
  useThreadShells: () => [],
  useQuietThreadShells: () => [],
  useEnvironmentServerConfig: () => null,
  useServerConfigs: () => new Map([["home", homeConfig]]),
}));
vi.mock("../../state/vcs", () => ({
  vcsEnvironment: { status: () => Atom.make(AsyncResult.initial(true)), listRefs: mocks.refs },
}));
vi.mock("../../state/projects", () => ({
  projectEnvironment: {
    readFile: () => Atom.make(AsyncResult.initial(true)),
    openScratch: {},
    readMachineNewThreadOptions: { fleetOptions: true },
  },
}));
vi.mock("../../state/session", () => ({
  environmentSession: { sessionStateAtom: () => Atom.make(AsyncResult.initial(true)) },
}));
vi.mock("../../state/presentation", () => ({
  useEnvironmentPresentation: () => ({ isReady: true, presentation: null }),
}));
vi.mock("../../state/orchestration", () => ({ orchestrationEnvironment: {} }));
vi.mock("../../state/threads", () => ({ olderSettledThreads: {}, threadFamilies: {} }));
vi.mock("../../state/pull-requests", () => ({ composerPullRequests: {} }));
vi.mock("../../state/olderSettledShelf", () => ({ useOlderSettledCount: () => 0 }));
vi.mock("../../state/project-grouping", () => ({
  useMobileProjectGroupingSettings: () => ({ sidebarProjectGroupingMode: "none" }),
}));
vi.mock("../../components/ui/Dialog", () => ({ alert: mocks.alert }));
vi.mock("../../state/use-remote-environment-registry", () => ({
  useSavedRemoteConnections: () => ({
    savedConnectionsById: {
      home: { environmentId: "home", environmentLabel: "jun's MacBook Pro" },
      macbookpro2: { environmentId: "macbookpro2", environmentLabel: "macbookpro2" },
    },
  }),
  useRemoteConnectionStatus: () => ({
    connectedEnvironments: [
      { environmentId: "home", environmentLabel: "jun's MacBook Pro", connectionState: "connected" },
    ],
  }),
  setPendingConnectionError: vi.fn(),
}));
vi.mock("../../state/use-model-option-memory", () => ({
  rememberModelOptions: vi.fn(),
  withRememberedModelOptions: (value: unknown) => value,
}));
vi.mock("../../state/use-composer-drafts", () => ({
  composerDraftsLoadedAtom: Atom.make(true),
  useComposerDraft: mocks.drafts,
  getComposerDraftSnapshot: mocks.snapshot,
  createNewTaskDraft: mocks.createDraft,
  retargetNewTaskDraft: mocks.retargetDraft,
  updateComposerDraftSettings: mocks.writeSettings,
  setComposerDraftText: mocks.writeText,
  useStickyComposerModelSelection: () => null,
  isNewTaskDraftKey: (key: string) => key.startsWith("new-task:"),
  clearComposerDraft: vi.fn(),
  appendComposerDraftAttachments: vi.fn(),
  removeComposerDraftAttachment: vi.fn(),
  replaceComposerDraftAttachments: vi.fn(),
  setStickyComposerModelSelection: vi.fn(),
  setComposerDraftContext: vi.fn(),
  scheduleUnusedComposerAttachmentCleanup: vi.fn(),
  isComposerDraftEmpty: (draft: ComposerDraft) =>
    draft.text === "" && draft.attachments.length === 0,
}));
vi.mock("../../lib/useThreadContextHosts", () => ({ useThreadContextHosts: () => new Map() }));
vi.mock("../../state/thread-outbox", () => ({
  flattenQueuedThreadMessages: () => mocks.queued() ?? [],
  threadOutboxManager: { queuedMessagesByThreadKeyAtom: Atom.make({}) },
}));
vi.mock("../../state/use-thread-outbox", () => ({
  holdEditingQueuedMessage: vi.fn(),
  releaseEditingQueuedMessage: vi.fn(),
  useThreadOutboxMessages: () => [],
}));
vi.mock("../../state/pending-task-editor-writes", () => ({
  capturePendingTaskEditorWriteBaseline: vi.fn(),
  flushPendingTaskEditorWrite: vi.fn(async () => true),
}));
vi.mock("../../state/peerLinks", () => ({ useLinkedEnvironments: () => new Map() }));
vi.mock("../../state/project-has-threads", () => ({ useProjectHasThreads: () => false }));
vi.mock("../../state/workspace", () => ({
  useConnectionsReady: () => true,
  useWorkspaceEnvironments: () => [],
}));
vi.mock("../../state/shell", () => ({ useEnvironmentShellReadiness: () => ({}) }));
vi.mock("../../lib/clock", () => ({ useNowMinuteMs: () => 0 }));

import { NewTaskFlowProvider, useNewTaskFlow } from "./new-task-flow-provider";
import {
  clearNewTaskFleetMachineOptions,
  getNewTaskFleetMachineOptions,
} from "./new-task-fleet-machines";
import { remoteMachineKey } from "../../lib/fleetMachineKey";

const HOME = EnvironmentId.make("home");
const MAC_STUDIO = remoteMachineKey(HOME, "mac-studio");
const LIDGE = remoteMachineKey(HOME, "lidge");
const MACMINI = remoteMachineKey(HOME, "macmini");

function project(environment: string, id: string, root: string): EnvironmentProject {
  return {
    environmentId: EnvironmentId.make(environment),
    id: ProjectId.make(id),
    title: root.split("/").at(-1)!,
    workspaceRoot: root,
    repositoryIdentity: null,
    defaultModelSelection: null,
    scripts: [],
    createdAt: "2026-12-01T00:00:00Z",
    updatedAt: "2026-12-01T00:00:00Z",
  };
}

function machine(nodeId: string, state: string, extra: Record<string, unknown> = {}) {
  return { status: { machine: { nodeId, name: nodeId }, state, ...extra } };
}

// The home host's fleet: itself, two online machines, one offline, one hidden, and a machine the phone also pairs with.
const homeFleet = {
  environmentId: "home",
  localNodeId: "home",
  machines: [
    machine("home", "online"),
    machine("mac-studio", "online"),
    machine("lidge", "online", { link: { phase: "idle" } }),
    machine("macmini", "offline"),
    machine("hidden-box", "online", { hidden: true }),
    machine("macbookpro2", "online"),
  ],
};

const remoteProviders = [
  {
    instanceId: "codex",
    driver: "codex",
    enabled: true,
    installed: true,
    auth: { status: "authenticated" },
    models: [{ slug: "gpt-5", name: "GPT-5" }],
  },
];

function setup() {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  vi.clearAllMocks();
  clearNewTaskFleetMachineOptions();
  mocks.snapshots.value = [homeFleet];
  const registry = AtomRegistry.make();
  mocks.registry.mockReturnValue(registry);
  mocks.projects.mockReturnValue([project("home", "home-goat", "/Users/jun/Developer/goat")]);
  mocks.readFleetOptions.mockImplementation(
    async ({ input }: { input: { machine: { nodeId: string } } }) =>
      AsyncResult.success(
        input.machine.nodeId === "mac-studio"
          ? {
              projects: [
                project("ignored", "studio-notes", "/Users/jun/notes"),
                project("ignored", "studio-goat", "/Users/jun/Developer/goat"),
              ],
              providers: remoteProviders,
              addProject: true,
            }
          : {
              projects: [project("ignored", "lidge-dotfiles", "/home/jun/dotfiles")],
              providers: remoteProviders,
              addProject: false,
            },
      ),
  );
  const refs = Atom.family((key: string) =>
    Atom.make(() => {
      const [, input] = JSON.parse(key) as [string, { cwd: string }];
      const result: VcsListRefsResult = {
        refs: [
          { name: "goat2", current: true, isDefault: true, worktreePath: input.cwd },
          { name: "feature", current: false, isDefault: false, worktreePath: null },
        ],
        isRepo: true,
        hasPrimaryRemote: true,
        nextCursor: null,
        totalCount: 2,
      };
      return AsyncResult.success(result);
    }).pipe(Atom.keepAlive),
  );
  mocks.refs.mockImplementation(({ environmentId, input }) =>
    refs(JSON.stringify([environmentId, input])),
  );
  const empty: ComposerDraft = { text: "", attachments: [] };
  const drafts = Atom.make<Record<string, ComposerDraft>>({}).pipe(Atom.keepAlive);
  const snapshot = (key: string | null): ComposerDraft =>
    (key === null ? undefined : registry.get(drafts)[key]) ?? empty;
  const write = (key: string, patch: Partial<ComposerDraft>) =>
    registry.set(drafts, { ...registry.get(drafts), [key]: { ...snapshot(key), ...patch } });
  mocks.drafts.mockImplementation((key: string | null) => {
    const all = useAtomValue(drafts);
    return (key === null ? undefined : all[key]) ?? empty;
  });
  mocks.snapshot.mockImplementation(snapshot);
  mocks.createDraft.mockImplementation((target) => {
    const key = `new-task:${Object.keys(registry.get(drafts)).length}`;
    write(key, { project: target });
    return key;
  });
  mocks.retargetDraft.mockImplementation((key, target) =>
    write(key, { project: target, workspaceSelection: undefined }),
  );
  mocks.writeSettings.mockImplementation(write);
  mocks.writeText.mockImplementation((key, text) => write(key, { text }));
  let current: ReturnType<typeof useNewTaskFlow>;
  function Probe() {
    const value = useNewTaskFlow();
    useLayoutEffect(() => {
      current = value;
    });
    return null;
  }
  const root = createRoot(document.createElement("div"));
  return {
    snapshot,
    get current() {
      return current;
    },
    async render(active = true) {
      await act(async () =>
        root.render(
          <RegistryContext.Provider value={registry}>
            <NewTaskFlowProvider active={active} flowKey="fleet-flow">
              <Probe />
            </NewTaskFlowProvider>
          </RegistryContext.Provider>,
        ),
      );
    },
    [Symbol.dispose]() {
      act(() => root.unmount());
      registry.dispose();
      clearNewTaskFleetMachineOptions();
    },
  };
}

it("lists the paired machine and every machine of its fleet, once each, with their status", async () => {
  using screen = setup();
  await screen.render();
  expect(
    screen.current.environments.map((environment) => [
      environment.environmentId,
      environment.environmentLabel,
      environment.fleet?.status ?? "paired",
    ]),
  ).toEqual([
    [HOME, "jun's MacBook Pro", "paired"],
    [LIDGE, "lidge", "online"],
    [MAC_STUDIO, "mac-studio", "online"],
    [MACMINI, "macmini", "offline"],
  ]);
  // Listing the fleet sends nothing and holds no machine.
  expect(mocks.hold).not.toHaveBeenCalled();
  expect(mocks.readFleetOptions).not.toHaveBeenCalled();
});

it("reads no fleet and lists no fleet machine while the draft is inactive", async () => {
  using screen = setup();
  await screen.render(false);
  expect(screen.current.environments.some((environment) => environment.fleet)).toBe(false);
});

it("opens a fleet machine through the home host, keeps the repository, and starts the thread there", async () => {
  using screen = setup();
  await screen.render();
  const draftKey = screen.current.draftKey!;
  act(() => screen.current.setPrompt("Fix the fleet picker"));
  let outcome: string | undefined;
  await act(async () => {
    outcome = await screen.current.switchToFleetMachine(MAC_STUDIO);
  });
  expect(outcome).toBe("switched");
  expect(mocks.readFleetOptions).toHaveBeenCalledExactlyOnceWith({
    environmentId: HOME,
    input: { machine: { nodeId: "mac-studio", name: "mac-studio" } },
  });
  expect(screen.current.selectedEnvironmentId).toBe(MAC_STUDIO);
  expect(screen.current.fleetTarget?.machine).toEqual({ nodeId: "mac-studio", name: "mac-studio" });
  expect(screen.current.selectedProject).toMatchObject({
    environmentId: MAC_STUDIO,
    id: "studio-goat",
    workspaceRoot: "/Users/jun/Developer/goat",
  });
  // The draft moves with its text; its stamp names the machine's project.
  expect(screen.current.draftKey).toBe(draftKey);
  expect(screen.current.prompt).toBe("Fix the fleet picker");
  expect(screen.snapshot(draftKey).project).toEqual({
    environmentId: MAC_STUDIO,
    projectId: "studio-goat",
  });
  // Models come from mac-studio, on the home host's config without the home host's folders.
  expect(screen.current.environmentServerConfig?.providers).toEqual(remoteProviders);
  expect(screen.current.environmentServerConfig).not.toHaveProperty("scratchWorkspaceRoot");
  // While New Thread shows it, the home host keeps mac-studio's link up (focus, opened once).
  expect(mocks.hold).toHaveBeenCalledWith(
    "home",
    { nodeId: "mac-studio", name: "mac-studio" },
    "focus",
    { open: true },
  );
  // Branches are mac-studio's, listed through the home host.
  expect(mocks.refs).toHaveBeenCalledWith({
    environmentId: HOME,
    input: expect.objectContaining({
      cwd: "/Users/jun/Developer/goat",
      machine: { nodeId: "mac-studio", name: "mac-studio" },
    }),
  });
  expect(screen.current.currentCheckoutBranchName).toBe("goat2");

  const selection = { instanceId: "codex", model: "gpt-5" };
  act(() => mocks.writeSettings(draftKey, { modelSelection: selection }));
  const metadata = {
    threadId: "thread-1",
    commandId: "command-1",
    messageId: "message-1",
    createdAt: "2026-12-12T00:00:00Z",
  };
  // The outbox never sends a fleet machine's first message; it starts through the home host at once.
  expect(screen.current.buildPendingTaskMessage(metadata)).toBeNull();
  const start = screen.current.buildFleetThreadStart(metadata);
  expect(start).toMatchObject({
    transportEnvironmentId: HOME,
    machineLabel: "mac-studio",
    threadId: "goat2-remote:mac-studio:thread-1",
    input: {
      threadId: "goat2-remote:mac-studio:thread-1",
      message: { text: "Fix the fleet picker" },
      modelSelection: selection,
      bootstrap: { createThread: { projectId: "studio-goat", branch: null } },
    },
  });
  // A fleet start never carries attachments (the relayed start drops them): no start is built while any are attached.
  act(() =>
    mocks.writeSettings(draftKey, {
      attachments: [{ type: "image", id: "att-1", name: "shot.png" }] as never,
    }),
  );
  expect(screen.current.buildFleetThreadStart(metadata)).toBeNull();
});

it("keeps the draft where it is when a fleet machine has no copy of its project, and asks for a choice", async () => {
  using screen = setup();
  await screen.render();
  const draftKey = screen.current.draftKey!;
  act(() => screen.current.setPrompt("Fix the fleet picker"));
  let outcome: string | undefined;
  await act(async () => {
    outcome = await screen.current.switchToFleetMachine(LIDGE);
  });
  expect(outcome).toBe("chooseProject");
  // Nothing moved: a send now still starts on the paired machine's project, never on one nobody chose.
  expect(screen.current.selectedEnvironmentId).toBe(HOME);
  expect(screen.current.selectedProject).toMatchObject({ environmentId: HOME, id: "home-goat" });
  expect(screen.snapshot(draftKey).project).toEqual({ environmentId: HOME, projectId: "home-goat" });
  expect(screen.current.prompt).toBe("Fix the fleet picker");
  // Keyboard cycling reports the same: no switch happened.
  let switched: boolean | undefined;
  await act(async () => {
    switched = await screen.current.switchEnvironment(LIDGE);
  });
  expect(switched).toBe(false);
  expect(screen.current.selectedEnvironmentId).toBe(HOME);
  // The project picker can list lidge's projects; picking one moves the draft there.
  expect(
    screen.current.projectScopes.flatMap((scope) => scope.projectRefs.map((ref) => ref.environmentId)),
  ).toContain(LIDGE);
  const dotfiles = screen.current.projectScopes
    .flatMap((scope) => scope.projects)
    .find((project) => project.environmentId === LIDGE)!;
  await act(async () => screen.current.setProject(dotfiles));
  expect(screen.current.selectedEnvironmentId).toBe(LIDGE);
  expect(screen.current.selectedProject).toMatchObject({ environmentId: LIDGE, id: "lidge-dotfiles" });
  expect(screen.current.prompt).toBe("Fix the fleet picker");
});

it.each([
  [
    "two checkouts of the repository's folder",
    [project("x", "studio-goat-a", "/Users/jun/Developer/goat"), project("x", "studio-goat-b", "/Volumes/src/goat")],
  ],
  ["only a project with the same title", [{ ...project("x", "studio-other", "/Users/jun/elsewhere"), title: "goat" }]],
])("asks for a choice when the fleet machine has %s", async (_case, projects) => {
  using screen = setup();
  mocks.readFleetOptions.mockResolvedValueOnce(
    AsyncResult.success({ projects, providers: remoteProviders, addProject: false }),
  );
  await screen.render();
  let outcome: string | undefined;
  await act(async () => {
    outcome = await screen.current.switchToFleetMachine(MAC_STUDIO);
  });
  expect(outcome).toBe("chooseProject");
  expect(screen.current.selectedEnvironmentId).toBe(HOME);
});

it("refuses an offline fleet machine without asking the host", async () => {
  using screen = setup();
  await screen.render();
  let outcome: string | undefined;
  await act(async () => {
    outcome = await screen.current.switchToFleetMachine(MACMINI);
  });
  expect(outcome).toBe("failed");
  expect(mocks.readFleetOptions).not.toHaveBeenCalled();
  expect(screen.current.selectedEnvironmentId).toBe(HOME);
});

it("keeps the paired machine and says why when the home host cannot open the fleet machine", async () => {
  using screen = setup();
  mocks.readFleetOptions.mockResolvedValueOnce(
    AsyncResult.failure(
      Cause.fail(
        new Error(
          "mac-studio runs an older GOAT 2 that cannot provide new thread options; update it from Fleet",
        ),
      ),
    ),
  );
  await screen.render();
  let outcome: string | undefined;
  await act(async () => {
    outcome = await screen.current.switchToFleetMachine(MAC_STUDIO);
  });
  expect(outcome).toBe("failed");
  expect(screen.current.selectedEnvironmentId).toBe(HOME);
  expect(mocks.alert).toHaveBeenCalledWith(
    "Could not open mac-studio",
    "mac-studio runs an older GOAT 2 that cannot provide new thread options; update it from Fleet",
  );
});

it("returns to the paired machine's project and releases the fleet machine", async () => {
  using screen = setup();
  await screen.render();
  await act(async () => {
    await screen.current.switchToFleetMachine(MAC_STUDIO);
  });
  expect(mocks.release).not.toHaveBeenCalled();
  await act(async () => screen.current.selectEnvironment(HOME));
  expect(screen.current.selectedEnvironmentId).toBe(HOME);
  expect(screen.current.selectedProject).toMatchObject({ environmentId: HOME, id: "home-goat" });
  expect(screen.current.fleetTarget).toBeNull();
  expect(mocks.release).toHaveBeenCalledTimes(1);
  // The machine's projects stay for a draft stacked under this one that still runs there.
  expect(getNewTaskFleetMachineOptions().has(String(MAC_STUDIO))).toBe(true);
});

it("lets a person's own pick win over a fleet machine that answers late", async () => {
  using screen = setup();
  let answer: (value: unknown) => void = () => {};
  mocks.readFleetOptions.mockReturnValueOnce(new Promise((resolve) => (answer = resolve)));
  await screen.render();
  const draftKey = screen.current.draftKey!;
  let pending: Promise<string> | undefined;
  act(() => {
    pending = screen.current.switchToFleetMachine(MAC_STUDIO);
  });
  expect(screen.current.switchingToEnvironmentId).toBe(MAC_STUDIO);
  // The person leaves the picker and keeps the paired machine's project before mac-studio answers.
  await act(async () => screen.current.selectEnvironment(HOME));
  expect(screen.current.switchingToEnvironmentId).toBeNull();
  let outcome: string | undefined;
  await act(async () => {
    answer(
      AsyncResult.success({
        projects: [project("ignored", "studio-goat", "/Users/jun/Developer/goat")],
        providers: remoteProviders,
        addProject: true,
      }),
    );
    outcome = await pending;
  });
  expect(outcome).toBe("failed");
  expect(screen.current.selectedEnvironmentId).toBe(HOME);
  expect(screen.snapshot(draftKey).project).toEqual({ environmentId: HOME, projectId: "home-goat" });
});

it("drops a pull request checkout when the draft moves to a fleet machine", async () => {
  using screen = setup();
  await screen.render();
  const draftKey = screen.current.draftKey!;
  await act(async () => {
    await screen.current.switchToFleetMachine(MAC_STUDIO);
  });
  // No keepPullRequestWorkspace: the PR worktree cannot be prepared on another machine from here.
  expect(mocks.retargetDraft).toHaveBeenLastCalledWith(
    draftKey,
    { environmentId: MAC_STUDIO, projectId: "studio-goat" },
    undefined,
  );
});

it("offers no fleet machine while a queued task is edited (it starts from the outbox)", async () => {
  using screen = setup();
  mocks.queued.mockReturnValue([
    {
      environmentId: "home",
      threadId: "thread-q",
      messageId: "message-q",
      commandId: "command-q",
      text: "Queued work",
      attachments: [],
      modelSelection: { instanceId: "codex", model: "gpt-5" },
      creation: { projectId: "home-goat", workspaceMode: "local", branch: null, worktreePath: null },
      createdAt: "2026-12-12T00:00:00Z",
    },
  ]);
  await screen.render();
  await act(async () => {
    expect(screen.current.beginEditingPendingTask("message-q")).toBe(true);
  });
  expect(screen.current.environments.some((environment) => environment.fleet)).toBe(false);
  let outcome: string | undefined;
  await act(async () => {
    outcome = await screen.current.switchToFleetMachine(MAC_STUDIO);
  });
  expect(outcome).toBe("failed");
  expect(mocks.readFleetOptions).not.toHaveBeenCalled();
});

it("asks for a destination on a fleet machine without projects, keeping the draft's project", async () => {
  using screen = setup();
  mocks.readFleetOptions.mockResolvedValueOnce(AsyncResult.success({ projects: [], providers: remoteProviders, addProject: false }));
  await screen.render();
  const before = screen.current.selectedProject;
  expect(before?.id).not.toBe("goat2-folder:~");
  let outcome: string | undefined;
  await act(async () => { outcome = await screen.current.switchToFleetMachine(MAC_STUDIO); });
  expect(outcome).toBe("chooseProject");
  expect(mocks.alert).not.toHaveBeenCalled();
  expect(screen.current.selectedProject).toMatchObject({ environmentId: before!.environmentId, id: before!.id });
});

it("moves a No project draft to No project on a fleet machine without projects", async () => {
  using screen = setup();
  mocks.readFleetOptions.mockResolvedValueOnce(AsyncResult.success({ projects: [], providers: remoteProviders, addProject: false }));
  await screen.render();
  await act(async () => screen.current.setProject({ ...project(HOME, "goat2-folder:~", "~"), isScratch: true }));
  let outcome: string | undefined;
  await act(async () => { outcome = await screen.current.switchToFleetMachine(MAC_STUDIO); });
  expect(outcome).toBe("switched");
  expect(mocks.alert).not.toHaveBeenCalled();
  expect(screen.current.selectedProject).toMatchObject({ environmentId: MAC_STUDIO, id: "goat2-folder:~" });
});

it.each([["goat2-folder:~", "~"], ["goat2-folder:/srv/work", "/srv/work"]])("builds fleet start for %s through the paired host", async (id, path) => {
  using screen = setup();
  await screen.render();
  await act(async () => { await screen.current.switchToFleetMachine(MAC_STUDIO); });
  await act(async () => screen.current.setProject({ ...project(MAC_STUDIO, id, path), ...(path === "~" ? { isScratch: true } : {}) }));
  act(() => screen.current.setPrompt("Start"));
  act(() => mocks.writeSettings(screen.current.draftKey!, { modelSelection: { instanceId: "codex", model: "gpt-5" } }));
  expect(screen.current.buildFleetThreadStart({ threadId: "thread-1", commandId: "command-1", messageId: "message-1", createdAt: "2026-12-12T00:00:00Z" })).toMatchObject({ transportEnvironmentId: HOME, input: { bootstrap: { createThread: { projectId: id } } } });
});

it("keeps No project when switching to a fleet machine with projects", async () => {
  using screen = setup();
  await screen.render();
  await act(async () => screen.current.setProject({ ...project(HOME, "goat2-folder:~", "~"), isScratch: true }));
  await act(async () => { expect(await screen.current.switchToFleetMachine(MAC_STUDIO)).toBe("switched"); });
  expect(screen.current.selectedProject).toMatchObject({ environmentId: MAC_STUDIO, id: "goat2-folder:~" });
});

it("initializes a fresh draft on the resolved fleet machine once, with that machine's models", async () => {
  using screen = setup();
  await screen.render();
  const suggested = screen.current.selectedProject;
  await act(async () => {
    expect(await screen.current.initializeMachine(MAC_STUDIO, suggested, () => true)).toBe(true);
  });
  expect(screen.current.selectedEnvironmentId).toBe(MAC_STUDIO);
  expect(screen.current.selectedProject?.id).toBe("studio-goat");
  expect(screen.current.environmentServerConfig?.providers).toEqual(remoteProviders);
  await act(async () => {
    expect(await screen.current.initializeMachine(HOME, suggested, () => true)).toBe(false);
  });
  expect(screen.current.selectedEnvironmentId).toBe(MAC_STUDIO);
});

it("keeps an explicit choice when an automatic machine load finishes late", async () => {
  using screen = setup();
  await screen.render();
  const suggested = screen.current.selectedProject!;
  await act(async () => {
    const opening = screen.current.initializeMachine(MAC_STUDIO, suggested, () => true);
    screen.current.setProject(suggested);
    expect(await opening).toBe(false);
  });
  expect(screen.current.selectedEnvironmentId).toBe(HOME);
});
