import { useLayoutEffect } from "react";
import { RegistryContext } from "@effect/atom-react";
import { AtomRegistry } from "effect/reactivity";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";
import { EnvironmentId } from "@goat2/contracts";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

vi.mock("../../lib/appState", () => ({ useAppActive: () => true }));

const answers = vi.hoisted(() => new WeakMap<object, { bots: unknown }>());
const answerOf = (bots: ReadonlyArray<Record<string, unknown>>) => {
  let answer = answers.get(bots);
  if (answer === undefined) answers.set(bots, (answer = { bots }));
  return answer;
};
const state = vi.hoisted(() => ({
  settlement: null as { value: object; timestamp: number } | null,
  capabilities: {} as Record<string, boolean>,
  calls: [] as string[],
  refresh: vi.fn(),
  bots: [] as ReadonlyArray<Record<string, unknown>>,
  connected: true,
  connecting: false,
  poolRoute: undefined as unknown,
  botRef: null as { readonly environmentId: string; readonly threadId: string } | null,
  environmentId: "env",
  // A bot-list read refused for access; the query keeps its earlier answer beside it.
  cause: null as unknown,
  // The computer's Slack connections, as its settings read answers.
  slack: null as null | ReadonlyArray<{ enabled: boolean }>,
  // The bot list was read again (a removal refreshes it): its answer shows marked waiting.
  refreshed: false,
  failed: false,
}));
vi.mock("./useMobileGoatBotHomeMode", () => ({
  useMobileGoatBotHomeMode: () => ({
    environments: [
      {
        environmentId: state.environmentId,
        connected: state.connected,
        connecting: state.connecting,
        supportsChannelLedger: true,
      },
    ],
    botRef: state.botRef,
    poolRoute: state.poolRoute,
    isHomeCurrent: homeCurrent,
  }),
}));
const homeCurrent = () => true;
vi.mock("../../state/use-thread-detail", () => ({ useThreadVisibleTurnItems: () => [] }));
vi.mock("../../state/environments", () => ({
  useEnvironments: () => ({
    presentationById: new Map([
      [
        state.environmentId,
        { serverConfig: { environment: { capabilities: state.capabilities } } },
      ],
    ]),
  }),
}));
vi.mock("../../state/query", () => ({
  useEnvironmentQuery: (atom: string | object | null) => {
    // The bot list is a real atom, so a refusal can refresh it; the other reads are names.
    const query = atom === null || typeof atom === "string" ? atom : "profiles";
    if (query) state.calls.push(query);
    // An offline computer answers nothing. Like a real read, an answer keeps its identity.
    const profiles = query === "profiles" && state.connected && !state.failed ? answerOf(state.bots) : null;
    const refused = query === "profiles" ? state.cause : null;
    if (query === "profiles") {
      if (profiles === null || refused !== null || state.refreshed) state.settlement = null;
      else if (state.settlement?.value !== profiles) state.settlement = { value: profiles, timestamp: Date.now() };
    }
    return {
      data: query === "threads" ? { rows: [] } : query === "slack" ? state.slack : profiles,
      successResult: query === "profiles" ? state.settlement : null,
      cause: refused,
      error: query === "profiles" && state.failed ? "Unavailable" : null,
      isDisabled: query === null,
      isPending: query === "profiles" && state.refreshed,
      isSuccess: query !== null && refused === null,
      refresh: state.refresh,
    };
  },
}));
// One read per computer, owner and revision, like the real query family; a new test starts fresh.
const profilesRead = vi.hoisted(() => ({ atoms: new Map<string, object>() }));
vi.mock("../../state/channels", async () => {
  const { Atom, AsyncResult } = await import("effect/reactivity");
  return {
    channelEnvironment: {
      listBots: (args: unknown) => {
        const key = JSON.stringify(args);
        let atom = profilesRead.atoms.get(key);
        if (!atom) profilesRead.atoms.set(key, (atom = Atom.make(AsyncResult.initial())));
        return atom;
      },
      listBotThreads: () => "threads",
      slackSettings: () => "slack",
      updateTaskView: {},
    },
  };
});
vi.mock("../../state/atom-registry", () => ({ appAtomRegistry: {} }));
// Needs you's open asks read, refreshed when a computer refuses or leaves; idle here.
vi.mock("./openAsksRead", async () => {
  const { Atom, AsyncResult } = await import("effect/reactivity");
  const idle = Atom.make(AsyncResult.initial());
  return { openAsks: () => idle };
});
// The computers' presentations, empty unless a test links one.
vi.mock("../../state/presentation", async () => {
  const { Atom } = await import("effect/reactivity");
  return { environmentPresentations: { presentationsAtom: Atom.make(new Map()) } };
});
// The app's computers. Each test's registry holds its own catalog value; "env" is listed unless a test says not.
const catalog = vi.hoisted(() => ({
  atom: null as null | import("effect/reactivity").Atom.Writable<unknown>,
}));
vi.mock("../../connection/catalog", async () => {
  const { Atom } = await import("effect/reactivity");
  catalog.atom = Atom.make<unknown>({
    isReady: true,
    entries: new Map(["env", "first", "second"].map((id) => [id, { enabled: true }])),
  });
  return { environmentCatalog: { catalogValueAtom: catalog.atom } };
});
import { environmentPresentations } from "../../state/presentation";
import { mobileGoatBotMemberActive } from "./mobileGoatBotMembers";
import { KEPT_SUMMARY_TTL } from "./keptSummaryStore";
import { useMobileBotRoster, useMobileGoatBotMember } from "./useMobileBotRoster";
import { followKeptPerComputerCatalog, resetKeptPerComputerForTests } from "./useKeptPerComputer";

let value: ReturnType<typeof useMobileBotRoster>;
function Probe() {
  value = useMobileBotRoster({ retainForDisplay: true });
  return null;
}
let root: ReturnType<typeof createRoot> | undefined;
afterEach(async () => {
  if (root) await act(async () => root?.unmount());
  root = undefined;
  state.calls = [];
  state.settlement = null;
  state.capabilities = {};
  state.bots = [];
  state.connected = true;
  state.connecting = false;
  state.botRef = null;
  state.poolRoute = undefined;
  state.environmentId = "env";
  state.cause = null;
  state.slack = null;
  state.refreshed = false;
  state.failed = false;
  state.refresh.mockReset();
  profilesRead.atoms.clear();
  resetKeptPerComputerForTests();
});

it("queries only capabilities advertised by the selected bot environment, and never the bot's tasks", async () => {
  const container = document.createElement("div");
  root = createRoot(container);
  await act(async () => root?.render(<Probe />));
  expect(value.environmentId).toBe(EnvironmentId.make("env"));
  expect(value.bots).toEqual([]);
  expect(value.rosterPending).toBe(true);
  expect(state.calls).toEqual([]);
  state.capabilities = { goatBotProfiles: true, goatBotTaskThreads: true };
  await act(async () => root?.render(<Probe />));
  // The list holds bots only; each bot's tasks are read by its own home sheet.
  // (Each render asks again for the same read; keeping its answer for offline is one more render.)
  expect(new Set(state.calls)).toEqual(new Set(["profiles"]));
});

it("names the main bot's chat with its renamed profile", async () => {
  state.capabilities = { goatBotProfiles: true, goatBotMembers: true };
  state.bots = [
    { botId: "main", role: "main", name: "Goaty", createdAt: "2026-11-01T00:00:00.000Z" },
    { botId: "echo", role: "member", name: "Echo", createdAt: "2026-11-02T00:00:00.000Z" },
  ];
  let named: ReturnType<typeof useMobileGoatBotMember> | undefined;
  function NameProbe(props: { readonly botId?: string }) {
    named = useMobileGoatBotMember(props.botId);
    return null;
  }
  root = createRoot(document.createElement("div"));
  await act(async () => root?.render(<NameProbe />));
  expect(named?.member).toBeNull();
  expect(named?.main?.name).toBe("Goaty");
  await act(async () => root?.render(<NameProbe botId="echo" />));
  expect(named?.member?.name).toBe("Echo");
});

it("reads no bot list while the computer is offline, for the main bot or a named member", async () => {
  state.capabilities = { goatBotProfiles: true, goatBotMembers: true };
  state.connected = false;
  // A saved home keeps its computer selected while it is offline.
  state.botRef = { environmentId: "env", threadId: "bot" };
  function NameProbe(props: { readonly botId?: string }) {
    useMobileGoatBotMember(props.botId);
    return null;
  }
  root = createRoot(document.createElement("div"));
  await act(async () => root?.render(<NameProbe />));
  expect(state.calls).toEqual([]);
  await act(async () => root?.render(<NameProbe botId="echo" />));
  expect(state.calls).toEqual([]);
});

const echoBots = [
  { botId: "main", role: "main", name: "GOAT Bot", createdAt: "2026-11-01T00:00:00.000Z" },
  { botId: "echo", role: "member", name: "Echo", createdAt: "2026-11-02T00:00:00.000Z" },
];
const memberNamesOf = (bots: typeof value.bots) =>
  bots.flatMap((entry) => (entry.kind === "member" ? [entry.profile.name] : []));
const memberNames = () => memberNamesOf(value.bots);

it("keeps the bots listed while their computer is offline, and still knows it has members", async () => {
  state.capabilities = { goatBotProfiles: true, goatBotMembers: true };
  state.bots = echoBots;
  // A saved bot keeps its computer selected while that computer is offline.
  state.botRef = { environmentId: "env", threadId: "bot" };
  root = createRoot(document.createElement("div"));
  await act(async () => root?.render(<Probe />));
  expect(memberNames()).toEqual(["Echo"]);
  state.connected = false;
  await act(async () => root?.render(<Probe />));
  expect(memberNames()).toEqual(["Echo"]);
  expect(value.supportsMembers).toBe(true);
  expect(value.refreshBots).toBeNull();
});

it("a member chat opened for the first time while offline finds its bot in the list read before", async () => {
  state.capabilities = { goatBotProfiles: true, goatBotMembers: true };
  state.bots = echoBots;
  root = createRoot(document.createElement("div"));
  await act(async () => root?.render(<Probe />));
  await act(async () => root?.unmount());
  state.connected = false;
  state.botRef = { environmentId: "env", threadId: "bot" };
  let named: ReturnType<typeof useMobileGoatBotMember> | undefined;
  function NameProbe() {
    named = useMobileGoatBotMember("echo");
    return null;
  }
  root = createRoot(document.createElement("div"));
  await act(async () => root?.render(<NameProbe />));
  expect(named?.member?.name).toBe("Echo");
  expect(named?.missing).toBe(false);
});

it("never shows one computer's kept bots for another", async () => {
  state.capabilities = { goatBotProfiles: true, goatBotMembers: true };
  state.bots = echoBots;
  state.environmentId = "first";
  state.botRef = { environmentId: "first", threadId: "bot" };
  root = createRoot(document.createElement("div"));
  await act(async () => root?.render(<Probe />));
  expect(memberNames()).toEqual(["Echo"]);
  state.connected = false;
  state.environmentId = "second";
  state.botRef = { environmentId: "second", threadId: "bot" };
  await act(async () => root?.render(<Probe />));
  expect(memberNames()).toEqual([]);
  state.environmentId = "first";
  state.botRef = { environmentId: "first", threadId: "bot" };
  await act(async () => root?.render(<Probe />));
  expect(memberNames()).toEqual(["Echo"]);
});

it("forgets a computer's kept bots when it leaves the app, even removed while connected, so adding it again starts empty", async () => {
  state.capabilities = { goatBotProfiles: true, goatBotMembers: true };
  state.bots = echoBots;
  state.botRef = { environmentId: "env", threadId: "bot" };
  const registry = AtomRegistry.make();
  // The app installs this with its registry; the test's own registry needs it too.
  const stopFollowing = followKeptPerComputerCatalog(registry);
  const listed = (ids: string[]) => ({
    isReady: true,
    entries: new Map(ids.map((id) => [id, { enabled: true }])),
  });
  registry.set(catalog.atom!, listed(["env"]));
  root = createRoot(document.createElement("div"));
  const rendered = () => (
    <RegistryContext value={registry}>
      <Probe />
    </RegistryContext>
  );
  await act(async () => root?.render(rendered()));
  expect(memberNames()).toEqual(["Echo"]);
  // Removed while its live answer is still on screen: nothing writes it back.
  await act(async () => registry.set(catalog.atom!, listed([])));
  await act(async () => root?.render(rendered()));
  state.connected = false;
  await act(async () => root?.render(rendered()));
  await act(async () => registry.set(catalog.atom!, listed(["env"])));
  await act(async () => root?.render(rendered()));
  expect(memberNames()).toEqual([]);
  stopFollowing();
});

it("before a computer's capabilities are read, member support is unknown rather than missing", async () => {
  state.connected = false;
  root = createRoot(document.createElement("div"));
  state.capabilities = undefined as unknown as Record<string, boolean>;
  await act(async () => root?.render(<Probe />));
  expect(value.membersUnknown).toBe(true);
  expect(value.supportsMembers).toBe(false);
  state.botRef = { environmentId: "env", threadId: "saved" };
  state.connecting = true;
  await act(async () => root?.render(<Probe />));
  expect(value.rosterPending).toBe(true);
  expect(value.bots).toEqual([]);
});

it("an answer already on its way to the kept list is not kept once its computer has left the app", async () => {
  state.capabilities = { goatBotProfiles: true, goatBotMembers: true };
  state.bots = echoBots;
  state.botRef = { environmentId: "env", threadId: "bot" };
  const registry = AtomRegistry.make();
  // The app installs this with its registry; the test's own registry needs it too.
  const stopFollowing = followKeptPerComputerCatalog(registry);
  const listed = (ids: string[]) => ({
    isReady: true,
    entries: new Map(ids.map((id) => [id, { enabled: true }])),
  });
  registry.set(catalog.atom!, listed(["env"]));
  // Removed after the roster rendered its answer but before that render's effects ran: layout
  // effects run first, so this lands exactly in that gap.
  function RemoveAfterRender() {
    useLayoutEffect(() => {
      state.refreshed = true;
      registry.set(catalog.atom!, listed([]));
    }, []);
    return null;
  }
  root = createRoot(document.createElement("div"));
  await act(async () =>
    root?.render(
      <RegistryContext value={registry}>
        <Probe />
        <RemoveAfterRender />
      </RegistryContext>,
    ),
  );
  state.connected = false;
  registry.set(catalog.atom!, listed(["env"]));
  await act(async () =>
    root?.render(
      <RegistryContext value={registry}>
        <Probe />
      </RegistryContext>,
    ),
  );
  expect(memberNames()).toEqual([]);
  stopFollowing();
});

it("an answer from before its computer was removed and added again is not kept", async () => {
  state.capabilities = { goatBotProfiles: true, goatBotMembers: true };
  state.bots = echoBots;
  state.botRef = { environmentId: "env", threadId: "bot" };
  const registry = AtomRegistry.make();
  // The app installs this with its registry; the test's own registry needs it too.
  const stopFollowing = followKeptPerComputerCatalog(registry);
  const listed = (ids: string[]) => ({
    isReady: true,
    entries: new Map(ids.map((id) => [id, { enabled: true }])),
  });
  registry.set(catalog.atom!, listed(["env"]));
  // Removed and added again after the roster rendered its answer, before that render's effects ran.
  function RemoveAndReAddAfterRender() {
    useLayoutEffect(() => {
      state.refreshed = true;
      registry.set(catalog.atom!, listed([]));
      registry.set(catalog.atom!, listed(["env"]));
    }, []);
    return null;
  }
  root = createRoot(document.createElement("div"));
  await act(async () =>
    root?.render(
      <RegistryContext value={registry}>
        <Probe />
        <RemoveAndReAddAfterRender />
      </RegistryContext>,
    ),
  );
  state.connected = false;
  await act(async () =>
    root?.render(
      <RegistryContext value={registry}>
        <Probe />
      </RegistryContext>,
    ),
  );
  expect(memberNames()).toEqual([]);
  stopFollowing();
});

it("a refused bot list lists no bots in the same render it arrives", async () => {
  state.capabilities = { goatBotProfiles: true, goatBotMembers: true };
  state.bots = echoBots;
  state.botRef = { environmentId: "env", threadId: "bot" };
  const commits: Array<{ members: string[] }> = [];
  function Committed() {
    const roster = useMobileBotRoster();
    const seen = { members: memberNamesOf(roster.bots) };
    useLayoutEffect(() => {
      commits.push(seen);
    });
    return null;
  }
  root = createRoot(document.createElement("div"));
  await act(async () => root?.render(<Committed />));
  expect(commits.at(-1)).toEqual({ members: ["Echo"] });
  const before = commits.length;
  state.cause = { _tag: "EnvironmentAuthorizationError", message: "Not allowed." };
  await act(async () => root?.render(<Committed />));
  // The first commit after the refused answer already says so.
  expect(commits[before]).toEqual({ members: [] });
});

it("says nothing of Slack once the bot list is refused", async () => {
  state.capabilities = { goatBotProfiles: true, goatBotMembers: true, slackChannel: true };
  state.slack = [{ enabled: true }];
  state.bots = echoBots;
  state.botRef = { environmentId: "env", threadId: "bot" };
  root = createRoot(document.createElement("div"));
  await act(async () => root?.render(<Probe />));
  expect(value.slackEnabled).toBe(true);
  state.cause = { _tag: "EnvironmentAuthorizationError", message: "Not allowed." };
  // As in the app, the refusing computer lists bots; it is not connected, so no other read runs.
  const registry = AtomRegistry.make();
  registry.set(
    environmentPresentations.presentationsAtom as never,
    new Map([
      [
        "env",
        {
          connection: { phase: "disconnected" },
          serverConfig: { environment: { capabilities: state.capabilities } },
        },
      ],
    ]),
  );
  await act(async () =>
    root?.render(
      <RegistryContext value={registry}>
        <Probe />
      </RegistryContext>,
    ),
  );
  expect(value.slackEnabled).toBe(false);
});

it("a member's chat never says it is missing while its computer's bot list is being read again", async () => {
  state.capabilities = { goatBotProfiles: true, goatBotMembers: true };
  state.bots = echoBots;
  state.botRef = { environmentId: "env", threadId: "bot" };
  const registry = AtomRegistry.make();
  const stopFollowing = followKeptPerComputerCatalog(registry);
  registry.set(catalog.atom!, {
    isReady: true,
    entries: new Map([["env", { enabled: true }]]),
  });
  const said: boolean[] = [];
  function MemberChat() {
    said.push(useMobileGoatBotMember("echo").missing);
    return null;
  }
  const draw = () =>
    act(async () =>
      root?.render(
        <RegistryContext value={registry}>
          <MemberChat />
        </RegistryContext>,
      ),
    );
  root = createRoot(document.createElement("div"));
  await draw();
  // Removed and added again: the list is read again, and its earlier answer shows marked waiting.
  state.refreshed = true;
  await act(async () => {
    registry.set(catalog.atom!, { isReady: true, entries: new Map() });
    registry.set(catalog.atom!, { isReady: true, entries: new Map([["env", { enabled: true }]]) });
  });
  state.refreshed = false;
  await draw();
  expect(said).not.toContain(true);
  stopFollowing();
});

it("filters by applied owner and roster and tracks a member's logical identity through physical id collisions", async () => {
  state.capabilities = { goatBotProfiles: true, goatBotMembers: true };
  const select = (id: string, generation: string, physical: string) => {
    state.environmentId = id;
    state.poolRoute = { environmentId: id, sourceId: "first", owner: {
      clusterId: "cluster", nodeId: id, generation, rosterRevision: "9",
      roster: { "origin/goat": "mapped-main", "origin/scout": physical },
    } };
    const profile = (botId: string, role = "member") => ({
      botId, role, name: botId, environmentId: id, state: "active", sessionThreadId: id + "-" + botId,
    });
    state.bots = [
      profile("mapped-main", "main"), profile("goat", "main"), profile(physical), profile("unrelated"),
      { ...profile(physical), environmentId: "third" }, { ...profile(physical), state: "deleted" },
    ];
  };
  let result: ReturnType<typeof useMobileGoatBotMember> | undefined;
  function Named() {
    result = useMobileGoatBotMember("scout", "first");
    return null;
  }
  root = createRoot(document.createElement("div"));
  select("first", "1", "scout");
  await act(async () => root?.render(<Named />));
  expect(result?.listedBots.map((item) => item.botId)).toEqual(["mapped-main", "scout"]);
  select("second", "2", "renamed");
  await act(async () => root?.render(<Named />));
  expect(result?.member?.sessionThreadId).toBe("second-renamed");
  state.refreshed = true;
  await act(async () => root?.render(<Named />));
  expect(result?.listedBots).toEqual([]);
  state.refreshed = false;
  select("first", "3", "returned");
  await act(async () => root?.render(<Named />));
  expect(result?.member?.sessionThreadId).toBe("first-returned");
});

it("does not publish partial or mis-scoped Hub chats or replace the secondary's offline roster", async () => {
  state.capabilities = { goatBotProfiles: true, goatBotMembers: true };
  state.botRef = { environmentId: "env", threadId: "bot" };
  state.bots = echoBots;
  root = createRoot(document.createElement("div"));
  await act(async () => root?.render(<Probe />));
  expect(memberNames()).toEqual(["Echo"]);
  state.poolRoute = {
    environmentId: "env", sourceId: "env", mainId: "main",
    owner: { clusterId: "c", nodeId: "hub", generation: "1", rosterRevision: "2",
      roster: { "origin/main": "main", "origin/member": "member", "origin/collision": "collision" } },
  };
  const bot = (botId: string, sessionThreadId: string) => ({
    botId, role: botId === "main" ? "main" : "member", name: botId, environmentId: "env",
    state: "active", sessionThreadId,
  });
  state.bots = [
    bot("main", "goat2-remote:hub:bot"), bot("member", "goat2-remote:hub:m"),
    bot("collision", "local"), bot("collision", "goat2-remote:third:other"),
  ];
  await act(async () => root?.render(<Probe />));
  expect(value.bots).toEqual([]);
  expect(value.listedBots).toBeNull();
  expect(value.rosterPending).toBe(true);
  state.bots = [...state.bots, { ...bot("collision", "goat2-remote:hub:c"), hidden: true }];
  await act(async () => root?.render(<Probe />));
  expect(memberNames()).toEqual(["member"]);
  expect(value.groups.hidden.map((row) => row.botId)).toEqual(["collision"]);
  state.poolRoute = null;
  state.connected = false;
  await act(async () => root?.render(<Probe />));
  expect(value.listedBots).toBeNull();
  state.poolRoute = undefined;
  await act(async () => root?.render(<Probe />));
  expect(memberNames()).toEqual(["Echo"]);
});

it("retains only a verified direct answer for display and never prunes from pending or partial reads", async () => {
  const env = EnvironmentId.make("env");
  state.capabilities = { goatBotProfiles: true, goatBotMembers: true };
  const owner = {
    clusterId: "fleet", nodeId: env, generation: "1", rosterRevision: "1",
    roster: { "origin/goat": "main", "origin/scout": "scout", "origin/echo": "echo" },
  };
  const route = { environmentId: env, sourceId: env, owner };
  state.poolRoute = route;
  const full = ["main", "scout", "echo"].map((botId) => ({
    botId, name: botId, role: botId === "main" ? "main" : "member", environmentId: env,
    state: "active", sessionThreadId: botId + "-chat",
  }));
  state.bots = full;
  const commits: Array<Array<string | undefined>> = [];
  let management!: ReturnType<typeof useMobileBotRoster>;
  let chat!: ReturnType<typeof useMobileGoatBotMember>;
  function Home() {
    value = useMobileBotRoster({ retainForDisplay: true });
    management = useMobileBotRoster();
    chat = useMobileGoatBotMember("scout", env);
    const rows = value.bots.map((row) => row.profile?.name);
    useLayoutEffect(() => { commits.push(rows); });
    return null;
  }
  root = createRoot(document.createElement("div"));
  const draw = () => act(async () => root?.render(<Home />));
  await draw();
  const settled = value;
  expect(mobileGoatBotMemberActive(env, "scout-chat")).toBe(true);
  state.refreshed = true;
  await draw();
  expect(commits.every((rows) => rows.join(",") === "main,scout,echo")).toBe(true);
  expect(value.bots.map((row) => row.profile)).toEqual(full);
  expect(value.displayOnlyRefresh).toBe(true);
  expect(value.rosterPending).toBe(false);
  expect(value.rosterSession).toBe(settled.rosterSession);
  expect(value.isRosterCurrent()).toBe(false);
  expect(value.listedBots).toBeNull();
  expect(value.groups.main).toBeNull();
  expect(value.groups.members).toEqual([]);
  expect(management.bots).toEqual([]);
  expect(chat.listedBots).toEqual([]);
  state.bots = [...full];
  await draw();
  expect(value.bots.map((row) => row.profile)).toEqual(full);
  expect(value.displayOnlyRefresh).toBe(true);
  expect(value.isRosterCurrent()).toBe(false);
  state.refreshed = false;
  state.bots = full.slice(0, 1);
  await draw();
  expect(value.bots.map((row) => row.profile)).toEqual(full);
  expect(value.listedBots).toBeNull();
  expect(value.displayOnlyRefresh).toBe(true);
  expect(value.isRosterCurrent()).toBe(false);
  expect(chat.main).toBeNull();
  expect(mobileGoatBotMemberActive(env, "scout-chat")).toBe(true);
  state.poolRoute = { ...route, owner: { ...owner, rosterRevision: "2", roster: { "origin/goat": "main" } } };
  await draw();
  expect(value.bots.map((row) => row.profile?.name)).toEqual(["main"]);
  expect(value.rosterPending).toBe(false);
  expect(value.displayOnlyRefresh).toBe(false);
  expect(mobileGoatBotMemberActive(env, "scout-chat")).toBe(false);
  state.poolRoute = null;
  await draw();
  expect(value.bots).toEqual([]);
  expect(value.rosterPending).toBe(true);
});

it("drops direct display evidence on a changed source, mapping, query or denial", async () => {
  state.capabilities = { goatBotProfiles: true, goatBotMembers: true };
  const owner = { clusterId: "c", nodeId: "env", generation: "1", rosterRevision: "1",
    roster: { "origin/main": "main", "origin/member": "member" } };
  const route = { environmentId: "env", sourceId: "first", mainId: "main", owner };
  state.bots = ["main", "member"].map((role) => ({
    botId: role, role, name: role, state: "active", environmentId: "env", sessionThreadId: role,
  }));
  root = createRoot(document.createElement("div"));
  const draw = () => act(async () => root?.render(<Probe />));
  for (const change of ["source", "mapping", "query", "denial"]) {
    state.poolRoute = route;
    state.refreshed = false;
    state.capabilities.goatBotMembers = true;
    await draw();
    expect(value.bots).toHaveLength(2);
    state.refreshed = true;
    if (change === "source") state.poolRoute = { ...route, sourceId: "second" };
    if (change === "mapping") state.poolRoute = { ...route, owner: { ...owner,
      roster: { "origin/main": "main", "other/name": "member" } } };
    if (change === "query") state.capabilities.goatBotMembers = false;
    if (change === "denial") state.cause = { code: "permission_denied" };
    await draw();
    expect(value.bots).toEqual([]);
    expect(value.displayOnlyRefresh).toBe(false);
    expect(value.rosterPending).toBe(change !== "denial");
    expect(value.canRetryBots).toBe(false);
  }
  expect(state.refresh).not.toHaveBeenCalled();
});

it.each([false, true])("keeps a verified open direct main through refresh (solo %s) without exposing it to settings", async (solo) => {
  state.capabilities = { goatBotProfiles: true, goatBotMembers: true };
  state.poolRoute = { environmentId: "env", sourceId: "env", owner: {
    clusterId: "c", nodeId: "env", generation: "1", rosterRevision: "1",
    roster: solo ? { "a/main": "main" } : { "a/main": "main", "a/echo": "echo" },
  } };
  state.bots = echoBots.slice(0, solo ? 1 : 2).map((row) => ({
    ...row, environmentId: "env", state: "active", sessionThreadId: row.botId + "-chat",
  }));
  let opened!: ReturnType<typeof useMobileGoatBotMember>;
  let menu!: ReturnType<typeof useMobileGoatBotMember>;
  function Home() {
    opened = useMobileGoatBotMember(undefined, undefined, { keepMainChat: true });
    menu = useMobileGoatBotMember(undefined);
    return opened.main ? <input aria-label={opened.main.name} /> : null;
  }
  const container = document.createElement("div");
  root = createRoot(container);
  const draw = () => act(async () => root?.render(<Home />));
  await draw();
  const editor = container.querySelector("input");
  if (!editor) throw new Error("Expected a settled main chat");
  editor.value = "still typing";
  state.refreshed = true;
  await draw();
  expect(container.querySelector("input")).toBe(editor);
  expect(opened.main?.sessionThreadId).toBe("main-chat");
  expect(opened.member).toBeNull();
  expect(opened.listedBots).toEqual([]);
  expect(menu.main).toBeNull();
  expect(opened.directRoster?.refreshing).toBe(true);
  state.refreshed = false;
  await draw();
  expect(container.querySelector("input")).toBe(editor);
  expect(editor.value).toBe("still typing");
  state.cause = { code: "permission_denied" };
  await draw();
  expect(container.querySelector("input")).toBeNull();
});

it("expires the direct display grant while the refresh is still waiting", async () => {
  vi.useFakeTimers();
  try {
    state.capabilities = { goatBotProfiles: true, goatBotMembers: true };
    state.poolRoute = { environmentId: "env", sourceId: "env", owner: {
      clusterId: "c", nodeId: "env", generation: "1", rosterRevision: "1",
      roster: { "origin/main": "main" },
    } };
    state.bots = [{ botId: "main", role: "main", name: "Main", state: "active",
      environmentId: "env", sessionThreadId: "main" }];
    root = createRoot(document.createElement("div"));
    await act(async () => root?.render(<Probe />));
    state.refreshed = true;
    await act(async () => root?.render(<Probe />));
    expect(value.displayOnlyRefresh).toBe(true);
    await act(async () => vi.advanceTimersByTimeAsync(KEPT_SUMMARY_TTL));
    expect(value.bots).toEqual([]);
    expect(value.displayOnlyRefresh).toBe(false);
    expect(value.rosterPending).toBe(true);
    expect(state.refresh).not.toHaveBeenCalled();
  } finally {
    vi.useRealTimers();
  }
});

it("never retries an unmatched previous owner's main or treats that stale list as authoritative", async () => {
  vi.useFakeTimers();
  try {
    state.capabilities = { goatBotProfiles: true, goatBotMembers: true };
    state.poolRoute = { environmentId: "env", sourceId: "env", owner: {
      clusterId: "c", nodeId: "env", generation: "1", rosterRevision: "1",
      roster: { "origin/main": "current", "origin/other": "other" },
    } };
    state.bots = [{ botId: "old", role: "main", name: "Old", state: "active",
      environmentId: "env", sessionThreadId: "old" }];
    root = createRoot(document.createElement("div"));
    await act(async () => root?.render(<Probe />));
    expect(value.bots).toEqual([]);
    expect(value.listedBots).toBeNull();
    expect(value.canRetryBots).toBe(true);
    await act(async () => vi.advanceTimersByTimeAsync(10_000));
    expect(state.refresh).not.toHaveBeenCalled();
  } finally {
    vi.useRealTimers();
  }
});

it("retries a failed Hub roster within its budget per owner, quietly until the budget is spent", async () => {
  vi.useFakeTimers();
  state.capabilities = { goatBotProfiles: true, goatBotMembers: true };
  state.failed = true;
  root = createRoot(document.createElement("div"));
  const show = async (generation: string) => {
    state.poolRoute = { environmentId: "env", sourceId: "env", owner: {
      clusterId: "fleet", nodeId: "env", generation, rosterRevision: "1",
      roster: { "origin/goat": "main" },
    } };
    await act(async () => root?.render(<Probe />));
  };
  try {
    await show("1");
    expect(state.refresh).not.toHaveBeenCalled();
    expect(value.rosterPending).toBe(true);
    expect(value.loadingBots).toBe(true);
    expect(value.error).toBeNull();
    await act(async () => vi.advanceTimersByTimeAsync(2_000));
    expect(state.refresh).toHaveBeenCalledTimes(1);
    expect(value.error).toBeNull();
    await act(async () => vi.advanceTimersByTimeAsync(4_000));
    expect(state.refresh).toHaveBeenCalledTimes(2);
    expect(value.loadingBots).toBe(false);
    expect(value.rosterPending).toBe(false);
    expect(value.error).toBe("Unavailable");
    expect(value.canRetryBots).toBe(true);
    await show("1");
    await act(async () => vi.advanceTimersByTimeAsync(10_000));
    expect(state.refresh).toHaveBeenCalledTimes(2);
    await show("2");
    expect(value.error).toBeNull();
    await act(async () => vi.advanceTimersByTimeAsync(2_000));
    expect(state.refresh).toHaveBeenCalledTimes(3);
    state.cause = { _tag: "EnvironmentAuthorizationError" };
    await show("3");
    await act(async () => vi.advanceTimersByTimeAsync(10_000));
    expect(state.refresh).toHaveBeenCalledTimes(3);
  } finally {
    vi.useRealTimers();
  }
});

it("rechecks a main-only answer through a secondary without declaring the mapped member missing", async () => {
  vi.useFakeTimers();
  state.capabilities = { goatBotProfiles: true, goatBotMembers: true };
  state.poolRoute = {
    environmentId: "env", sourceId: "env", mainId: "main",
    owner: { clusterId: "c", nodeId: "hub", generation: "1", rosterRevision: "2",
      roster: { "origin/main": "main", "origin/member": "member" } },
  };
  const bot = (id: string) => ({
    botId: id, role: id, name: id, environmentId: "env",
    state: "active", sessionThreadId: "goat2-remote:hub:" + id,
  });
  state.bots = [bot("main")];
  let missing = false;
  function Member() {
    missing = useMobileGoatBotMember("member", "env").missing;
    return <Probe />;
  }
  root = createRoot(document.createElement("div"));
  try {
    await act(async () => root?.render(<Member />));
    expect(missing).toBe(false);
    expect(value.waitingForRoster).toBe(true);
    expect(value.canRetryBots).toBe(true);
    expect(state.refresh).toHaveBeenCalledTimes(1);
    expect(value.bots).toEqual([]);
    expect(value.listedBots).toBeNull();
    state.refreshed = true;
    await act(async () => root?.render(<Member />));
    expect(value.canRetryBots).toBe(false);
    state.refreshed = false;
    await act(async () => root?.render(<Member />));
    await act(async () => vi.advanceTimersByTimeAsync(2_000));
    expect(state.refresh).toHaveBeenCalledTimes(1);
    await act(async () => root?.render(<Member />));
    await act(async () => vi.advanceTimersByTimeAsync(8_000));
    expect(state.refresh).toHaveBeenCalledTimes(1);
    state.bots = [bot("main"), bot("member")];
    await act(async () => root?.render(<Member />));
    expect(memberNames()).toEqual(["member"]);
    expect(value.canRetryBots).toBe(false);
    expect(value.waitingForRoster).toBe(false);
  } finally {
    vi.useRealTimers();
  }
});

it("rereads photo-only changes through a secondary and cancels a previous owner timer", async () => {
  vi.useFakeTimers();
  try {
    state.refresh.mockReset();
    state.capabilities = { goatBotProfiles: true, goatBotMembers: true };
    const route = (nodeId: string) => ({
      environmentId: "env", sourceId: "env", mainId: "main",
      owner: { clusterId: "c", nodeId, generation: "1", rosterRevision: "1", roster: { root: "main" } },
    });
    state.poolRoute = route("hub");
    const main = { botId: "main", role: "main", name: "Main", state: "active",
      environmentId: "env", sessionThreadId: "goat2-remote:hub:bot" };
    state.bots = [main];
    const photo = "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png";
    state.refresh.mockImplementation(() => {
      state.bots = [{ ...main, avatarImageUrl: photo }];
      root?.render(<Probe />);
    });
    root = createRoot(document.createElement("div"));
    await act(async () => root?.render(<Probe />));
    expect(value.groups.main?.avatarImageUrl).toBeUndefined();
    await act(async () => { vi.advanceTimersByTime(60_000); });
    expect(state.refresh).toHaveBeenCalledOnce();
    expect(value.groups.main?.avatarImageUrl).toBe(photo);
    await act(async () => { vi.advanceTimersByTime(30_000); });
    state.poolRoute = route("other");
    await act(async () => root?.render(<Probe />));
    await act(async () => { vi.advanceTimersByTime(30_000); });
    expect(state.refresh).toHaveBeenCalledOnce();
    state.poolRoute = undefined;
    await act(async () => root?.render(<Probe />));
    await act(async () => { vi.advanceTimersByTime(60_000); });
    expect(state.refresh).toHaveBeenCalledOnce();
  } finally {
    vi.useRealTimers();
  }
});

it("keeps the member composer mounted while polling the same Hub, then drops it on cutover or denial", async () => {
  vi.useFakeTimers();
  try {
    state.refresh.mockReset();
    state.capabilities = { goatBotProfiles: true, goatBotMembers: true };
    const route = (generation: string) => ({
      environmentId: "env", sourceId: "env", mainId: "main",
      owner: { clusterId: "c", nodeId: "hub", generation, rosterRevision: "1",
        roster: { root: "main", reviewer: "member" } },
    });
    state.poolRoute = route("1");
    state.bots = ["main", "member"].map((role) => ({
      botId: role, role, name: role, state: "active", environmentId: "env",
      sessionThreadId: "goat2-remote:hub:" + role,
    }));
    function Chat() {
      const { member } = useMobileGoatBotMember("member", "env");
      return member ? <input aria-label={member.name} /> : null;
    }
    const host = document.createElement("div");
    root = createRoot(host);
    const draw = () => act(async () => root?.render(<Chat />));
    state.refresh.mockImplementation(() => {
      state.refreshed = true;
      root?.render(<Chat />);
    });
    await draw();
    const composer = host.querySelector("input")!;
    composer.value = "unsent draft";
    await act(async () => { vi.advanceTimersByTime(60_000); });
    expect(state.refresh).toHaveBeenCalledOnce();
    expect(host.querySelector("input")).toBe(composer);
    expect(composer.value).toBe("unsent draft");
    state.refreshed = false;
    state.bots = state.bots.map((profile) => ({ ...profile, name: "Updated" }));
    await draw();
    expect(host.querySelector('[aria-label="Updated"]')).toBe(composer);
    state.refreshed = true;
    state.poolRoute = route("2");
    await draw();
    expect(host.querySelector("input")).toBeNull();
    state.refreshed = false;
    await draw();
    expect(host.querySelector("input")).not.toBeNull();
    state.cause = { code: "permission_denied" };
    await draw();
    expect(host.querySelector("input")).toBeNull();
  } finally {
    vi.useRealTimers();
  }
});

it("shows the same Pool owner's last verified bots after remount while its read is pending", async () => {
  const env = EnvironmentId.make("env");
  state.capabilities = { goatBotProfiles: true, goatBotMembers: true };
  state.poolRoute = { environmentId: env, sourceId: env, owner: {
    clusterId: "fleet", nodeId: env, generation: "1", rosterRevision: "1", roster: { root: "main" },
  } };
  state.bots = [{ botId: "main", name: "Main", role: "main", environmentId: env,
    state: "active", sessionThreadId: "main-chat" }];
  const registry = AtomRegistry.make();
  const view = () => <RegistryContext.Provider value={registry}><Probe /></RegistryContext.Provider>;
  root = createRoot(document.createElement("div"));
  await act(async () => root?.render(view()));
  expect(value.bots.map(row => row.profile?.name)).toEqual(["Main"]);
  await act(async () => root?.unmount());
  state.refreshed = true;
  root = createRoot(document.createElement("div"));
  await act(async () => root?.render(view()));
  expect(value.bots.map(row => row.profile?.name)).toEqual(["Main"]);
  expect(value.displayOnlyRefresh).toBe(true);
  expect(value.isRosterCurrent()).toBe(false);
  const original = state.poolRoute as { environmentId: string; sourceId: string; owner: Record<string, unknown> };
  state.poolRoute = { ...original, owner: { ...original.owner, clusterId: "other" } };
  await act(async () => root?.render(view()));
  expect(value.bots).toEqual([]);
  state.poolRoute = { ...original, owner: { ...original.owner, nodeId: "other" } };
  await act(async () => root?.render(view()));
  expect(value.bots).toEqual([]);
  state.poolRoute = original;
  state.refreshed = false;
  state.failed = true;
  await act(async () => root?.render(view()));
  expect(value.bots.map(row => row.profile?.name)).toEqual(["Main"]);
  expect(value.displayOnlyRefresh).toBe(true);
});

it("shows an honest roster failure instead of a channel delivery failure once its retries are spent", async () => {
  vi.useFakeTimers();
  try {
    state.capabilities = { goatBotProfiles: true };
    state.failed = true;
    state.cause = { reason: "delivery_failed", rosterProblem: "timeout" };
    root = createRoot(document.createElement("div"));
    await act(async () => root?.render(<Probe />));
    expect(value.error).toBeNull();
    await act(async () => vi.advanceTimersByTimeAsync(2_000));
    expect(value.error).toBeNull();
    await act(async () => vi.advanceTimersByTimeAsync(4_000));
    expect(state.refresh).toHaveBeenCalledTimes(2);
    expect(value.error).toBe("Bots did not answer in time.");
    expect(value.error).not.toBe("Could not deliver the channel message.");
  } finally {
    vi.useRealTimers();
  }
});

// Owner report: on a slow first connection the Bots tab showed a failure while it was still
// loading, and only the third attempt answered. A timed-out or dropped read the next automatic
// attempt replaces must read as loading the whole time, and a real refusal still fails at once.
it.each(["timeout", "unreachable"])("keeps a %s first read loading through its retries until one answers", async (problem) => {
  vi.useFakeTimers();
  try {
    state.capabilities = { goatBotProfiles: true };
    state.failed = true;
    state.cause = { reason: "delivery_failed", rosterProblem: problem };
    root = createRoot(document.createElement("div"));
    const draw = () => act(async () => root?.render(<Probe />));
    await draw();
    const seen: Array<string | null> = [value.error];
    expect(value.rosterPending).toBe(true);
    expect(value.loadingBots).toBe(true);
    await act(async () => vi.advanceTimersByTimeAsync(2_000));
    seen.push(value.error);
    expect(state.refresh).toHaveBeenCalledTimes(1);
    // The second read failed too: the third is ahead, so nothing fails yet.
    await draw();
    seen.push(value.error);
    expect(value.rosterPending).toBe(true);
    await act(async () => vi.advanceTimersByTimeAsync(3_999));
    seen.push(value.error);
    expect(state.refresh).toHaveBeenCalledTimes(1);
    await act(async () => vi.advanceTimersByTimeAsync(1));
    expect(state.refresh).toHaveBeenCalledTimes(2);
    // The third and last read is under way: still loading, no failure, no Try again.
    state.refreshed = true;
    await draw();
    seen.push(value.error);
    expect(value.loadingBots).toBe(true);
    expect(value.rosterPending).toBe(true);
    expect(value.canRetryBots).toBe(false);
    state.refreshed = false;
    state.failed = false;
    state.cause = null;
    state.bots = [{ botId: "main", role: "main", name: "Goaty", createdAt: "2026-11-01T00:00:00.000Z" }];
    await draw();
    seen.push(value.error);
    expect(seen).toEqual([null, null, null, null, null, null]);
    expect(value.bots.map((row) => row.profile?.name)).toEqual(["Goaty"]);
    expect(value.rosterPending).toBe(false);
    expect(value.loadingBots).toBe(false);
    await act(async () => vi.advanceTimersByTimeAsync(10_000));
    expect(state.refresh).toHaveBeenCalledTimes(2);
  } finally {
    vi.useRealTimers();
  }
});

it("reports a candidate Home machine that is still connecting before any Home is chosen", async () => {
  state.capabilities = { goatBotProfiles: true };
  state.connected = false;
  state.connecting = true;
  root = createRoot(document.createElement("div"));
  await act(async () => root?.render(<Probe />));
  expect(value.machinesConnecting).toBe(true);
  state.connecting = false;
  await act(async () => root?.render(<Probe />));
  expect(value.machinesConnecting).toBe(false);
});

it("gives a new Home selection on the same query a fresh retry budget, shared by its readers", async () => {
  vi.useFakeTimers();
  try {
    state.capabilities = { goatBotProfiles: true };
    state.failed = true;
    state.cause = { reason: "delivery_failed", rosterProblem: "timeout" };
    let other!: ReturnType<typeof useMobileBotRoster>;
    function Pair() {
      other = useMobileBotRoster();
      return <Probe />;
    }
    root = createRoot(document.createElement("div"));
    const draw = () => act(async () => root?.render(<Pair />));
    await draw();
    await act(async () => vi.advanceTimersByTimeAsync(2_000));
    await act(async () => vi.advanceTimersByTimeAsync(4_000));
    // Two readers, one budget: two retries in all, then both show the failure.
    expect(state.refresh).toHaveBeenCalledTimes(2);
    expect(value.error).toBe("Bots did not answer in time.");
    expect(other.error).toBe("Bots did not answer in time.");
    state.botRef = { environmentId: "env", threadId: "another-home" };
    await draw();
    expect(value.error).toBeNull();
    await act(async () => vi.advanceTimersByTimeAsync(2_000));
    expect(state.refresh).toHaveBeenCalledTimes(3);
  } finally {
    vi.useRealTimers();
  }
});

it("fails a refused roster read at once, without automatic retries", async () => {
  vi.useFakeTimers();
  try {
    state.capabilities = { goatBotProfiles: true };
    state.failed = true;
    state.cause = { code: "permission_denied" };
    root = createRoot(document.createElement("div"));
    await act(async () => root?.render(<Probe />));
    expect(value.loadingBots).toBe(false);
    expect(value.rosterPending).toBe(false);
    expect(value.refusedBy).not.toBeNull();
    await act(async () => vi.advanceTimersByTimeAsync(10_000));
    expect(state.refresh).not.toHaveBeenCalled();
  } finally {
    vi.useRealTimers();
  }
});

it("keeps the verified Pool roster through a partial answer and its retry", async () => {
  const env = EnvironmentId.make("env");
  state.capabilities = { goatBotProfiles: true, goatBotMembers: true };
  state.poolRoute = { environmentId: env, sourceId: env, owner: {
    clusterId: "fleet", nodeId: env, generation: "1", rosterRevision: "1",
    roster: { root: "main", reviewer: "member" },
  } };
  state.bots = ["main", "member"].map((role) => ({ botId: role, name: role, role,
    environmentId: env, state: "active", sessionThreadId: role + "-chat" }));
  const registry = AtomRegistry.make();
  const view = () => <RegistryContext.Provider value={registry}><Probe /></RegistryContext.Provider>;
  root = createRoot(document.createElement("div"));
  await act(async () => root?.render(view()));
  expect(value.bots.map(row => row.profile?.name)).toEqual(["main", "member"]);
  state.bots = state.bots.slice(0, 1);
  await act(async () => root?.render(view()));
  expect(value.bots.map(row => row.profile?.name)).toEqual(["main", "member"]);
  expect(value.displayOnlyRefresh).toBe(true);
  expect(value.isRosterCurrent()).toBe(false);
  state.refreshed = true;
  await act(async () => root?.render(view()));
  expect(value.bots.map(row => row.profile?.name)).toEqual(["main", "member"]);
});
