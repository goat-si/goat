// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { RegistryContext } from "@effect/atom-react";
import { AtomRegistry } from "effect/reactivity";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  poolOwner: {
    clusterId: "cluster-1",
    nodeId: "env-hub",
    generation: 2,
    rosterRevision: 5,
    roster: { main: "main", scout: "scout" },
  },
  isComputerReadableCalls: [] as Array<{
    readonly environmentId: string;
    readonly displayOnly: boolean;
    readonly owner: unknown;
  }>,
  openHandlers: null as null | {
    readonly onOpenBot: (bot: object) => void;
  },
}));

vi.mock("react-native", () => ({
  Alert: { alert: vi.fn() },
  AppState: { currentState: "active" },
  Platform: { OS: "android" },
  Pressable: ({ children, onPress }: { children?: ReactNode; onPress?: () => void }) => (
    <button type="button" onClick={onPress}>{children}</button>
  ),
  Text: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
}));
vi.mock("@react-navigation/native", () => ({
  useNavigation: () => ({ getState: () => ({ index: 0, routes: [{ key: "home", name: "Home" }] }), getParent: () => undefined }),
}));
vi.mock("expo-haptics", () => ({
  impactAsync: async () => {},
  ImpactFeedbackStyle: { Medium: "medium" },
}));
vi.mock("../../components/ui/AndroidAnchoredMenu", () => ({
  AndroidAnchoredMenu: ({ children }: { children: (open: () => void) => ReactNode }) => children(() => {}),
}));
vi.mock("../../i18n/safeGT", () => ({ useSafeGT: () => (s: string) => s }));
vi.mock("../../lib/uuid", () => ({ uuidv4: () => "uuid-1" }));
vi.mock("../../state/atom-registry", () => ({ appAtomRegistry: null }));
vi.mock("../../state/channels", () => ({
  channelEnvironment: { exportBotPackage: { permissionAtom: () => ({}) } },
}));
vi.mock("../../state/execution-machine/useExecutionMachine", () => ({
  useExecutionMachine: () => ({ environmentId: "env-hub", primary: "env-hub", isCurrent: () => true }),
}));
vi.mock("./useMobileBotRoster", () => ({
  useMobileBotRoster: () => ({
    environmentId: "env-hub",
    bots: [
      { kind: "main", profile: { botId: "main", role: "main", name: "GOAT Bot", environmentId: "env-hub", sessionThreadId: "thr-main" } },
      { kind: "member", profile: { botId: "scout", role: "member", name: "Scout", environmentId: "env-hub", sessionThreadId: "thr-scout" } },
    ],
    groups: { main: { botId: "main", name: "GOAT Bot", environmentId: "env-hub", sessionThreadId: "thr-main" }, hidden: [], deleted: [] },
    listedBots: [],
    supportsMembers: true,
    membersUnknown: false,
    supportsTemplates: false,
    supportsPackages: false,
    connected: true,
    slackEnabled: false,
    restoring: false,
    summary: null,
    offlineRows: undefined,
    error: null,
    canRetryBots: false,
    retryBots: vi.fn(),
    refreshBots: null,
    computerLabel: "Mac Studio",
  }),
}));
vi.mock("./useMobileGoatBotHomeMode", () => ({
  useMobileGoatBotHomeMode: () => ({
    botRef: null,
    poolRoute: { sourceId: "env-hub", environmentId: "env-hub", owner: mocks.poolOwner },
  }),
}));
vi.mock("./useMobileBotPreview", () => ({ useMobileBotPreview: () => null }));
vi.mock("./useMobileBotManage", () => ({
  useMobileBotManage: () => ({
    canCreate: false,
    canEdit: false,
    canManage: false,
    mayManage: false,
    canUseTemplates: false,
    connected: true,
    create: vi.fn(),
    update: vi.fn(),
    hide: vi.fn(),
    remove: vi.fn(),
    restore: vi.fn(),
  }),
}));
vi.mock("./useKeptPerComputer", () => ({
  useComputerReadable: () => true,
  isComputerReadable: (_registry: unknown, environmentId: string, displayOnly = false, owner?: unknown) => {
    mocks.isComputerReadableCalls.push({ environmentId, displayOnly, owner });
    return owner === mocks.poolOwner;
  },
}));
vi.mock("./keptPerComputerStore", () => ({ getKeptSummaryPersistence: () => undefined }));
vi.mock("./MobileBotRosterView", () => ({
  MobileBotRosterView: (props: { onOpenBot: (bot: object) => void }) => {
    mocks.openHandlers = { onOpenBot: props.onOpenBot };
    return <div data-testid="roster-view" />;
  },
}));
vi.mock("./MobileBotCreationForm", () => ({ RosterNewBotSheet: () => null }));
vi.mock("./MobileBotTemplateSheet", () => ({ MobileBotTemplateSheet: () => null }));
vi.mock("./MobileBotPackageSheet", () => ({ MobileBotPackageSheet: () => null }));
vi.mock("./MobileBotEditSheet", () => ({ MobileBotEditSheet: () => null }));
vi.mock("./MobileNewBotStatus", () => ({ MobileNewBotStatus: () => null }));

import { MobileBotRoster } from "./MobileBotRosterPanel";

describe("MobileBotRosterPanel split-view pool readability", () => {
  afterEach(() => {
    mocks.isComputerReadableCalls.length = 0;
    mocks.openHandlers = null;
    vi.unstubAllGlobals();
  });

  it("passes poolRoute.owner to isComputerReadable when opening a member bot from the unfolded sidebar", async () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    const registry = AtomRegistry.make();
    const opened = vi.fn();
    const container = document.createElement("div");
    const root = createRoot(container);
    const scout = {
      kind: "member" as const,
      profile: {
        botId: "scout",
        role: "member",
        name: "Scout",
        environmentId: "env-hub",
        sessionThreadId: "thr-scout",
      },
    };
    try {
      await act(async () =>
        root.render(
          <RegistryContext.Provider value={registry}>
            <MobileBotRoster selectedKey={null} onOpenBot={opened} visible />
          </RegistryContext.Provider>,
        ),
      );
      await act(async () => mocks.openHandlers?.onOpenBot(scout));
      expect(mocks.isComputerReadableCalls).toContainEqual({
        environmentId: "env-hub",
        displayOnly: false,
        owner: mocks.poolOwner,
      });
      expect(opened).toHaveBeenCalledExactlyOnceWith(scout);
    } finally {
      await act(async () => root.unmount());
    }
  });
});
