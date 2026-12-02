import { EnvironmentId, ProjectId, ProviderInstanceId } from "@goat/contracts";
import { GTProvider } from "gt-react";
import { useState } from "react";
import { describe, expect, it, vi } from "vite-plus/test";
import { page, userEvent } from "vite-plus/test/browser";

import "~/index.css";
import { render } from "../../../test/render";
import chinese from "../../i18n/translations/zh.json";
import { buildSidebarProjectSnapshots } from "../../sidebarProjectGrouping";
import type { Project } from "../../types";
import { SidebarProvider } from "../ui/sidebar";
import { TooltipProvider } from "../ui/tooltip";
import { SidebarProjectScope } from "./SidebarProjectScope";

vi.mock("../ProjectFavicon", () => ({
  ProjectFavicon: ({ project }: { project: { title: string } }) => (
    <span data-testid={`icon-${project.title}`} />
  ),
}));

const environmentId = EnvironmentId.make("test-environment");
const projects: Project[] = ["Alpha", "Alpine"].map((title) => ({
  id: ProjectId.make(title),
  environmentId,
  title,
  workspaceRoot: `/test/${title}`,
  repositoryIdentity: null,
  defaultModelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "test" },
  createdAt: "2026-01-01T00:00:00.000Z",
  updatedAt: "2026-01-01T00:00:00.000Z",
  scripts: [],
}));
const groups = buildSidebarProjectSnapshots({
  projects,
  settings: { sidebarProjectGroupingMode: "repository", sidebarProjectGroupingOverrides: {} },
  primaryEnvironmentId: environmentId,
  resolveEnvironmentLabel: () => "Local",
});

function ScopeFixture({ projectGroups = groups }: { projectGroups?: typeof groups }) {
  const [keys, setKeys] = useState<readonly string[]>([]);
  return (
    <TooltipProvider>
      <SidebarProvider>
        <div>
          <SidebarProjectScope
            onAddProject={() => {}}
            projectGroups={projectGroups}
            scopedProjectGroups={projectGroups.filter((group) => keys.includes(group.projectKey))}
            projectScopeKeys={keys}
            setProjectScopeKeys={setKeys}
            openProjectSettings={() => {}}
            showProjectEnvironments={false}
            primaryEnvironmentId={environmentId}
            environmentMachineById={new Map()}
          />
        </div>
      </SidebarProvider>
    </TooltipProvider>
  );
}

describe("sidebar project scope", () => {
  it("keeps archived projects out of the picker while leaving them available to the sidebar", async () => {
    const archived = { ...groups[1]!, archived: true };
    await using screen = await render(<ScopeFixture projectGroups={[groups[0]!, archived]} />, {
      // The picker does not navigate in this test.
      router: false,
    });
    await userEvent.click(screen.getByRole("combobox", { name: "Filter threads by project" }));
    await expect.element(page.getByRole("option", { name: "Alpha" })).toBeInTheDocument();
    await expect.element(page.getByRole("option", { name: "Alpine" })).not.toBeInTheDocument();
  });
  it("keeps the query and menu open while shift-clicking projects and shows both icons", async () => {
    await using screen = await render(<ScopeFixture />, {
      // The picker does not navigate in this test.
      router: false,
    });
    await userEvent.click(screen.getByRole("combobox", { name: "Filter threads by project" }));
    const search = page.getByRole("combobox", { name: "Search projects" });
    await userEvent.fill(search, "Al");
    await userEvent.keyboard("{Shift>}");
    await userEvent.click(
      page.getByRole("option", { name: "Alpha" }).getByText("Alpha", { exact: true }),
    );
    await expect.element(search).toHaveValue("Al");
    await userEvent.click(
      page.getByRole("option", { name: "Alpine" }).getByText("Alpine", { exact: true }),
    );
    await userEvent.keyboard("{/Shift}");
    await expect.element(search).toHaveValue("Al");
    const trigger = screen.getByRole("combobox", {
      name: "Filter threads by project: Alpha, Alpine",
    });
    await expect.element(trigger.getByTestId("icon-Alpha")).toBeInTheDocument();
    await expect.element(trigger.getByTestId("icon-Alpine")).toBeInTheDocument();
  });
});

it("localizes the scope tooltip and keeps the selected project name intact", async () => {
  await using screen = await render(
    <GTProvider locale="zh" translations={{ zh: chinese }}>
      <ScopeFixture />
    </GTProvider>,
    { router: false },
  );
  const trigger = screen.getByRole("combobox", { name: "按项目筛选线程" });
  await userEvent.hover(trigger);
  await expect.element(page.getByText("按项目筛选线程", { exact: true })).toBeVisible();
  await trigger.click();
  await page.getByRole("option", { name: "Alpha" }).click();
  await expect.element(trigger).not.toBeInTheDocument();
  await expect
    .element(screen.getByRole("combobox", { name: "按项目筛选线程：Alpha" }))
    .toBeVisible();
});
