import { expect, test, type Page } from "@playwright/test";

const projectRoot = "/Users/jun/code/goat";
const toolsRoot = "/work/shared tools";
const notesRoot = "/work/team-notes";

interface RecordedStart {
  type: string;
  clientRequestId: string;
  projectId?: string;
  cwd?: string;
  additionalWorkspaceRoots?: string[];
}
interface RecordedHost {
  received: RecordedStart[];
  world: {
    threads: Record<string, { card: { id: string; engine: { cwd: string; additionalWorkspaceRoots?: string[] } } }>;
    projects: { id: string; workspaceRoot: string }[];
  };
}

function newChat(page: Page) {
  return page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New chat" }).click();
}

function picker(page: Page) {
  return page.locator("[data-workspace-picker]");
}

async function openDraft(page: Page) {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await newChat(page);
}

async function openNewWorkspace(page: Page) {
  await picker(page).click();
  await page.getByRole("button", { name: "New workspace", exact: true }).click();
}

async function addFolder(page: Page, folder: string) {
  await page.getByRole("textbox", { name: "Folder path" }).fill(folder);
  await page.getByRole("button", { name: "Add", exact: true }).click();
}

async function send(page: Page, prompt: string) {
  const field = page.getByRole("textbox", { name: "Message", exact: true });
  await field.fill(prompt);
  await field.press("Enter");
  await expect(page.locator("[data-new-thread-hero]")).toHaveCount(0);
}

async function starts(page: Page) {
  return page.evaluate(() =>
    (window as unknown as { __goat2Fake: RecordedHost }).__goat2Fake.received.filter((frame) => frame.type === "start_thread"));
}

async function createTeamWorkspace(page: Page) {
  await page.locator("[data-draft-project-trigger]").click();
  await page.getByRole("option", { name: "goat", exact: true }).click();
  await openNewWorkspace(page);
  await page.getByRole("textbox", { name: "Workspace name" }).fill("Client and service");
  await addFolder(page, toolsRoot);
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(picker(page)).toContainText("Client and service");
}

test("two independent chats reuse a named workspace and keep their folders after edits and removal", async ({ page }) => {
  await openDraft(page);
  await createTeamWorkspace(page);
  const heading = page.locator("[data-new-thread-hero] h1");
  const nameEnd = await heading.getByText("Client and service", { exact: true }).evaluate((name) => {
    const range = document.createRange();
    range.selectNodeContents(name);
    return range.getBoundingClientRect().right;
  });
  const question = await heading.getByText("?", { exact: true }).boundingBox();
  expect(question?.x).toBeGreaterThanOrEqual(nameEnd);
  await send(page, "Work across client and service");
  await newChat(page);
  await expect(picker(page)).toContainText("Client and service");
  await send(page, "A separate conversation in the same folders");
  const firstStarts = await starts(page);
  expect(firstStarts).toHaveLength(2);
  for (const start of firstStarts) {
    expect(start).toMatchObject({ cwd: projectRoot, projectId: "goat", additionalWorkspaceRoots: [toolsRoot] });
  }
  expect(firstStarts[0]?.clientRequestId).not.toBe(firstStarts[1]?.clientRequestId);

  await newChat(page);
  await picker(page).click();
  await page.locator("[data-workspace-edit]").click();
  await page.getByRole("textbox", { name: "Workspace name" }).fill("Delivery");
  await addFolder(page, notesRoot);
  await page.locator(`[data-workspace-primary="${toolsRoot}"]`).click();
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(picker(page)).toContainText("Delivery");
  await send(page, "Use the service as the primary directory");
  const later = (await starts(page)).at(-1);
  expect(later?.cwd).toBe(toolsRoot);
  expect(later?.projectId).toBeUndefined();
  expect(later?.additionalWorkspaceRoots).toEqual([projectRoot, notesRoot]);

  await newChat(page);
  await picker(page).click();
  await page.locator("[data-workspace-edit]").click();
  await page.getByRole("button", { name: "Remove workspace", exact: true }).click();
  await page.getByRole("button", { name: "Remove", exact: true }).click();
  await expect(picker(page)).not.toContainText("Delivery");

  const catalog = await page.evaluate(() => {
    const host = (window as unknown as { __goat2Fake: RecordedHost }).__goat2Fake;
    const chats = host.received.filter((frame) => frame.type === "start_thread").map((frame) => host.world.threads["t-" + frame.clientRequestId]?.card.engine);
    return { chats, projects: host.world.projects.map((p) => p.workspaceRoot), commands: host.received.map((f) => f.type) };
  });
  expect(catalog.chats).toEqual([
    expect.objectContaining({ cwd: projectRoot, additionalWorkspaceRoots: [toolsRoot] }),
    expect.objectContaining({ cwd: projectRoot, additionalWorkspaceRoots: [toolsRoot] }),
    expect.objectContaining({ cwd: toolsRoot, additionalWorkspaceRoots: [projectRoot, notesRoot] }),
  ]);
  expect(catalog.projects).toContain(projectRoot);
  expect(catalog.commands).not.toContain("open_project_folder");
  expect(catalog.commands).not.toContain("delete_project");
  expect(catalog.commands).not.toContain("delete_thread");
});

test("workspace selection remains available after reopening and can be switched off", async ({ page }) => {
  await openDraft(page);
  await createTeamWorkspace(page);
  await page.reload();
  await newChat(page);
  await expect(picker(page)).toContainText("Client and service");

  await picker(page).click();
  await page.getByRole("button", { name: "Use project folder", exact: true }).click();
  await expect(picker(page)).not.toContainText("Client and service");
  await picker(page).click();
  await page.locator("[data-workspace-name]").filter({ hasText: "Client and service" }).click();
  await expect(picker(page)).toContainText("Client and service");
  await send(page, "Reopen my workspace");
  await expect.poll(() => starts(page)).toMatchObject([{ cwd: projectRoot, additionalWorkspaceRoots: [toolsRoot] }]);
});

test("a legacy draft keeps its project and additional folders when no named workspace exists", async ({ page }) => {
  await page.addInitScript(({ projectRoot, toolsRoot }) => {
    localStorage.setItem("goat2:new-thread-workspace:v1", JSON.stringify({
      projectId: "goat", projectRoot, explicit: true, roots: [toolsRoot],
      workspace: { envMode: "local", branch: null, worktreePath: null, startFromOrigin: false },
    }));
  }, { projectRoot, toolsRoot });
  await openDraft(page);
  await send(page, "Continue an old draft");
  await expect.poll(() => starts(page)).toMatchObject([{ projectId: "goat", cwd: projectRoot, additionalWorkspaceRoots: [toolsRoot] }]);
});

test("desktop folder multiselection ignores cancellation and duplicates", async ({ page }) => {
  await openDraft(page);
  await page.locator("[data-draft-project-trigger]").click();
  await page.getByRole("option", { name: "goat", exact: true }).click();
  await page.evaluate(({ projectRoot, toolsRoot, notesRoot }) => {
    const picks = [[], [projectRoot, toolsRoot, notesRoot, toolsRoot]];
    window.goat2Desktop = {
      platform: "darwin",
      revealWindow: async () => {},
      setNotificationBadge: async () => {},
      pickFolders: async () => picks.shift() ?? [],
    };
  }, { projectRoot, toolsRoot, notesRoot });
  await openNewWorkspace(page);
  const editor = page.locator("[data-workspace-editor]");
  await editor.getByRole("textbox", { name: "Workspace name" }).fill("Picked together");
  const browse = editor.getByRole("button", { name: "Browse…" });
  await browse.click();
  await expect(editor.locator("li")).toHaveCount(1);
  await browse.click();
  await expect(editor.locator("li")).toHaveCount(3);
  await editor.getByRole("button", { name: "Save", exact: true }).click();
  await send(page, "Use all the selected folders");
  await expect.poll(() => starts(page)).toMatchObject([{ projectId: "goat", cwd: projectRoot, additionalWorkspaceRoots: [toolsRoot, notesRoot] }]);
});
