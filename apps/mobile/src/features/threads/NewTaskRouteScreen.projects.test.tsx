// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { EnvironmentId, ProjectId } from "@goat2/contracts";
import type { EnvironmentProject } from "@goat2/client-runtime/state/shell";

// Owner report 2026-12-04 (TestFlight 29938977): the phone's "Choose project" list showed every
// checkout as its own project (GOAT-managed worktrees, the same repository once per machine, raw
// home paths), and on iPhone a floating "Search projects" pill sat over the end of the list.
// These tests render the real screen and GOAT 1's real project grouping; only React Native's
// primitives and the data hooks are replaced.

type MockProps = {
  readonly children?: ReactNode;
  readonly testID?: string;
  readonly style?: unknown;
  readonly className?: string;
};

function flatten(style: unknown): Record<string, unknown> {
  if (Array.isArray(style)) return Object.assign({}, ...style.map(flatten));
  return style && typeof style === "object" ? (style as Record<string, unknown>) : {};
}

const harness = vi.hoisted(() => ({
  defaultTarget: "env-lidge" as string | null,
  platform: { OS: "ios" as "ios" | "android" },
  appBarProps: null as null | Record<string, unknown>,
  selectDetail: (() => {}) as (route: unknown) => void,
  projects: [] as ReadonlyArray<unknown>,
  threads: [] as ReadonlyArray<unknown>,
  scopes: [] as ReadonlyArray<unknown>,
  environments: [] as ReadonlyArray<unknown>,
  flowEnvironments: [] as ReadonlyArray<unknown>,
  alerts: [] as unknown[][],
  prompts: [] as any[],
  selectedEnvironmentId: "env-mac",
  selectedEnvironmentChosen: false,
  dispatched: [] as unknown[],
}));

vi.mock("react-native", () => ({
  Platform: harness.platform,
  Keyboard: { dismiss: () => {} },
  View: (props: MockProps) => (
    <div data-class={props.className ?? ""} data-style={JSON.stringify(flatten(props.style))}>
      {props.children}
    </div>
  ),
  Pressable: (
    props: MockProps & { accessibilityLabel?: string; onPress?: () => void; disabled?: boolean },
  ) => (
    <button
      type="button"
      aria-label={props.accessibilityLabel}
      disabled={props.disabled}
      onClick={props.onPress}
    >
      {props.children}
    </button>
  ),
  TextInput: (props: {
    accessibilityLabel?: string;
    placeholder?: string;
    value?: string;
    autoFocus?: boolean;
    onChangeText?: (text: string) => void;
  }) => (
    <input
      aria-label={props.accessibilityLabel}
      placeholder={props.placeholder}
      data-autofocus={String(props.autoFocus === true)}
      value={props.value}
      onChange={(event) => props.onChangeText?.(event.currentTarget.value)}
    />
  ),
}));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 47, right: 0, bottom: 34, left: 0 }),
}));
vi.mock("@react-navigation/native", () => {
  const navigation = {
    canGoBack: () => true,
    goBack: () => {},
    navigate: () => {},
    dispatch: (action: unknown) => harness.dispatched.push(action),
    getParent: () => undefined,
    getState: () => ({ routeNames: ["NewTaskProject"], routes: [], index: 0 }),
  };
  return {
    StackActions: {
      push: (name: string, params?: object) => ({ type: "push", name, params }),
    },
    useIsFocused: () => true,
    useNavigation: () => navigation,
  };
});
vi.mock("../../components/ui/AppBar", () => ({
  AppBar: (props: Record<string, unknown>) => {
    harness.appBarProps = props;
    return <header>{String(props.title)}</header>;
  },
}));
vi.mock("../../components/ui/ScreenScrollView", () => ({
  ScreenScrollView: (
    props: MockProps & {
      contentContainerStyle?: unknown;
      automaticallyAdjustKeyboardInsets?: boolean;
      keyboardShouldPersistTaps?: string;
    },
  ) => (
    <div
      data-testid="project-list"
      data-content-style={JSON.stringify(flatten(props.contentContainerStyle))}
      data-keyboard-insets={String(props.automaticallyAdjustKeyboardInsets === true)}
      data-persist-taps={props.keyboardShouldPersistTaps}
    >
      {props.children}
    </div>
  ),
}));
vi.mock("../../components/ui/ScreenContent", () => ({
  ScreenContent: (props: { children: ReactNode }) => <>{props.children}</>,
}));
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { name: string }) => <span data-symbol={props.name} />,
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode }) => <span>{props.children}</span>,
}));
vi.mock("../../components/ui/NavigationRow", () => ({
  NavigationRow: (props: { title: string; subtitle?: string; onPress?: () => void }) => (
    <button type="button" aria-label={props.title} onClick={props.onPress}>
      <span>{props.title}</span>
      <span>{props.subtitle}</span>
    </button>
  ),
}));
vi.mock("../../components/ui/Button", () => ({
  Button: (props: { label: string; onPress?: () => void }) => (
    <button type="button" onClick={props.onPress}>
      {props.label}
    </button>
  ),
}));
vi.mock("../../components/ui/AppActivityIndicator", () => ({ AppActivityIndicator: () => null }));
vi.mock("../../components/ui/Dialog", () => ({
  alert: (...args: unknown[]) => void harness.alerts.push(args),
  prompt: (options: unknown) => void harness.prompts.push(options),
}));
vi.mock("../../components/ui/useAndroidControlSizing", () => ({
  useAndroidControlSizing: () => ({ scale: 1, mediumIconSize: 18 }),
}));
vi.mock("../../components/ProjectFavicon", () => ({ ProjectFavicon: () => <span /> }));
vi.mock("@goat2/client-runtime/operations/projects", () => ({
  availableScratchWorkspaceRoot: () => null,
}));
vi.mock("@goat2/client-runtime/state/projects", async (importOriginal) => ({
  ...(await importOriginal<object>()),
  isScratchProject: () => false,
}));
vi.mock("@goat2/client-runtime/state/runtime", () => ({
  isAtomCommandInterrupted: () => false,
  squashAtomCommandFailure: () => null,
}));
vi.mock("../../state/entities", () => ({
  useProjects: () => harness.projects,
  useServerConfigs: () => new Map(),
  useQuietThreadShells: () => harness.threads,
}));
vi.mock("../../state/projects", () => ({ projectEnvironment: { openScratch: {} } }));
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: () => async () => null }));
vi.mock("../../state/retarget-saved-draft", () => ({
  retargetSavedNewTaskDraft: async () => false,
}));
vi.mock("../../state/use-remote-environment-registry", () => ({
  useRemoteConnectionStatus: () => ({ connectedEnvironments: harness.environments }),
}));
vi.mock("../../state/workspace", () => ({
  useWorkspaceState: () => ({
    state: {
      isLoadingConnections: false,
      hasConnections: true,
      hasReadyEnvironment: true,
      connectionState: "connected",
      hasLoadedShellSnapshot: true,
      hasConnectingEnvironment: false,
      connectionError: null,
    },
  }),
}));
vi.mock("../prompt-links/usePromptLinkResolver", () => ({ usePromptLinkResolver: () => {} }));
vi.mock("../sharing/IncomingShareProvider", () => ({
  useIncomingShare: () => ({ getShare: () => null, releaseShareReservation: async () => {} }),
}));
vi.mock("../../state/execution-machine/useExecutionMachine", () => ({
  useExecutionMachine: () => ({
    primary: "env-mac",
    machines: [],
    environmentId: harness.defaultTarget,
    resolution: harness.defaultTarget
      ? { kind: "remote", name: "lidge" }
      : { kind: "unavailable", name: "lidge", reason: "offline" },
  }),
}));
vi.mock("./new-task-flow-provider", () => ({
  useNewTaskFlow: () => ({
    projectScopes: harness.scopes,
    selectedEnvironmentId: harness.selectedEnvironmentId,
    selectedEnvironmentChosen: harness.selectedEnvironmentChosen,
    setProject: () => {},
    environments: harness.flowEnvironments,
    fleetTarget: null,
  }),
}));
vi.mock("../connection/useConnectHubEntryLabel", () => ({
  useConnectHubEntryLabel: () => "Connect your hub",
}));
vi.mock("../workspace/useSelectWorkspaceDetail", () => ({
  useSelectWorkspaceDetail: () => (route: unknown) => harness.selectDetail(route),
}));
vi.mock("./thread-route-state", () => ({ isDraftThreadRoute: () => false }));

import { buildHomeProjectScopes } from "../home/homeThreadList";
import { NewTaskRouteScreen } from "./NewTaskRouteScreen";

function folderProject(environmentId: string, workspaceRoot: string): EnvironmentProject {
  return {
    environmentId: EnvironmentId.make(environmentId),
    id: ProjectId.make("goat2-folder:" + workspaceRoot),
    title: workspaceRoot.split("/").pop()!,
    workspaceRoot,
    repositoryIdentity: null,
    defaultModelSelection: null,
    scripts: [],
    createdAt: "2026-12-01T00:00:00.000Z",
    updatedAt: "2026-12-01T00:00:00.000Z",
  } as EnvironmentProject;
}

// The rows of the owner's screenshot, plus a worktree in a configured (non-default) folder that only
// its thread links back to its source.
const PROJECTS = [
  folderProject("env-mac", "/Users/jun/Developer/goat2"),
  folderProject("env-mac", "/Users/jun/.goat2/worktrees/goat2/goat2_p1_spawn_cua-375762a347e0af28"),
  folderProject("env-mac", "/Volumes/fast/wt/goat2/goat2_feature_x-1a2b3c4d5e6f7a8b"),
  folderProject("env-lidge", "/home/lidgeai/Developer/goat2"),
  folderProject(
    "env-lidge",
    "/home/lidgeai/.goat2/worktrees/goat2/goat2_no_pre_exec-a5eb898310ec7016",
  ),
  folderProject("env-ubuntu", "/home/ubuntu/Developer/goat2"),
  folderProject("env-ubuntu", "/home/ubuntu/Developer/goat2_review"),
  folderProject("env-mac", "/Users/jun/Developer/goat2_review"),
  folderProject("env-cpa", "/Users/cpa"),
];
// A worktree thread's card names its source (its project) and its worktree path.
const THREADS = [
  {
    environmentId: EnvironmentId.make("env-mac"),
    projectId: ProjectId.make("goat2-folder:/Users/jun/Developer/goat2"),
    worktreePath: "/Volumes/fast/wt/goat2/goat2_feature_x-1a2b3c4d5e6f7a8b",
  },
];
const ENVIRONMENTS = [
  ["env-mac", "juns-macbook-pro"],
  ["env-lidge", "lidge"],
  ["env-ubuntu", "pen-cc-01"],
  ["env-cpa", "cpa-mac"],
].map(([environmentId, environmentLabel]) => ({
  environmentId,
  environmentLabel,
  connectionState: "connected",
}));

let root: Root | null = null;
let container: HTMLDivElement;
let selected: unknown[] = [];

async function render() {
  await act(async () => {
    root!.render(<NewTaskRouteScreen route={{ params: undefined } as never} />);
  });
}

async function renderWith(params: Record<string, string>) {
  await act(async () => {
    root!.render(<NewTaskRouteScreen route={{ params } as never} />);
  });
}

function rows(): string[] {
  const list = container.querySelector('[data-testid="project-list"]')!;
  return [...list.querySelectorAll("button[aria-label]")]
    .map((button) => button.getAttribute("aria-label")!)
    .filter((label) => label !== "No project" && label !== "Folder path" && !label.startsWith("Clear"));
}

function rowText(title: string): string {
  return container.querySelector('button[aria-label="' + title + '"]')!.textContent ?? "";
}

async function search(text: string) {
  const input = container.querySelector<HTMLInputElement>('input[aria-label="Search projects"]')!;
  expect(input, "the Search projects field").not.toBeNull();
  await act(async () => {
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    setter.call(input, text);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  harness.defaultTarget = "env-lidge";
  harness.platform.OS = "ios";
  harness.appBarProps = null;
  harness.projects = PROJECTS;
  harness.threads = THREADS;
  harness.environments = ENVIRONMENTS;
  harness.flowEnvironments = [];
  harness.alerts = [];
  harness.prompts = [];
  harness.selectedEnvironmentId = "env-mac";
  harness.selectedEnvironmentChosen = false;
  harness.scopes = buildHomeProjectScopes({
    projects: PROJECTS,
    environmentId: null,
    projectGroupingMode: "repository",
  });
  selected = [];
  harness.dispatched = [];
  harness.selectDetail = (route) => selected.push(route);
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root?.unmount());
  root = null;
  container.remove();
});

describe("Choose project (phone new-thread flow)", () => {
  it("lists each project once: GOAT-managed worktrees fold into their source and one repository on several machines is one row", async () => {
    await render();

    expect(rows()).toEqual(["goat2", "goat2_review", "cpa"]);
    expect(container.querySelector('button[aria-label="No project"]')).not.toBeNull();
    expect(container.querySelector('button[aria-label="Folder path"]')).not.toBeNull();
    expect(container.textContent).not.toContain("goat2_p1_spawn_cua");
    expect(container.textContent).not.toContain("goat2_no_pre_exec");
    expect(container.textContent).not.toContain("goat2_feature_x");
  });

  it("names the machines a project is on instead of raw home paths", async () => {
    await render();

    expect(rowText("goat2")).toContain("juns-macbook-pro, lidge, pen-cc-01");
    // The selected machine (juns-macbook-pro) leads: a tap starts there.
    expect(rowText("goat2_review")).toContain("juns-macbook-pro, pen-cc-01");
    expect(rowText("cpa")).toContain("cpa-mac · ~");
    expect(container.textContent).not.toContain("/Users/");
    expect(container.textContent).not.toContain("/home/");
  });

  it("starts the new thread in the selected machine's checkout, never in a worktree", async () => {
    await render();

    await act(async () => {
      container.querySelector<HTMLButtonElement>('button[aria-label="goat2"]')!.click();
    });

    expect(selected).toEqual([
      {
        name: "Thread",
        params: {
          draft: {
            environmentId: "env-mac",
            projectId: "goat2-folder:/Users/jun/Developer/goat2",
            draftId: undefined,
            incomingShareId: undefined,
          },
        },
      },
    ]);
  });

  it("leads with the machine a tap starts on and starts there", async () => {
    harness.selectedEnvironmentId = "env-lidge";
    await render();

    expect(rowText("goat2")).toContain("lidge, juns-macbook-pro, pen-cc-01");
    await act(async () => {
      container.querySelector<HTMLButtonElement>('button[aria-label="goat2"]')!.click();
    });
    expect(selected).toMatchObject([
      {
        params: {
          draft: {
            environmentId: "env-lidge",
            projectId: "goat2-folder:/home/lidgeai/Developer/goat2",
          },
        },
      },
    ]);
  });

  // Owner P0 2026-12-12: a fleet machine picked for the new task without a copy of the draft's project lists only
  // its projects, and a tap starts the draft there.
  it("lists a picked fleet machine's projects and starts there", async () => {
    const studio = "goat2-fleet-remote:env-mac:mac-studio";
    const studioProjects = [
      folderProject(studio, "/Users/jun/Developer/goat2"),
      folderProject(studio, "/Users/jun/dotfiles"),
    ];
    harness.flowEnvironments = [
      {
        environmentId: studio,
        environmentLabel: "mac-studio",
        fleet: { environmentId: studio, label: "mac-studio", status: "online" },
      },
    ];
    harness.scopes = buildHomeProjectScopes({
      projects: [...PROJECTS, ...studioProjects],
      environmentId: null,
      projectGroupingMode: "repository",
    });
    await renderWith({ machine: studio });

    expect(rows()).toEqual(["goat2", "dotfiles"]);
    expect(harness.appBarProps?.subtitle).toBe("Projects on mac-studio");
    expect(rowText("goat2")).toContain("mac-studio");
    // Fleet machines offer both start locations; adding a registered project still needs a computer.
    expect(container.querySelector('button[aria-label="No project"]')).not.toBeNull();
    expect(container.querySelector('button[aria-label="Folder path"]')).not.toBeNull();
    const actions = harness.appBarProps!.actions as ReadonlyArray<{ onPress: () => void }>;
    await act(async () => actions[0]!.onPress());
    expect(harness.alerts).toEqual([
      [
        "Add the project on mac-studio from a computer",
        "This phone adds projects only on machines it is paired with. Add it on mac-studio from GOAT on a computer, or pair this phone with mac-studio.",
      ],
    ]);
    expect(harness.dispatched).toEqual([]);
    await act(async () => {
      container.querySelector<HTMLButtonElement>('button[aria-label="goat2"]')!.click();
    });
    expect(selected).toMatchObject([
      {
        params: {
          draft: { environmentId: studio, projectId: "goat2-folder:/Users/jun/Developer/goat2" },
        },
      },
    ]);
  });

  it("filters by project name, folder and machine name", async () => {
    await render();

    await search("lidge");
    expect(rows()).toEqual(["goat2"]);

    await search("REVIEW");
    expect(rows()).toEqual(["goat2_review"]);

    await search("no such project");
    expect(rows()).toEqual([]);
    expect(container.textContent).toContain("No matching projects");
  });

  it("puts search at the top of the list on iPhone, so nothing floats over the last row", async () => {
    await render();

    // The native header search becomes the iOS 26 bottom toolbar pill (AppBar.tsx compactSearch)
    // that covered the end of the list; the screen no longer hands its search to the header.
    expect(harness.appBarProps).not.toBeNull();
    expect(harness.appBarProps!.search).toBeUndefined();

    const list = container.querySelector('[data-testid="project-list"]')!;
    const field = list.querySelector('input[aria-label="Search projects"]');
    expect(field).not.toBeNull();
    expect(field!.getAttribute("data-autofocus")).toBe("false");
    const firstRow = list.querySelector('button[aria-label="goat2"]')!;
    expect(
      field!.compareDocumentPosition(firstRow) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();

    // Keyboard-safe: filtered rows scroll above the keyboard, and a tap on a row while typing lands.
    expect(list.getAttribute("data-keyboard-insets")).toBe("true");
    expect(list.getAttribute("data-persist-taps")).toBe("handled");
    // The end of the list clears the home indicator.
    const content = JSON.parse(list.getAttribute("data-content-style")!) as {
      paddingBottom: number;
    };
    expect(content.paddingBottom).toBeGreaterThanOrEqual(34);
  });

  it("keeps Android's top app bar search", async () => {
    harness.platform.OS = "android";
    await render();

    expect(harness.appBarProps!.search).toMatchObject({ placeholder: "Search projects" });
    expect(container.querySelector('input[aria-label="Search projects"]')).toBeNull();
    expect(rows()).toEqual(["goat2", "goat2_review", "cpa"]);
  });

  // Owner P0 2026-12-07: with another machine chosen for the new task, Add project opened on
  // whichever connected machine sorted first. It must open on the chosen machine, whose route
  // param also makes the 1-hop policy dial that machine (connection-surface.ts).
  it("opens Add project on the machine the new task runs on, from the header and the empty list", async () => {
    harness.selectedEnvironmentId = "env-lidge";
    await render();
    const actions = harness.appBarProps!.actions as ReadonlyArray<{ onPress: () => void }>;
    await act(async () => actions[0]!.onPress());
    expect(harness.dispatched).toEqual([
      { type: "push", name: "AddProject", params: { environmentId: "env-lidge" } },
    ]);

    harness.dispatched = [];
    harness.projects = [];
    harness.scopes = [];
    await render();
    const add = [...container.querySelectorAll("button")].find(
      (button) => button.textContent === "Add new project",
    )!;
    await act(async () => add.click());
    expect(harness.dispatched).toEqual([
      { type: "push", name: "AddProject", params: { environmentId: "env-lidge" } },
    ]);
  });

  // #5649: New thread fell back to the first project's machine (an offline Hub); Add project opened pinned to it, with
  // Local folder and every clone source disabled, while another machine was connected.
  it("does not pin Add project to an offline machine the new task only fell back to", async () => {
    harness.environments = ENVIRONMENTS.map((environment) =>
      environment.environmentId === "env-mac" ? { ...environment, connectionState: "error" } : environment,
    );
    await render();
    const actions = harness.appBarProps!.actions as ReadonlyArray<{ onPress: () => void }>;
    await act(async () => actions[0]!.onPress());
    expect(harness.dispatched).toEqual([{ type: "push", name: "AddProject", params: undefined }]);
  });

  it("keeps an offline machine a person chose for the new task (owner P0 2026-12-07)", async () => {
    harness.selectedEnvironmentChosen = true;
    harness.environments = ENVIRONMENTS.map((environment) =>
      environment.environmentId === "env-mac" ? { ...environment, connectionState: "error" } : environment,
    );
    await render();
    const actions = harness.appBarProps!.actions as ReadonlyArray<{ onPress: () => void }>;
    await act(async () => actions[0]!.onPress());
    expect(harness.dispatched).toEqual([
      { type: "push", name: "AddProject", params: { environmentId: "env-mac" } },
    ]);
  });

  it("keeps the default machine when no machine is connected, so Add project says why", async () => {
    harness.environments = ENVIRONMENTS.map((environment) => ({ ...environment, connectionState: "error" }));
    await render();
    const actions = harness.appBarProps!.actions as ReadonlyArray<{ onPress: () => void }>;
    await act(async () => actions[0]!.onPress());
    expect(harness.dispatched).toEqual([
      { type: "push", name: "AddProject", params: { environmentId: "env-mac" } },
    ]);
  });

  // A healthy saved machine waits in "available" until something asks for it (1-hop policy); naming it in the route
  // is what dials it (#4208), so a default that is only undialed or still connecting stays named.
  it("keeps a default machine that is only waiting to be dialed or still connecting", async () => {
    for (const phase of ["available", "connecting"]) {
      harness.dispatched = [];
      harness.environments = ENVIRONMENTS.map((environment) =>
        environment.environmentId === "env-mac" ? { ...environment, connectionState: phase } : environment,
      );
      await render();
      const actions = harness.appBarProps!.actions as ReadonlyArray<{ onPress: () => void }>;
      await act(async () => actions[0]!.onPress());
      expect(harness.dispatched).toEqual([
        { type: "push", name: "AddProject", params: { environmentId: "env-mac" } },
      ]);
    }
  });
});


it("offers No project and folder path on a paired machine with zero projects", async () => {
  harness.selectedEnvironmentId = "env-lidge";
  harness.projects = []; harness.scopes = [];
  await render();
  expect(container.querySelector('button[aria-label="Folder path"]')).not.toBeNull();
  const button = container.querySelector<HTMLButtonElement>('button[aria-label="No project"]');
  expect(button).not.toBeNull();
  await act(async () => button!.click());
  expect(selected).toMatchObject([{ params: { draft: { environmentId: "env-lidge", projectId: "goat2-folder:~" } } }]);
});

it.each([["/home/lidgeai/Developer/goat2", null], ["", "Enter a folder path"], ["src", "Enter a full folder path"]])("validates folder path %s", async (path, error) => {
  harness.selectedEnvironmentId = "env-lidge"; harness.projects = []; harness.scopes = [];
  await render();
  const button = container.querySelector<HTMLButtonElement>('button[aria-label="Folder path"]');
  expect(button).not.toBeNull();
  await act(async () => button!.click());
  await act(async () => harness.prompts[0].onConfirm(path));
  if (error) { expect(harness.alerts[0]?.[0]).toBe(error); expect(selected).toEqual([]); }
  else expect(selected).toMatchObject([{ params: { draft: { environmentId: "env-lidge", projectId: "goat2-folder:/home/lidgeai/Developer/goat2" } } }]);
});

it("selects No project on a fleet machine", async () => {
  const studio = "goat2-fleet-remote:env-mac:mac-studio";
  harness.flowEnvironments = [{ environmentId: studio, environmentLabel: "mac-studio", fleet: { environmentId: studio, label: "mac-studio", status: "online" } }];
  harness.projects = []; harness.scopes = [];
  await renderWith({ machine: studio });
  const button = container.querySelector<HTMLButtonElement>('button[aria-label="No project"]');
  expect(button).not.toBeNull();
  await act(async () => button!.click());
  expect(selected).toMatchObject([{ params: { draft: { environmentId: studio, projectId: "goat2-folder:~" } } }]);
});

it("selects a typed folder on a fleet machine", async () => {
  const studio = "goat2-fleet-remote:env-mac:mac-studio";
  harness.flowEnvironments = [{ environmentId: studio, environmentLabel: "mac-studio", fleet: { environmentId: studio, label: "mac-studio", status: "online" } }];
  harness.projects = []; harness.scopes = [];
  await renderWith({ machine: studio });
  const button = container.querySelector<HTMLButtonElement>('button[aria-label="Folder path"]');
  expect(button).not.toBeNull();
  await act(async () => button!.click());
  await act(async () => harness.prompts[0].onConfirm("/srv/work"));
  expect(selected).toMatchObject([{ params: { draft: { environmentId: studio, projectId: "goat2-folder:/srv/work" } } }]);
});

it("opens the first project picker on the resolved machine before a draft exists", async () => {
  await renderWith({ defaultMachine: "1" });
  expect(container.textContent).toContain("Start in the default folder on lidge");
});
it("blocks the initial project picker when the default is offline", async () => {
  harness.defaultTarget = null;
  await renderWith({ defaultMachine: "1" });
  expect(container.textContent).toContain("lidge is offline.");
  expect(container.querySelector('button[aria-label="No project"]')).toBeNull();
});
