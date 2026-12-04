import "~/index.css";
import { createMemoryHistory } from "@tanstack/react-router";
import { scopeProjectRef } from "@goat/client-runtime/environment";
import * as Effect from "effect/Effect";
import { ProjectId, ProviderInstanceId, WS_METHODS } from "@goat/contracts";
import { DEFAULT_CLIENT_SETTINGS } from "@goat/contracts/settings";
import type * as Context from "effect/Context";
import { expect, it, vi } from "vite-plus/test";
import { page, userEvent } from "vite-plus/test/browser";

import { AppRoot } from "~/AppRoot";
// The draft route loads ChatView lazily; importing it here keeps its first transform out of the test's timeout.
import "~/components/ChatView";
import { DraftId, useComposerDraftStore } from "~/composerDraftStore";
import { __setClientSettingsForTests } from "~/hooks/useSettings";
import { getRouter } from "~/router";
import { useUiStateStore } from "~/uiStateStore";
import {
  ENVIRONMENT_ID,
  PROJECT_ID,
  installFakeEnvironment,
  rpcRequests,
  type FakeDriver,
} from "../../../test/fakeEnvironment";
import { render } from "../../../test/render";

// The socket is the only fake layer; see test/appScenarios.renders.tsx.
vi.mock(
  "../../../../../packages/client-runtime/src/connection/driver.ts",
  async (importOriginal) => {
    const [actual, { fakeDriver }, Layer] = await Promise.all([
      importOriginal<{ readonly ConnectionDriver: Context.Key<unknown, FakeDriver> }>(),
      import("../../../test/fakeEnvironment"),
      import("effect/Layer"),
    ]);
    return { ...actual, layer: Layer.succeed(actual.ConnectionDriver, fakeDriver) };
  },
);

vi.mock(import("~/rpc/requestLatencyState"), async (original) => ({
  ...(await original()),
  trackRpcRequestSent: () => {},
}));

it("the new-thread project picker follows the manual sidebar project order", async () => {
  using _environment = installFakeEnvironment([], {
    capabilities: { superRoomSessions: true, superRoomMemberModels: true },
    rpc: {
      [WS_METHODS.superRoomChange]: () => Effect.void,
      [WS_METHODS.superRoomRead]: () =>
        Effect.succeed({
          enabled: true,
          limit: 2,
          members: [],
          messages: [],
          deliveries: [],
          providers: [
            {
              handle: ProviderInstanceId.make("tester"),
              label: "Tester",
              modelSelection: { instanceId: ProviderInstanceId.make("tester"), model: "one" },
              selectionSource: "manual" as const,
              models: [
                { slug: "one", name: "One" },
                {
                  slug: "two",
                  name: "Two",
                  capabilities: {
                    optionDescriptors: [
                      {
                        id: "reasoningEffort",
                        type: "select" as const,
                        role: "reasoning" as const,
                        label: "Effort",
                        options: [{ id: "high", label: "High" }],
                      },
                    ],
                  },
                },
              ],
            },
          ],
        }),
    },
    extraProjects: [
      { id: ProjectId.make("project-alpha"), title: "alpha" },
      { id: ProjectId.make("project-beta"), title: "beta" },
    ],
  });
  __setClientSettingsForTests({
    ...DEFAULT_CLIENT_SETTINGS,
    onboardingCompletedAt: "2026-01-01T00:00:00.000Z",
    sidebarProjectSortOrder: "manual",
  });
  useUiStateStore.setState({
    projectOrder: [
      `${ENVIRONMENT_ID}:/workspace/beta`,
      `${ENVIRONMENT_ID}:/workspace/render`,
      `${ENVIRONMENT_ID}:/workspace/alpha`,
    ],
  });
  using _order = { [Symbol.dispose]: () => useUiStateStore.setState({ projectOrder: [] }) };
  const draftId = DraftId.make("draft-manual-order");
  useComposerDraftStore
    .getState()
    .setProjectDraftThreadId(scopeProjectRef(ENVIRONMENT_ID, PROJECT_ID), draftId);

  const router = getRouter(createMemoryHistory({ initialEntries: [`/draft/${draftId}`] }));
  await router.load();
  await using _app = await render(<AppRoot router={router} />, {
    // AppRoot brings its own router.
    router: false,
  });
  // The shell snapshot has arrived once the sidebar lists the project.
  await expect.element(page.getByText("render", { exact: true }).first()).toBeVisible();
  const trigger = document.querySelector<HTMLElement>("[data-draft-project-trigger]");
  if (!trigger) throw new Error("The draft project picker did not render.");
  const room = page.getByRole("button", { name: "New group chat" });
  const originalWidth = window.innerWidth,
    originalHeight = window.innerHeight;
  try {
    for (const width of [1100, 760]) {
      await page.viewport(width, 760);
      await expect.element(room).toBeVisible();
      const projectBox = trigger.getBoundingClientRect();
      const roomBox = room.element().getBoundingClientRect();
      expect(trigger.closest("h1")).not.toBeNull();
      expect(roomBox.top).toBeGreaterThanOrEqual(projectBox.bottom);
    }
  } finally {
    await page.viewport(originalWidth, originalHeight);
  }
  await userEvent.click(page.elementLocator(trigger));
  await expect.element(page.getByRole("option", { name: "beta" })).toBeVisible();

  // The draft's own project leads; the rest keep the sidebar's order.
  await vi.waitFor(() => {
    expect(
      page
        .getByRole("option")
        .elements()
        .map((option) => option.textContent),
    ).toEqual([
      "Add project",
      expect.stringMatching(/render$/),
      expect.stringMatching(/beta$/),
      expect.stringMatching(/alpha$/),
    ]);
  });
  await userEvent.keyboard("{Escape}");
  const editor = page.getByTestId("composer-editor");
  await editor.fill("Test draft");
  await expect.element(room).not.toBeInTheDocument();
  await editor.fill("");
  await expect.element(room).toBeVisible();
  expect(room.element().parentElement?.textContent).toContain("/ commands. Or New group chat");
  await room.click();
  const dialog = page.getByRole("dialog");
  const confirm = dialog.getByRole("button", { name: "Create", exact: true });
  await expect.element(confirm).toBeDisabled();
  await dialog.getByRole("combobox", { name: "Model" }).click();
  await page.getByRole("option", { name: "Two · two" }).click();
  await dialog.getByRole("combobox", { name: "Effort" }).click();
  await page.getByRole("option", { name: "High" }).click();
  await confirm.click();
  await vi.waitFor(() => expect(router.state.location.pathname).toContain("/super-room/"));
  expect(rpcRequests(WS_METHODS.superRoomChange)).toEqual([
    {
      projectId: PROJECT_ID,
      roomId: new URLSearchParams(router.state.location.searchStr).get("roomId"),
      change: {
        kind: "create",
        selections: [
          {
            instanceId: "tester",
            model: "two",
            options: [{ id: "reasoningEffort", value: "high" }],
          },
        ],
      },
    },
  ]);
  await router.navigate({ to: "/draft/$draftId", params: { draftId } });
  await room.click();
  await expect.element(confirm).toBeEnabled();
  expect(dialog.getByRole("combobox", { name: "Model" }).element().textContent).toContain("Two");
  expect(dialog.getByRole("combobox", { name: "Effort" }).element().textContent).toContain("High");
  await dialog.getByRole("checkbox").click();
  await userEvent.keyboard("{Escape}");
  await room.click();
  await expect.element(dialog.getByRole("checkbox")).toBeChecked();
  await expect.element(confirm).toBeEnabled();
});
