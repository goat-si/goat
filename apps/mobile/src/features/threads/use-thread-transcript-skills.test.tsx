import { RegistryContext, useAtomValue } from "@effect/atom-react";
import {
  EnvironmentId,
  ProjectId,
  ProviderDriverKind,
  ProviderInstanceId,
  type ServerProvider,
} from "@goat2/contracts";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";
import { useThreadTranscriptSkills } from "./use-thread-transcript-skills";

const fixture = vi.hoisted(() => ({ scan: vi.fn() }));

vi.mock("../../state/provider-workspace-snapshot-refresh", async () => {
  const { createProviderWorkspaceSnapshotRefreshAtomFamily } =
    await import("@goat2/client-runtime/providerSkills");
  return {
    providerWorkspaceSnapshotRefresh: createProviderWorkspaceSnapshotRefreshAtomFamily({
      providers: () => providersAtom,
      refreshProviders: {
        label: "load workspace skills",
        run: async (registry) => {
          const providers: ReadonlyArray<ServerProvider> = await fixture.scan();
          registry.set(providersAtom, providers);
          return AsyncResult.success({ providers });
        },
      },
    }),
  };
});

const environmentId = EnvironmentId.make("remote");
const instanceId = ProviderInstanceId.make("codex");
const cwd = "/checkout";
const skillPath = "/checkout/.agents/skills/review/SKILL.md";
const provider = {
  instanceId,
  driver: ProviderDriverKind.make("codex"),
  enabled: true,
  installed: true,
  version: "1.0.0",
  status: "ready",
  auth: { status: "authenticated" },
  checkedAt: "2026-01-01T00:00:00.000Z",
  models: [],
  slashCommands: [],
  skills: [],
  catalogDigest: "A",
} as const satisfies ServerProvider;
const providersAtom = Atom.make<ReadonlyArray<ServerProvider>>([provider]);

function Transcript({
  connected,
  withoutComposer,
  threadCwd = cwd,
  draft = false,
}: {
  readonly connected: boolean;
  readonly withoutComposer: boolean;
  readonly threadCwd?: string | null;
  readonly draft?: boolean;
}) {
  const providers = useAtomValue(providersAtom);
  const skills = useThreadTranscriptSkills(
    {
      environmentId,
      connectionStateLabel: connected ? "connected" : "offline",
      selectedThread: {
        modelSelection: { instanceId },
        projectId: ProjectId.make("project"),
      },
      threadCwd,
      projectWorkspaceRoot: "/project",
      ...(draft ? { draftMode: {} as never } : {}),
      serverConfig: { providers },
    },
    withoutComposer,
  );
  return (
    <>
      {skills.map((skill) => (
        <a key={skill.path} href={skill.path}>
          {skill.name}
        </a>
      ))}
    </>
  );
}

it("restores a project skill link in a cold connected transcript without a composer", async () => {
  const environment = globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean };
  const previousAct = environment.IS_REACT_ACT_ENVIRONMENT;
  environment.IS_REACT_ACT_ENVIRONMENT = true;
  const registry = AtomRegistry.make();
  const element = document.createElement("div");
  const root = createRoot(element);
  const reply = Promise.withResolvers<ReadonlyArray<ServerProvider>>();
  fixture.scan.mockReset().mockReturnValue(reply.promise);
  try {
    await act(async () =>
      root.render(
        <RegistryContext.Provider value={registry}>
          <Transcript connected withoutComposer />
        </RegistryContext.Provider>,
      ),
    );
    expect(element.textContent).toBe("");
    await act(async () => {
      reply.resolve([
        {
          ...provider,
          workspaceSnapshots: [
            {
              cwd,
              checkedAt: "2026-01-01T00:00:01.000Z",
              slashCommands: [],
              skills: [{ name: "review", path: skillPath, enabled: true }],
            },
          ],
        },
      ]);
    });
    expect(element.querySelector(`a[href="${skillPath}"]`)?.textContent).toBe("review");
  } finally {
    await act(async () => root.unmount());
    registry.dispose();
    if (previousAct === undefined) delete environment.IS_REACT_ACT_ENVIRONMENT;
    else environment.IS_REACT_ACT_ENVIRONMENT = previousAct;
  }
});

async function renderScans(props: { readonly threadCwd: string | null; readonly draft: boolean }) {
  const environment = globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean };
  const previousAct = environment.IS_REACT_ACT_ENVIRONMENT;
  environment.IS_REACT_ACT_ENVIRONMENT = true;
  const registry = AtomRegistry.make();
  const root = createRoot(document.createElement("div"));
  fixture.scan.mockReset().mockResolvedValue([provider]);
  try {
    await act(async () =>
      root.render(
        <RegistryContext.Provider value={registry}>
          <Transcript connected withoutComposer threadCwd={props.threadCwd} draft={props.draft} />
        </RegistryContext.Provider>,
      ),
    );
    return fixture.scan.mock.calls.length;
  } finally {
    await act(async () => root.unmount());
    registry.dispose();
    if (previousAct === undefined) delete environment.IS_REACT_ACT_ENVIRONMENT;
    else environment.IS_REACT_ACT_ENVIRONMENT = previousAct;
  }
}

it("does not scan the project root for a thread whose own folder is unknown", async () => {
  // A worktree still being prepared (or a remote thread) has no thread cwd: never the main checkout.
  expect(await renderScans({ threadCwd: null, draft: false })).toBe(0);
});

it("scans the project root for a new task's draft", async () => {
  expect(await renderScans({ threadCwd: null, draft: true })).toBeGreaterThan(0);
});
