// @vitest-environment jsdom
import { act, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { beforeAll, afterEach, describe, expect, it, vi } from "vitest";
import { ModelPicker as DeferredModelPicker } from "../providers/deferredModelPicker.ts";
import type { Project, ProjectScript } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { demoProviderEntries, FakeProviders } from "../host/fakeProviders.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { ClientFrame } from "../host/wire.ts";
import { ProvidersProvider } from "../providers/context.tsx";
import { hostProviderPort, type HostProviderPort } from "../providers/hostProviderPort.ts";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import { ProjectsSettingsMain, projectRemovalQuestion } from "./ProjectsSettingsPage.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const surfacesMocks = vi.hoisted(() => ({
  confirmDialog: vi.fn<(message: string, options?: { readonly variant?: string }) => Promise<boolean>>(),
  projectSettingsToast: vi.fn<(type: "error" | "warning" | "info" | "success", title: string, description?: string) => void>(),
  projectTitleNeedsUpdate: vi.fn<(title: string, hasCustomTitle: boolean, nextTitle: string, wasEdited: boolean) => boolean>(),
  hasFavoriteEditorBridge: vi.fn<() => boolean>(),
  openPathInFavoriteEditor: vi.fn<(cwd: string, projectRoot?: string) => Promise<void>>(),
}));

vi.mock("../surfaces.ts", () => ({
  confirmDialog: surfacesMocks.confirmDialog,
  projectSettingsToast: surfacesMocks.projectSettingsToast,
  projectTitleNeedsUpdate: surfacesMocks.projectTitleNeedsUpdate,
  hasFavoriteEditorBridge: surfacesMocks.hasFavoriteEditorBridge,
  openPathInFavoriteEditor: surfacesMocks.openPathInFavoriteEditor,
}));

function resetSurfaceMocks(): void {
  surfacesMocks.confirmDialog.mockReset().mockResolvedValue(true);
  surfacesMocks.projectSettingsToast.mockReset();
  surfacesMocks.projectTitleNeedsUpdate
    .mockReset()
    .mockImplementation((title, custom, next, edited) => edited && (title !== next || custom !== true));
  surfacesMocks.hasFavoriteEditorBridge.mockReset().mockReturnValue(false);
  surfacesMocks.openPathInFavoriteEditor.mockReset().mockResolvedValue(undefined);
}

resetSurfaceMocks();

const cleanups: Array<() => void> = [];
const NOW = "2026-12-01T12:00:00.000Z";

afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  document.body.innerHTML = "";
  delete window.goat2Desktop;
  vi.restoreAllMocks();
  resetSurfaceMocks();
});

function makeProject(
  overrides: Partial<Project> & { readonly id: string; readonly title: string; readonly workspaceRoot: string },
): Project {
  return { defaultModelSelection: null, scripts: [], createdAt: NOW, updatedAt: NOW, deletedAt: null, ...overrides };
}

async function flush(ms = 30): Promise<void> {
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, ms));
  });
}

function makeHarness(options?: {
  readonly projects?: Project[];
  readonly projectsRefused?: string;
  readonly withProviders?: boolean;
  readonly withWorktrees?: boolean;
  readonly mountProviderPort?: boolean;
}): { readonly fake: FakeHost; readonly client: HostClient; readonly port: HostProviderPort | null } {
  const world = demoWorld();
  if (options?.projectsRefused !== undefined) {
    world.projectsRefused = options.projectsRefused;
    world.projects = [];
  } else {
    world.projects = options?.projects ? options.projects.map((p) => ({ ...p, scripts: [...p.scripts] })) : [];
  }
  if (options?.withProviders) world.providers = new FakeProviders(demoProviderEntries(NOW));
  else delete world.providers;

  const fake = new FakeHost(world, { runStepMs: 60_000, now: () => NOW });
  if (options?.withWorktrees) fake.enableWorktreeInventoryScene();
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  const port = options?.mountProviderPort || options?.withProviders ? hostProviderPort(client) : null;
  cleanups.push(() => {
    port?.dispose();
    client.close();
  });
  return { fake, client, port };
}

async function renderPage(
  client: HostClient,
  options?: { readonly port?: HostProviderPort | null; readonly element?: ReactElement; readonly desktop?: boolean },
): Promise<{ readonly container: HTMLDivElement; readonly root: Root }> {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const content = options?.element ?? <ProjectsSettingsMain />;
  const wrapped = options?.port ? <ProvidersProvider port={options.port}>{content}</ProvidersProvider> : content;
  await act(async () => {
    root.render(
      <HostProvider value={{ client, now: () => new Date(NOW), desktop: options?.desktop ?? true, build: null }}>
        {wrapped}
      </HostProvider>,
    );
    await new Promise((resolve) => setTimeout(resolve, 30));
  });
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  return { container, root };
}

function setInputValue(input: HTMLInputElement | HTMLTextAreaElement, value: string): void {
  const proto = input instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
  const setter = Object.getOwnPropertyDescriptor(proto, "value")?.set;
  if (!setter) throw new Error("Native value setter unavailable");
  setter.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

function setSelectValue(select: HTMLSelectElement, value: string): void {
  const setter = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value")?.set;
  if (!setter) throw new Error("Native select value setter unavailable");
  setter.call(select, value);
  select.dispatchEvent(new Event("change", { bubbles: true }));
}

async function typeInto(input: HTMLInputElement | HTMLTextAreaElement, value: string): Promise<void> {
  await act(async () => {
    setInputValue(input, value);
  });
}

async function selectOption(select: HTMLSelectElement, value: string): Promise<void> {
  await act(async () => {
    setSelectValue(select, value);
  });
  await flush();
}

async function click(element: HTMLElement, settleMs = 25): Promise<void> {
  await act(async () => {
    element.click();
    await new Promise((resolve) => setTimeout(resolve, settleMs));
  });
}

function getButton(root: ParentNode, text: string): HTMLButtonElement {
  const match = Array.from(root.querySelectorAll<HTMLButtonElement>("button")).find(
    (btn) => btn.textContent?.trim() === text,
  );
  if (!match) {
    const available = Array.from(root.querySelectorAll("button")).map((b) => b.textContent?.trim());
    throw new Error(`Button "${text}" not found. Available: ${JSON.stringify(available)}`);
  }
  return match;
}

function getCheckboxByLabel(root: ParentNode, textFragment: string): HTMLInputElement {
  const label = Array.from(root.querySelectorAll("label")).find((el) => el.textContent?.includes(textFragment));
  const checkbox = label?.querySelector<HTMLInputElement>('input[type="checkbox"]');
  if (!checkbox) throw new Error(`Checkbox with label containing "${textFragment}" not found`);
  return checkbox;
}

function framesOfType<T extends ClientFrame["type"]>(
  fake: FakeHost,
  type: T,
): Array<Extract<ClientFrame, { type: T }>> {
  return fake.received.filter((frame): frame is Extract<ClientFrame, { type: T }> => frame.type === type);
}

beforeAll(() => DeferredModelPicker.preload()); // The picker panel is its own chunk: loaded first, as the idle preload does.
describe("Settings > Projects", () => {
  it("toggles repository actions for the selected project without changing its scripts", async () => {
    const script: ProjectScript = { id: "setup", name: "Setup", command: "make setup", icon: "play", runOnWorktreeCreate: true, runOnSettle: false };
    const alpha = makeProject({ id: "prj-1", title: "Alpha", workspaceRoot: "/work/alpha", scripts: [script] });
    const beta = makeProject({ id: "prj-2", title: "Beta", workspaceRoot: "/work/beta" });
    const { fake, client } = makeHarness({ projects: [alpha, beta] });
    const { container } = await renderPage(client);
    const toggle = () => container.querySelector<HTMLInputElement>('input[aria-label="Disable repository actions for this project"]')!;
    expect(toggle().checked).toBe(false);
    await click(toggle());
    expect(framesOfType(fake, "update_project").at(-1)).toMatchObject({ projectId: "prj-1", repositoryActionsEnabled: false });
    expect(Object.keys(framesOfType(fake, "update_project").at(-1)!).sort()).toEqual(["clientRequestId", "projectId", "repositoryActionsEnabled", "reqId", "type"].sort());
    expect(toggle().checked).toBe(true);
    expect(container.textContent).toContain("make setup");
    await selectOption(container.querySelector<HTMLSelectElement>('select[aria-label="Project"]')!, "prj-2");
    expect(toggle().checked).toBe(false);
    await selectOption(container.querySelector<HTMLSelectElement>('select[aria-label="Project"]')!, "prj-1");
    expect(toggle().checked).toBe(true);
    await click(toggle());
    expect(framesOfType(fake, "update_project").at(-1)).toMatchObject({ projectId: "prj-1", repositoryActionsEnabled: true });
    expect(framesOfType(fake, "update_project").at(-1)).not.toHaveProperty("scripts");
    expect(toggle().checked).toBe(false);
    expect(container.textContent).toContain("make setup");
  });

  it("reports a refused repository actions update and keeps the host state", async () => {
    const alpha = makeProject({ id: "prj-1", title: "Alpha", workspaceRoot: "/work/alpha" });
    const { client } = makeHarness({ projects: [alpha] });
    const command = client.command.bind(client);
    vi.spyOn(client, "command").mockImplementation(async (body) => {
      if (body.type === "update_project") return { type: "command_result", reqId: "refused", ok: false, error: { code: "unavailable", reason: "not_available", message: "Host cannot update repository actions.", retryable: false } };
      return command(body);
    });
    const { container } = await renderPage(client);
    const toggle = container.querySelector<HTMLInputElement>('input[aria-label="Disable repository actions for this project"]')!;
    await click(toggle);
    expect(toggle.checked).toBe(false);
    expect(surfacesMocks.projectSettingsToast).toHaveBeenCalledWith("error", "Failed to update repository actions", "Host cannot update repository actions.");
  });
  describe("1. Unavailable & empty states", () => {
    it("renders role=alert when projects feed is unavailable and hides Add project", async () => {
      const { client } = makeHarness({ projectsRefused: "Projects module is offline on this host." });
      const { container } = await renderPage(client);

      const alert = container.querySelector('[role="alert"]');
      expect(alert?.textContent).toContain("Projects module is offline on this host.");
      expect(Array.from(container.querySelectorAll("button")).some((b) => b.textContent?.trim() === "Add project")).toBe(false);
    });

    it("renders 'No projects yet' with an Add project button when empty and opens AddProjectCard", async () => {
      const { client } = makeHarness({ projects: [] });
      const { container } = await renderPage(client);

      expect(container.textContent).toContain("No projects yet");
      const addButtons = Array.from(container.querySelectorAll<HTMLButtonElement>("button")).filter(
        (b) => b.textContent?.trim() === "Add project",
      );
      expect(addButtons).toHaveLength(2);
      await click(addButtons[1]!);
      expect(container.querySelector("[data-add-project-card]")).not.toBeNull();
    });
  });

  describe("2. Project creation (AddProjectCard)", () => {
    it("opens an existing folder via open_project_folder and selects the resulting project", async () => {
      const existing = makeProject({ id: "prj-alpha", title: "Alpha", workspaceRoot: "/work/alpha" });
      const { fake, client } = makeHarness({ projects: [existing] });
      const { container } = await renderPage(client);

      await click(getButton(container, "Add project"));
      const card = container.querySelector("[data-add-project-card]")!;
      await typeInto(card.querySelector<HTMLInputElement>('input[aria-label="Folder path"]')!, "/work/beta-repo");
      await click(getButton(card, "Add project"));

      const openedFrames = framesOfType(fake, "open_project_folder");
      expect(openedFrames).toHaveLength(1);
      expect(openedFrames[0]?.workspaceRoot).toBe("/work/beta-repo");
      expect(framesOfType(fake, "create_project")).toHaveLength(0);
      expect(container.querySelector("[data-add-project-card]")).toBeNull();
      expect(container.querySelector("h2")?.textContent).toBe("beta-repo");
      expect(container.querySelector<HTMLSelectElement>('select[aria-label="Project"]')?.selectedOptions[0]?.textContent).toBe("beta-repo");
    });

    it("creates a project from folder with custom name and createWorkspaceRootIfMissing without defaultModelSelection", async () => {
      const { fake, client } = makeHarness({ projects: [] });
      const { container } = await renderPage(client);

      await click(getButton(container, "Add project"));
      const card = container.querySelector("[data-add-project-card]")!;
      await typeInto(card.querySelector<HTMLInputElement>('input[aria-label="Folder path"]')!, "/work/new-service");
      await typeInto(card.querySelector<HTMLInputElement>('input[aria-label="New project name"]')!, "Billing API");
      const createCheckbox = getCheckboxByLabel(card, "Create folder on disk if it does not exist yet");
      await click(createCheckbox);
      expect(createCheckbox.checked).toBe(true);
      await click(getButton(card, "Add project"));

      const createdFrames = framesOfType(fake, "create_project");
      expect(createdFrames).toHaveLength(1);
      const { reqId: _r, clientRequestId: _c, ...payload } = createdFrames[0]!;
      expect(payload).toEqual({
        type: "create_project",
        title: "Billing API",
        workspaceRoot: "/work/new-service",
        createWorkspaceRootIfMissing: true,
      });
      expect("defaultModelSelection" in payload).toBe(false);
      expect(container.querySelector("h2")?.textContent).toBe("Billing API");
    });

    it("fills the folder path from window.goat2Desktop.pickFolder when clicking Browse…", async () => {
      const pickFolder = vi.fn().mockResolvedValue("/Users/dev/picked-repo");
      window.goat2Desktop = { platform: "darwin", pickFolder };

      const { client } = makeHarness({ projects: [] });
      const { container } = await renderPage(client);

      await click(getButton(container, "Add project"));
      const card = container.querySelector("[data-add-project-card]")!;
      await click(getButton(card, "Browse…"));

      expect(pickFolder).toHaveBeenCalledTimes(1);
      expect(card.querySelector<HTMLInputElement>('input[aria-label="Folder path"]')?.value).toBe("/Users/dev/picked-repo");
    });

    it("sends strictly { type: 'create_project', title } in New from title mode, handles host error inline + toast, and shows commitError warning toast", async () => {
      const { fake, client } = makeHarness({ projects: [] });
      const { container } = await renderPage(client);

      await click(getButton(container, "Add project"));
      const card = container.querySelector("[data-add-project-card]")!;
      await click(getButton(card, "New from title"));
      await typeInto(card.querySelector<HTMLInputElement>('input[aria-label="New project title"]')!, "Fresh App");

      // FakeHost refuses title-only create_project -> inline alert + error toast
      await click(getButton(card, "Create project"));
      const createFrames = framesOfType(fake, "create_project");
      expect(createFrames).toHaveLength(1);
      const { reqId: _r, clientRequestId: _c, ...sentPayload } = createFrames[0]!;
      expect(sentPayload).toEqual({ type: "create_project", title: "Fresh App" });
      expect(Object.keys(sentPayload).sort()).toEqual(["title", "type"]);
      expect("workspaceRoot" in sentPayload).toBe(false);
      expect("scripts" in sentPayload).toBe(false);
      expect("defaultModelSelection" in sentPayload).toBe(false);

      expect(card.querySelector('[role="alert"]')?.textContent).toContain("The demo host cannot make a project folder");
      expect(surfacesMocks.projectSettingsToast).toHaveBeenCalledWith(
        "error",
        "Failed to add project",
        expect.stringContaining("The demo host cannot make a project folder"),
      );

      // Simulate real host succeeding with commitError -> warning toast + project selected
      surfacesMocks.projectSettingsToast.mockClear();
      const createdProject = makeProject({ id: "prj-fresh", title: "Fresh App", workspaceRoot: "/Users/dev/projects/fresh-app" });
      const origCommand = client.command.bind(client);
      const commandSpy = vi.spyOn(client, "command").mockImplementation(async (body) => {
        if (body.type === "create_project") {
          fake.replaceProjects([createdProject]);
          return {
            type: "command_result",
            reqId: "r-test",
            ok: true,
            value: { projectCreated: { ...createdProject, commitError: "git author identity unknown" } },
          };
        }
        return origCommand(body);
      });

      await click(getButton(card, "Create project"));

      expect(commandSpy).toHaveBeenCalledWith({ type: "create_project", title: "Fresh App" });
      expect(surfacesMocks.projectSettingsToast).toHaveBeenCalledWith(
        "warning",
        "Project created without initial commit",
        "git author identity unknown",
      );
      expect(container.querySelector("[data-add-project-card]")).toBeNull();
      expect(container.querySelector("h2")?.textContent).toBe("Fresh App");
    });
  });

  describe("3. Editing general details", () => {
    it("renames via Enter/blur, rejects empty title with warning toast + revert, and reverts on host error", async () => {
      const alpha = makeProject({ id: "prj-1", title: "Alpha", workspaceRoot: "/work/alpha" });
      const { fake, client } = makeHarness({ projects: [alpha] });
      const { container } = await renderPage(client);

      const nameInput = container.querySelector<HTMLInputElement>('input[aria-label="Project name"]')!;
      expect(nameInput.value).toBe("Alpha");

      // Rename via Enter -> triggers blur -> sends update_project
      await act(async () => {
        nameInput.focus();
        setInputValue(nameInput, "Alpha Renamed");
        nameInput.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
      });
      await flush();

      expect(framesOfType(fake, "update_project")).toHaveLength(1);
      expect(framesOfType(fake, "update_project")[0]).toMatchObject({ projectId: "prj-1", title: "Alpha Renamed" });
      expect(container.querySelector("h2")?.textContent).toBe("Alpha Renamed");

      // Empty title -> warning toast & revert without sending command
      surfacesMocks.projectSettingsToast.mockClear();
      await act(async () => {
        nameInput.focus();
        setInputValue(nameInput, "   ");
        nameInput.blur();
      });
      await flush();

      expect(framesOfType(fake, "update_project")).toHaveLength(1);
      expect(nameInput.value).toBe("Alpha Renamed");
      expect(surfacesMocks.projectSettingsToast).toHaveBeenCalledWith("warning", "Project title cannot be empty");

      // Host error on rename -> error toast & revert
      surfacesMocks.projectSettingsToast.mockClear();
      const origCommand = client.command.bind(client);
      vi.spyOn(client, "command").mockImplementation(async (body) => {
        if (body.type === "update_project") {
          return {
            type: "command_result",
            reqId: "r-err",
            ok: false,
            error: { code: "internal", reason: "io_error", message: "Disk is read-only.", retryable: false },
          };
        }
        return origCommand(body);
      });

      await act(async () => {
        nameInput.focus();
        setInputValue(nameInput, "Should Revert");
        nameInput.blur();
      });
      await flush();

      expect(nameInput.value).toBe("Alpha Renamed");
      expect(surfacesMocks.projectSettingsToast).toHaveBeenCalledWith("error", "Failed to rename project", "Disk is read-only.");
    });

    it("changes workspace folder and keeps editor open with inline alert on conflict error", async () => {
      const alpha = makeProject({ id: "prj-1", title: "Alpha", workspaceRoot: "/work/alpha" });
      const beta = makeProject({ id: "prj-2", title: "Beta", workspaceRoot: "/work/beta" });
      const { fake, client } = makeHarness({ projects: [alpha, beta] });
      const { container } = await renderPage(client);

      await click(getButton(container, "Change folder"));
      let editor = container.querySelector("[data-workspace-root-editor]")!;
      const folderInput = editor.querySelector<HTMLInputElement>('input[aria-label="Workspace folder path"]')!;

      // Conflict with Beta's folder -> inline alert and keeps editor open
      await typeInto(folderInput, "/work/beta");
      await click(getButton(editor, "Save folder"));

      editor = container.querySelector("[data-workspace-root-editor]")!;
      expect(editor).not.toBeNull();
      expect(editor.querySelector('[role="alert"]')?.textContent).toContain("Another project already has this folder.");
      expect(surfacesMocks.projectSettingsToast).toHaveBeenCalledWith(
        "error",
        "Failed to update workspace folder",
        "Another project already has this folder.",
      );

      // Valid folder path -> saves and closes editor
      await typeInto(folderInput, "/work/alpha-v2");
      await click(getButton(editor, "Save folder"));

      expect(container.querySelector("[data-workspace-root-editor]")).toBeNull();
      expect(framesOfType(fake, "update_project").at(-1)).toMatchObject({ projectId: "prj-1", workspaceRoot: "/work/alpha-v2" });
      expect(container.querySelector("[data-project-general-card]")?.textContent).toContain("/work/alpha-v2");
    });

    it("customizes project icon across Monogram (with >2 char validation), Emoji, Lucide symbol, and Reset", async () => {
      const alpha = makeProject({ id: "prj-1", title: "Alpha Studio", workspaceRoot: "/work/alpha" });
      const { fake, client } = makeHarness({ projects: [alpha] });
      const { container } = await renderPage(client);

      const generalCard = () => container.querySelector("[data-project-general-card]")!;
      const iconEditor = () => container.querySelector("[data-project-icon-editor]")!;

      // Open icon editor -> validate >2 chars inline
      await click(getButton(generalCard(), "Customize"));
      const monogramInput = iconEditor().querySelector<HTMLInputElement>('input[aria-label="Monogram text"]')!;
      await typeInto(monogramInput, "ABC");
      await click(getButton(iconEditor(), "Save icon"));
      expect(iconEditor().querySelector('[role="alert"]')?.textContent).toContain("at most 2 characters");
      expect(framesOfType(fake, "update_project")).toHaveLength(0);

      // Save valid Monogram with Emerald color
      await typeInto(monogramInput, "PX");
      await click(iconEditor().querySelector<HTMLButtonElement>('button[aria-label="Color Emerald"]')!);
      await click(getButton(iconEditor(), "Save icon"));
      expect(iconEditor()).toBeNull();
      expect(framesOfType(fake, "update_project").at(-1)).toMatchObject({
        projectId: "prj-1",
        projectIcon: { kind: "monogram", text: "PX", color: "emerald" },
      });
      expect(generalCard().querySelector("[data-project-icon-badge]")?.textContent).toBe("PX");

      // Emoji icon
      await click(getButton(generalCard(), "Customize"));
      await click(getButton(iconEditor(), "Emoji"));
      await typeInto(iconEditor().querySelector<HTMLInputElement>('input[aria-label="Icon emoji"]')!, "🚀");
      await click(getButton(iconEditor(), "Save icon"));
      expect(framesOfType(fake, "update_project").at(-1)).toMatchObject({
        projectId: "prj-1",
        projectIcon: { kind: "emoji", emoji: "🚀" },
      });
      expect(generalCard().querySelector("[data-project-icon-badge]")?.textContent).toBe("🚀");

      // Lucide symbol icon
      await click(getButton(generalCard(), "Customize"));
      await click(getButton(iconEditor(), "Symbol"));
      await click(iconEditor().querySelector<HTMLButtonElement>('button[aria-label="Symbol Rocket"]')!);
      await click(iconEditor().querySelector<HTMLButtonElement>('button[aria-label="Color Rose"]')!);
      await click(getButton(iconEditor(), "Save icon"));
      expect(framesOfType(fake, "update_project").at(-1)).toMatchObject({
        projectId: "prj-1",
        projectIcon: { kind: "lucide", name: "rocket", color: "rose" },
      });
      expect(generalCard().querySelector("[data-project-icon-badge] svg")).not.toBeNull();

      // Reset icon -> the neutral folder, never letters of the title (owner 2026-12-11: no "AS" for "Alpha Studio")
      await click(getButton(generalCard(), "Reset"));
      expect(framesOfType(fake, "update_project").at(-1)).toMatchObject({ projectId: "prj-1", projectIcon: null });
      expect(generalCard().querySelector("[data-project-icon-badge]")?.textContent).toBe("");
      expect(generalCard().querySelector("[data-project-icon-badge] svg")).not.toBeNull();
    });

    it("invokes desktop Open in Finder and Open in Editor actions when bridges are available", async () => {
      const revealInFinder = vi.fn().mockResolvedValue(undefined);
      window.goat2Desktop = { platform: "darwin", revealInFinder };
      surfacesMocks.hasFavoriteEditorBridge.mockReturnValue(true);

      const alpha = makeProject({ id: "prj-1", title: "Alpha", workspaceRoot: "/work/alpha" });
      const { client } = makeHarness({ projects: [alpha] });
      const { container } = await renderPage(client);

      await click(getButton(container, "Open in Finder"));
      expect(revealInFinder).toHaveBeenCalledWith("/work/alpha");

      await click(getButton(container, "Open in Editor"));
      expect(surfacesMocks.openPathInFavoriteEditor).toHaveBeenCalledWith("/work/alpha", "/work/alpha");
    });

    it("#5710 names File Explorer on Windows and the file manager on Linux for the same reveal action", async () => {
      for (const [platform, label] of [
        ["win32", "Open in File Explorer"],
        ["linux", "Open in File Manager"],
      ] as const) {
        const revealInFinder = vi.fn().mockResolvedValue(undefined);
        window.goat2Desktop = { platform, revealInFinder };
        const alpha = makeProject({ id: "prj-1", title: "Alpha", workspaceRoot: "C:\\work\\alpha [1]" });
        const { client } = makeHarness({ projects: [alpha] });
        const { container } = await renderPage(client);
        expect(container.textContent, platform).not.toContain("Open in Finder");
        await click(getButton(container, label));
        expect(revealInFinder).toHaveBeenCalledWith("C:\\work\\alpha [1]");
        for (const cleanup of cleanups.splice(0).reverse()) cleanup();
      }
    });
  });

  describe("4. Workspace & thread defaults", () => {
    it("updates default workspace mode (worktree, local, Automatic/null) and toggles Auto-pull updates", async () => {
      const alpha = makeProject({ id: "prj-1", title: "Alpha", workspaceRoot: "/work/alpha" });
      const { fake, client } = makeHarness({ projects: [alpha] });
      const { container } = await renderPage(client);

      const modeSelect = container.querySelector<HTMLSelectElement>('select[aria-label="Default workspace mode"]')!;
      expect(modeSelect.value).toBe("");

      await selectOption(modeSelect, "worktree");
      expect(framesOfType(fake, "update_project").at(-1)).toMatchObject({ projectId: "prj-1", defaultThreadEnvMode: "worktree" });

      await selectOption(modeSelect, "local");
      expect(framesOfType(fake, "update_project").at(-1)).toMatchObject({ projectId: "prj-1", defaultThreadEnvMode: "local" });

      await selectOption(modeSelect, "");
      expect(framesOfType(fake, "update_project").at(-1)).toMatchObject({ projectId: "prj-1", defaultThreadEnvMode: null });

      const autoPullSwitch = container.querySelector<HTMLButtonElement>('button[role="switch"][aria-label="Auto-pull updates"]')!;
      expect(autoPullSwitch.getAttribute("aria-checked")).toBe("false");

      await click(autoPullSwitch);
      expect(framesOfType(fake, "update_project").at(-1)).toMatchObject({ projectId: "prj-1", autoPull: true });
      expect(autoPullSwitch.getAttribute("aria-checked")).toBe("true");

      await click(autoPullSwitch);
      expect(framesOfType(fake, "update_project").at(-1)).toMatchObject({ projectId: "prj-1", autoPull: false });
      expect(autoPullSwitch.getAttribute("aria-checked")).toBe("false");
    });

    it("shows 'No providers available' when provider feed is empty, and updates/resets defaultModelSelection when providers exist", async () => {
      const alpha = makeProject({ id: "prj-1", title: "Alpha", workspaceRoot: "/work/alpha" });

      const emptyHarness = makeHarness({ projects: [alpha], withProviders: false, mountProviderPort: true });
      const { container: emptyContainer } = await renderPage(emptyHarness.client, { port: emptyHarness.port });
      expect(emptyContainer.querySelector("[data-project-defaults-card]")?.textContent).toContain("No providers available");

      const populatedHarness = makeHarness({ projects: [alpha], withProviders: true });
      const { container } = await renderPage(populatedHarness.client, { port: populatedHarness.port });

      const defaultsCard = container.querySelector("[data-project-defaults-card]")!;
      expect(defaultsCard.textContent).toContain("Choose a model");

      await click(defaultsCard.querySelector<HTMLButtonElement>('button[aria-label^="Project model:"]')!);
      const panel = document.body.querySelector("[data-model-panel]")!;
      const terraRow = Array.from(panel.querySelectorAll<HTMLButtonElement>("button[data-model-row]")).find((btn) =>
        btn.textContent?.includes("GPT-6.1 Terra"),
      )!;
      await click(terraRow);

      expect(framesOfType(populatedHarness.fake, "update_project").at(-1)).toMatchObject({
        projectId: "prj-1",
        defaultModelSelection: { instanceId: "codex", model: "gpt-6.1-terra" },
      });

      await click(getButton(defaultsCard, "Reset"));
      expect(framesOfType(populatedHarness.fake, "update_project").at(-1)).toMatchObject({
        projectId: "prj-1",
        defaultModelSelection: null,
      });
      expect(defaultsCard.textContent).toContain("Choose a model");
    });
  });

  describe("5. Project scripts management (ProjectScriptsCard)", () => {
    it("validates blank name/command and adds a full lifecycle script with exact payload and badges", async () => {
      const alpha = makeProject({ id: "prj-1", title: "Alpha", workspaceRoot: "/work/alpha", scripts: [] });
      const { fake, client } = makeHarness({ projects: [alpha] });
      const { container } = await renderPage(client);

      const scriptsCard = () => container.querySelector("[data-project-scripts-card]")!;
      const editor = () => scriptsCard().querySelector("[data-script-editor]")!;
      expect(scriptsCard().textContent).toContain("No project scripts configured yet");

      await click(getButton(scriptsCard(), "Add script"));

      // Blank name validation
      await click(getButton(editor(), "Add script"));
      expect(editor().querySelector('[role="alert"]')?.textContent).toBe("Enter a script name.");
      expect(framesOfType(fake, "update_project")).toHaveLength(0);

      // Blank command validation
      await typeInto(editor().querySelector<HTMLInputElement>('input[aria-label="Script name"]')!, "Dev All");
      await click(getButton(editor(), "Add script"));
      expect(editor().querySelector('[role="alert"]')?.textContent).toBe("Enter a shell command to run.");
      expect(framesOfType(fake, "update_project")).toHaveLength(0);

      // Fill command, icon, all lifecycle checkboxes, preview URL + auto-open
      await selectOption(editor().querySelector<HTMLSelectElement>('select[aria-label="Script icon"]')!, "configure");
      await typeInto(editor().querySelector<HTMLTextAreaElement>('textarea[aria-label="Script command"]')!, "pnpm install && pnpm dev");
      await typeInto(editor().querySelector<HTMLInputElement>('input[aria-label="Preview URL"]')!, "http://localhost:3000");

      await click(getCheckboxByLabel(editor(), "Run on worktree create"));
      await click(getCheckboxByLabel(editor(), "Wait for setup to finish before starting the agent"));
      await click(getCheckboxByLabel(editor(), "Run on settle"));
      await click(getCheckboxByLabel(editor(), "Stop on settle"));
      await click(getCheckboxByLabel(editor(), "Run as check after completed turns"));
      await click(getCheckboxByLabel(editor(), "Also run check in shared checkout"));
      await click(getCheckboxByLabel(editor(), "Auto-open preview when this script starts"));
      await click(getButton(editor(), "Add script"));

      const updates = framesOfType(fake, "update_project");
      expect(updates).toHaveLength(1);
      expect(updates[0]?.scripts).toEqual([
        {
          id: "dev-all",
          name: "Dev All",
          command: "pnpm install && pnpm dev",
          icon: "configure",
          runOnWorktreeCreate: true,
          async: false,
          runOnSettle: true,
          stopOnSettle: true,
          runAsCheck: true,
          checkInSharedCheckout: true,
          previewUrl: "http://localhost:3000",
          autoOpenPreview: true,
        },
      ]);

      expect(editor()).toBeNull();
      const row = scriptsCard().querySelector('[data-project-script-row="dev-all"]')!;
      expect(row.textContent).toContain("Dev All");
      expect(row.textContent).toContain("pnpm install && pnpm dev");
      expect(row.textContent).toContain("Preview: http://localhost:3000");
      expect(row.textContent).toContain("Worktree setup (waits)");
      expect(row.textContent).toContain("On settle");
      expect(row.textContent).toContain("Stop on settle");
      expect(row.textContent).toContain("Check (shared + worktree)");
      expect(row.textContent).toContain("Preview (auto-open)");
    });

    it("edits an existing script, displays role-transfer notices, and clears previous exclusive role owners on save", async () => {
      const ownerScript: ProjectScript = {
        id: "setup-owner",
        name: "Original Setup",
        command: "pnpm install",
        icon: "configure",
        runOnWorktreeCreate: true,
        async: false,
        runOnSettle: true,
        runAsCheck: true,
        checkInSharedCheckout: true,
      };
      const otherScript: ProjectScript = {
        id: "helper",
        name: "Helper Script",
        command: "pnpm check",
        icon: "test",
        runOnWorktreeCreate: false,
      };
      const alpha = makeProject({ id: "prj-1", title: "Alpha", workspaceRoot: "/work/alpha", scripts: [ownerScript, otherScript] });
      const { fake, client } = makeHarness({ projects: [alpha] });
      const { container } = await renderPage(client);

      const scriptsCard = () => container.querySelector("[data-project-scripts-card]")!;
      const editor = () => scriptsCard().querySelector("[data-script-editor]")!;
      await click(scriptsCard().querySelector<HTMLButtonElement>('button[aria-label="Edit script Helper Script"]')!);

      await click(getCheckboxByLabel(editor(), "Run on worktree create"));
      await click(getCheckboxByLabel(editor(), "Run on settle"));
      await click(getCheckboxByLabel(editor(), "Run as check after completed turns"));

      const editorText = editor().textContent ?? "";
      expect(editorText).toContain("Saving moves worktree setup from");
      expect(editorText).toContain("Original Setup");
      expect(editorText).toContain("Saving moves run-on-settle from");
      expect(editorText).toContain("Saving moves the check role from");

      await click(getButton(editor(), "Save script"));

      const savedScripts = framesOfType(fake, "update_project")[0]?.scripts ?? [];
      expect(savedScripts).toHaveLength(2);
      expect(savedScripts.find((s) => s.id === "setup-owner")).toEqual({
        id: "setup-owner",
        name: "Original Setup",
        command: "pnpm install",
        icon: "configure",
        runOnWorktreeCreate: false,
      });
      expect(savedScripts.find((s) => s.id === "helper")).toEqual({
        id: "helper",
        name: "Helper Script",
        command: "pnpm check",
        icon: "test",
        runOnWorktreeCreate: true,
        runOnSettle: true,
        runAsCheck: true,
      });
    });

    it("prompts confirmDialog when removing a script: cancel keeps it, confirm deletes it", async () => {
      const lintScript: ProjectScript = { id: "lint", name: "Lint", command: "pnpm lint", icon: "lint", runOnWorktreeCreate: false };
      const testScript: ProjectScript = { id: "test", name: "Test", command: "pnpm test", icon: "test", runOnWorktreeCreate: false };
      const alpha = makeProject({ id: "prj-1", title: "Alpha", workspaceRoot: "/work/alpha", scripts: [lintScript, testScript] });
      const { fake, client } = makeHarness({ projects: [alpha] });
      const { container } = await renderPage(client);

      const scriptsCard = () => container.querySelector("[data-project-scripts-card]")!;

      surfacesMocks.confirmDialog.mockResolvedValueOnce(false);
      await click(scriptsCard().querySelector<HTMLButtonElement>('button[aria-label="Remove script Lint"]')!);
      expect(surfacesMocks.confirmDialog).toHaveBeenCalledWith(expect.stringContaining('Remove script "Lint"?'), { variant: "destructive" });
      expect(framesOfType(fake, "update_project")).toHaveLength(0);
      expect(scriptsCard().querySelector('[data-project-script-row="lint"]')).not.toBeNull();

      surfacesMocks.confirmDialog.mockResolvedValueOnce(true);
      await click(scriptsCard().querySelector<HTMLButtonElement>('button[aria-label="Remove script Lint"]')!);
      expect(framesOfType(fake, "update_project")[0]?.scripts).toEqual([testScript]);
      expect(scriptsCard().querySelector('[data-project-script-row="lint"]')).toBeNull();
      expect(scriptsCard().querySelector('[data-project-script-row="test"]')).not.toBeNull();
    });
  });

  describe("6. Checkouts & worktrees (ProjectCheckoutsCard)", () => {
    it("displays worktrees from list_worktrees with branch, path, and status pills, and supports Refresh", async () => {
      const demo = makeProject({ id: "project-demo", title: "Demo Repo", workspaceRoot: "/demo/project" });
      const { fake, client } = makeHarness({ projects: [demo], withWorktrees: true });
      const { container } = await renderPage(client);

      const checkoutsCard = container.querySelector("[data-project-checkouts-card]")!;
      expect(framesOfType(fake, "list_worktrees")).toHaveLength(1);

      const mainRow = checkoutsCard.querySelector('[data-checkout-row="/demo/project"]')!;
      expect(mainRow.textContent).toContain("main");
      expect(mainRow.textContent).toContain("/demo/project");
      expect(mainRow.textContent).toContain("Main");
      expect(mainRow.textContent).toContain("Manual");

      const manualRow = checkoutsCard.querySelector('[data-checkout-row="/demo/project/manual"]')!;
      expect(manualRow.textContent).toContain("3 dirty");
      expect(manualRow.textContent).toContain("+2 ahead");

      const dirtyRow = checkoutsCard.querySelector('[data-checkout-row="/demo/project/dirty"]')!;
      expect(dirtyRow.textContent).toContain("Managed");
      expect(dirtyRow.textContent).toContain("2 dirty");
      expect(dirtyRow.textContent).toContain("+1 ahead");
      expect(dirtyRow.textContent).toContain("1 thread");

      expect(checkoutsCard.querySelector('[data-checkout-row="/demo/project/missing"]')?.textContent).toContain("Missing on disk");

      await click(getButton(checkoutsCard, "Refresh"));
      expect(framesOfType(fake, "list_worktrees")).toHaveLength(2);
    });

    it("displays a calm error alert when list_worktrees fails and a quiet notice for non-git folders", async () => {
      const demo = makeProject({ id: "project-demo", title: "Demo Repo", workspaceRoot: "/demo/project" });
      const { client } = makeHarness({ projects: [demo], withWorktrees: false });
      const { container } = await renderPage(client);

      const alert = container.querySelector('[data-project-checkouts-card] [role="alert"]');
      expect(alert?.textContent).toContain("Worktree inventory is not available on this host yet.");

      // Non-git folder refusal renders calmly without a red alert
      const origCommand = client.command.bind(client);
      const nonGitSpy = vi.spyOn(client, "command").mockImplementation(async (body) => {
        if (body.type === "list_worktrees") {
          return {
            type: "command_result",
            reqId: "r-nongit",
            ok: false,
            error: {
              code: "failed_precondition",
              reason: "not_a_git_repo",
              message: "/demo/project is not inside a git repository.",
              retryable: false,
            },
          };
        }
        return origCommand(body);
      });
      const checkoutsCard = container.querySelector("[data-project-checkouts-card]")!;
      await click(getButton(checkoutsCard, "Refresh"));
      expect(container.querySelector('[data-project-checkouts-card] [role="alert"]')).toBeNull();
      expect(checkoutsCard.textContent).toContain("This workspace folder is not a git repository.");
      nonGitSpy.mockRestore();
    });

    it("does not refetch list_worktrees on unrelated project metadata updates", async () => {
      const demo = makeProject({ id: "project-demo", title: "Demo Repo", workspaceRoot: "/demo/project" });
      const { fake, client } = makeHarness({ projects: [demo], withWorktrees: true });
      const { container } = await renderPage(client);

      expect(framesOfType(fake, "list_worktrees")).toHaveLength(1);
      const pinSwitch = container.querySelector<HTMLButtonElement>('button[role="switch"][aria-label="Pin project"]')!;
      await click(pinSwitch);
      expect(framesOfType(fake, "update_project")).toHaveLength(1);
      expect(framesOfType(fake, "list_worktrees")).toHaveLength(1);
    });

    it("shows browse_directory suggestions in AddProjectCard and keeps them closed after picking one", async () => {
      const demo = makeProject({ id: "project-demo", title: "Demo Repo", workspaceRoot: "/demo/project" });
      const { client } = makeHarness({ projects: [demo] });
      const origCommand = client.command.bind(client);
      let browseCalls = 0;
      const spy = vi.spyOn(client, "command").mockImplementation(async (body) => {
        if (body.type === "browse_directory") {
          browseCalls += 1;
          return {
            type: "command_result",
            reqId: `r-browse-${browseCalls}`,
            ok: true,
            value: {
              directoryBrowse: {
                parentPath: "/work",
                entries: [{ name: "gamma", fullPath: "/work/gamma" }],
              },
            },
          };
        }
        return origCommand(body);
      });
      const { container } = await renderPage(client);

      await click(getButton(container, "Add project"));
      const folderInput = container.querySelector<HTMLInputElement>('input[aria-label="Folder path"]')!;
      await setInputValue(folderInput, "/work/g");
      await act(async () => {
        await new Promise((r) => setTimeout(r, 180));
      });
      const option = container.querySelector<HTMLButtonElement>('[role="listbox"] [role="option"]')!;
      expect(option.textContent).toContain("/work/gamma");
      expect(browseCalls).toBe(1);

      await click(option);
      await act(async () => {
        await new Promise((r) => setTimeout(r, 180));
      });
      expect(folderInput.value).toBe("/work/gamma");
      expect(container.querySelector('[role="listbox"]')).toBeNull();
      expect(browseCalls).toBe(1);
      spy.mockRestore();
    });
  });

  describe("7. Organization & deletion", () => {
    it("toggles Pin project and Archive / Unarchive, updating status pills", async () => {
      const alpha = makeProject({ id: "prj-1", title: "Alpha", workspaceRoot: "/work/alpha" });
      const { fake, client } = makeHarness({ projects: [alpha] });
      const { container } = await renderPage(client);

      const generalCard = () => container.querySelector("[data-project-general-card]")!;
      const orgCard = () => container.querySelector("[data-project-organization-card]")!;
      const pinSwitch = () => orgCard().querySelector<HTMLButtonElement>('button[role="switch"][aria-label="Pin project"]')!;

      expect(generalCard().textContent).not.toContain("Pinned");
      await click(pinSwitch());
      expect(framesOfType(fake, "update_project").at(-1)).toMatchObject({ projectId: "prj-1", pinned: true });
      expect(pinSwitch().getAttribute("aria-checked")).toBe("true");
      expect(generalCard().textContent).toContain("Pinned");

      await click(pinSwitch());
      expect(framesOfType(fake, "update_project").at(-1)).toMatchObject({ projectId: "prj-1", pinned: false });
      expect(pinSwitch().getAttribute("aria-checked")).toBe("false");
      expect(generalCard().textContent).not.toContain("Pinned");

      expect(generalCard().textContent).not.toContain("Archived");
      await click(getButton(orgCard(), "Archive"));
      expect(framesOfType(fake, "update_project").at(-1)).toMatchObject({ projectId: "prj-1", archived: true });
      expect(generalCard().textContent).toContain("Archived");

      await click(getButton(orgCard(), "Unarchive"));
      expect(framesOfType(fake, "update_project").at(-1)).toMatchObject({ projectId: "prj-1", archived: false });
      expect(generalCard().textContent).not.toContain("Archived");
      expect(getButton(orgCard(), "Archive")).not.toBeNull();
    });

    it("prompts confirmDialog on Remove: cancel sends nothing, failure toasts error, confirm sends delete_project force:true and selects next project", async () => {
      const alpha = makeProject({ id: "prj-1", title: "Alpha", workspaceRoot: "/work/alpha" });
      const beta = makeProject({ id: "prj-2", title: "Beta", workspaceRoot: "/work/beta" });
      const { fake, client } = makeHarness({ projects: [alpha, beta] });
      const { container } = await renderPage(client);

      const dangerCard = () => container.querySelector("[data-project-danger-card]")!;
      expect(container.querySelector("h2")?.textContent).toBe("Alpha");

      // Cancel deletion -> sends nothing
      surfacesMocks.confirmDialog.mockResolvedValueOnce(false);
      await click(getButton(dangerCard(), "Remove"));
      expect(surfacesMocks.confirmDialog).toHaveBeenCalledWith(projectRemovalQuestion("Alpha"), { variant: "destructive" });
      expect(framesOfType(fake, "delete_project")).toHaveLength(0);
      expect(container.querySelector("h2")?.textContent).toBe("Alpha");

      // Host failure during deletion -> error toast, stays on Alpha
      surfacesMocks.confirmDialog.mockResolvedValueOnce(true);
      const origCommand = client.command.bind(client);
      const commandSpy = vi.spyOn(client, "command").mockImplementation(async (body) => {
        if (body.type === "delete_project") {
          return {
            type: "command_result",
            reqId: "r-del-fail",
            ok: false,
            error: { code: "internal", reason: "delete_failed", message: "Database locked.", retryable: false },
          };
        }
        return origCommand(body);
      });
      await click(getButton(dangerCard(), "Remove"));
      expect(commandSpy).toHaveBeenCalledWith({ type: "delete_project", projectId: "prj-1", force: true });
      expect(surfacesMocks.projectSettingsToast).toHaveBeenCalledWith("error", 'Failed to remove "Alpha"', "Database locked.");
      expect(container.querySelector("h2")?.textContent).toBe("Alpha");
      commandSpy.mockRestore();

      // Confirmed deletion -> sends delete_project force:true and selects Beta
      surfacesMocks.confirmDialog.mockResolvedValueOnce(true);
      await click(getButton(dangerCard(), "Remove"));

      const deleteFrames = framesOfType(fake, "delete_project");
      expect(deleteFrames).toHaveLength(1);
      expect(deleteFrames[0]).toMatchObject({ projectId: "prj-1", force: true });
      expect(container.querySelector("h2")?.textContent).toBe("Beta");
      expect(container.querySelector<HTMLSelectElement>('select[aria-label="Project"]')?.value).toBe("prj-2");
    });
  });
});

describe("Settings > Projects in Korean", () => {
  afterEach(() => {
    setWebLocaleForTest(null);
  });

  it("renders the project cards, picker tags and checkout pills from the ko catalog", async () => {
    setWebLocaleForTest("ko");
    await loadWebLocale("ko");
    const settleScript: ProjectScript = {
      id: "test",
      name: "Test",
      command: "pnpm test",
      icon: "test",
      runOnWorktreeCreate: false,
      runOnSettle: true,
    };
    const demo = makeProject({
      id: "project-demo",
      title: "Demo Repo",
      workspaceRoot: "/demo/project",
      pinnedAt: NOW,
      scripts: [settleScript],
    });
    const { client } = makeHarness({ projects: [demo], withWorktrees: true });
    const { container } = await renderPage(client);
    await flush();

    expect(container.textContent).toContain("작업 공간과 스레드 기본값");
    expect(container.textContent).toContain("프로젝트 아이콘");
    expect(container.querySelector("[data-project-scripts-card]")?.textContent).toContain("마무리할 때");
    expect(container.querySelector('select[aria-label="프로젝트"] option')?.textContent).toBe("Demo Repo (고정됨)");
    const checkouts = container.querySelector("[data-project-checkouts-card]")!;
    expect(checkouts.textContent).toContain("체크아웃과 워크트리");
    expect(checkouts.querySelector('[data-checkout-row="/demo/project/manual"]')?.textContent).toContain("변경 3개");
    expect(container.textContent).not.toContain("Workspace & thread defaults");
  });
});
