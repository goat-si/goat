// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Project, ProjectCloneSnapshot } from "@goat2/contracts-rs";
import { HostProvider } from "../../host/HostProvider.tsx";
import type { HostClient } from "../../host/client.ts";
import { setWebLocaleForTest } from "../../i18n/index.ts";
import { parseCloneRepositoryInput } from "./projectHelpers.ts";
import { AddProjectCard, type CloneRepositoryHandler } from "./AddProjectCard.tsx";

const mocks = vi.hoisted(() => ({
  projectSettingsToast: vi.fn(),
  fleet: { live: true, snapshot: { machines: [
    { status: { machine: { nodeId: "local", name: "Local" }, state: "online", path: null }, cached: false },
    { status: { machine: { nodeId: "remote", name: "Studio" }, state: "online", path: "direct", remoteProjectAdd: true }, cached: false },
    { status: { machine: { nodeId: "old", name: "Old machine" }, state: "online", path: "direct", remoteProjectAdd: false }, cached: false },
    { status: { machine: { nodeId: "unknown", name: "Unprobed" }, state: "online", path: "direct", remoteProjectAdd: undefined }, cached: false },
    { status: { machine: { nodeId: "offline", name: "Offline" }, state: "offline", path: "direct", remoteProjectAdd: undefined }, cached: false },
  ] }, unavailable: null },
}));

vi.mock("../../fleet/useFleetFeed.ts", () => ({ useFleetFeed: () => mocks.fleet }));

vi.mock("@v1/surfaces", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@v1/surfaces")>()),
  projectSettingsToast: mocks.projectSettingsToast,
}));

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function makeProject(id: string, title: string, workspaceRoot: string): Project {
  return {
    id,
    title,
    workspaceRoot,
    defaultModelSelection: null,
    scripts: [],
    createdAt: "2026-12-01T00:00:00Z",
    updatedAt: "2026-12-01T00:00:00Z",
    archivedAt: null,
    deletedAt: null,
  };
}

async function typeInto(input: HTMLInputElement, value: string) {
  await act(async () => {
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
    setter?.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
    input.dispatchEvent(new Event("change", { bubbles: true }));
  });
}

async function click(el: HTMLElement) {
  await act(async () => {
    el.click();
    await Promise.resolve();
  });
}

function getButton(root: ParentNode, label: string): HTMLButtonElement {
  const found = Array.from(root.querySelectorAll<HTMLButtonElement>("button")).find(
    (btn) => btn.textContent?.trim() === label,
  );
  if (!found) throw new Error(`Button "${label}" not found`);
  return found;
}

let cleanups: Array<() => void> = [];

function mountCard(options: {
  readonly command?: HostClient["command"];
  readonly onCreated?: (id: string) => void;
  readonly onCancel?: () => void;
  readonly onCloneRepository?: CloneRepositoryHandler;
}) {
  const command =
    options.command ??
    vi.fn(async () => ({
      type: "command_result" as const,
      reqId: "r-1",
      ok: true as const,
      value: { projectOpened: { project: makeProject("prj-cloned", "demo-repo", "/work/demo-repo"), created: true } },
    }));
  let publish: ((feed: { clones: ProjectCloneSnapshot[]; unavailable: string | null }) => void) | undefined;
  const client = {
    command,
    cloneProject: (input: Parameters<HostClient["cloneProject"]>[0]) => command({ type: "clone_project", ...input }),
    cancelProjectClone: (cloneId: string, _requestId?: string, machine?: { nodeId: string; name: string }) => command({ type: "cancel_project_clone", cloneId, ...(machine ? { machine } : {}) }),
    watchProjectClones: (callback: typeof publish) => { publish = callback; return () => { publish = undefined; }; },
    watchScopedProjectClone: (_machine: unknown, _cloneId: string, callback: typeof publish) => { publish = callback; return () => { publish = undefined; }; },
    watchHostStatus: (callback: (status: { remoteProjectAdd: boolean }) => void) => { callback({ remoteProjectAdd: true }); return () => {}; },
    holdMachineInterest: () => () => {},
    setDocumentHidden: vi.fn(),
  } as unknown as HostClient;
  const onCreated = options.onCreated ?? vi.fn();
  const onCancel = options.onCancel ?? vi.fn();

  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => {
    root.render(
      createElement(HostProvider, {
        value: { client, desktop: false, build: null, now: () => new Date("2026-12-01T00:00:00Z") },
        children: createElement(AddProjectCard, {
          onCreated,
          onCancel,
          ...(options.onCloneRepository ? { onCloneRepository: options.onCloneRepository } : {}),
        }),
      }),
    );
  });
  cleanups.push(() => {
    act(() => root.unmount());
    host.remove();
  });
  return { host, command, onCreated, onCancel, publish: (clone: ProjectCloneSnapshot) => act(() => publish?.({ clones: [clone], unavailable: null })), publishUnavailable: (message: string) => act(() => publish?.({ clones: [], unavailable: message })) };
}

const runningClone: ProjectCloneSnapshot = {
  cloneId: "clone-1", projectId: null, remoteUrl: "https://github.com/acme/app.git", destinationPath: "/work/app",
  phase: "running", stage: "receiving", percent: 42, detail: "1 MiB/s", stalled: false,
  error: null, errorReason: null, startedAt: "2026-12-01T00:00:00Z", endedAt: null, sequence: 1,
};

async function startHostClone(host: HTMLElement) {
  await click(getButton(host, "Clone repository"));
  await typeInto(host.querySelector<HTMLInputElement>('input[aria-label="Repository URL"]')!, "acme/app");
  await typeInto(host.querySelector<HTMLInputElement>('input[aria-label="Destination folder path"]')!, "/work/app");
  const buttons = Array.from(host.querySelectorAll<HTMLButtonElement>("button")).filter((button) => button.textContent?.trim() === "Clone repository");
  await click(buttons[buttons.length - 1]!);
}

beforeEach(() => {
  cleanups = [];
  mocks.projectSettingsToast.mockReset();
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  setWebLocaleForTest("en");
});

afterEach(() => {
  for (const fn of cleanups.splice(0).reverse()) fn();
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

describe("parseCloneRepositoryInput", () => {
  it("validates https, http, ssh, and scp git@ repository URLs across protocols with -- separator", () => {
    const httpsRepo = parseCloneRepositoryInput({
      repository: "https://git.example.com/team/widgets.git",
      protocol: "https",
      destination: "/work/widgets",
      title: "",
    });
    expect(httpsRepo).toEqual({
      ok: true,
      target: {
        cloneUrl: "https://git.example.com/team/widgets.git",
        repoName: "widgets",
        destinationPath: "/work/widgets",
        projectTitle: "widgets",
        gitCloneCommand: "git clone -- https://git.example.com/team/widgets.git /work/widgets",
      },
    });

    const sshFromHttps = parseCloneRepositoryInput({
      repository: "https://git.example.com/team/widgets.git",
      protocol: "ssh",
      destination: "/work/my widgets",
      title: "Widgets",
    });
    expect(sshFromHttps).toEqual({
      ok: true,
      target: {
        cloneUrl: "git@git.example.com:team/widgets.git",
        repoName: "widgets",
        destinationPath: "/work/my widgets",
        projectTitle: "Widgets",
        gitCloneCommand: "git clone -- git@git.example.com:team/widgets.git '/work/my widgets'",
      },
    });

    expect(
      parseCloneRepositoryInput({
        repository: "git@code.example.com:team/service.git",
        protocol: "ssh",
        destination: "/work/service",
        title: "",
      }),
    ).toMatchObject({
      ok: true,
      target: {
        cloneUrl: "git@code.example.com:team/service.git",
        repoName: "service",
      },
    });

    expect(
      parseCloneRepositoryInput({
        repository: "git@code.example.com:team/service.git",
        protocol: "https",
        destination: "/work/service",
        title: "",
      }),
    ).toMatchObject({
      ok: true,
      target: {
        cloneUrl: "https://code.example.com/team/service.git",
        repoName: "service",
      },
    });

    expect(
      parseCloneRepositoryInput({
        repository: "ssh://git@code.example.com/team/service.git",
        protocol: "ssh",
        destination: "/work/service",
        title: "",
      }),
    ).toMatchObject({ ok: true, target: { repoName: "service" } });

    expect(
      parseCloneRepositoryInput({
        repository: "http://git.local/team/app",
        protocol: "https",
        destination: "/work/app",
        title: "",
      }),
    ).toMatchObject({ ok: true, target: { repoName: "app" } });

    expect(
      parseCloneRepositoryInput({
        repository: "not a repo",
        protocol: "https",
        destination: "/work/app",
        title: "",
      }),
    ).toEqual({ ok: false, reason: "invalid_repo" });

    expect(
      parseCloneRepositoryInput({
        repository: "acme/app",
        protocol: "https",
        destination: "/work/app",
        title: "",
      }),
    ).toEqual({
      ok: true,
      target: {
        cloneUrl: "https://github.com/acme/app.git",
        repoName: "app",
        destinationPath: "/work/app",
        projectTitle: "app",
        gitCloneCommand: "git clone -- https://github.com/acme/app.git /work/app",
      },
    });

    expect(
      parseCloneRepositoryInput({
        repository: "acme/app.git",
        protocol: "ssh",
        destination: "/work/app",
        title: "Acme App",
      }),
    ).toEqual({
      ok: true,
      target: {
        cloneUrl: "git@github.com:acme/app.git",
        repoName: "app",
        destinationPath: "/work/app",
        projectTitle: "Acme App",
        gitCloneCommand: "git clone -- git@github.com:acme/app.git /work/app",
      },
    });

    for (const unsafe of [
      "/etc/passwd",
      "../app",
      "acme/..",
      "acme/.git",
      "-acme/app",
      "acme/-app",
      "acme/app/extra",
      "acme/app;rm",
    ]) {
      expect(
        parseCloneRepositoryInput({
          repository: unsafe,
          protocol: "https",
          destination: "/work/app",
          title: "",
        }),
      ).toEqual({ ok: false, reason: "invalid_repo" });
    }

    expect(parseCloneRepositoryInput({ repository: "file:///tmp/repo", protocol: "https", destination: "/work/app", title: "" })).toMatchObject({
      ok: true, target: { cloneUrl: "file:///tmp/repo", destinationPath: "/work/app" },
    });

    expect(
      parseCloneRepositoryInput({
        repository: "https://git.example.com/team/widgets.git",
        protocol: "https",
        destination: "   ",
        title: "",
      }),
    ).toEqual({ ok: false, reason: "missing_destination" });
  });
});

describe("AddProjectCard machine target", () => {
  it("defaults to this machine and opens the selected remote folder on its owner", async () => {
    const remoteProject = makeProject("same-id", "Remote project", "/remote/project");
    const machine = { nodeId: "remote", name: "Studio" };
    const command = vi.fn<HostClient["command"]>(async (frame) => {
      if (frame.type === "open_project_folder") {
        const projectOpened = { project: remoteProject, created: true, machine };
        return { type: "command_result", reqId: "r", ok: true, value: { projectOpened } };
      }
      if (frame.type === "get_machine_new_thread_options") return { type: "command_result", reqId: "r", ok: true, value: { machineNewThreadOptions: { projects: [remoteProject], providers: [], worktreeProjectIds: [] } } };
      return { type: "command_result", reqId: "r", ok: true, value: {} };
    });
    const { host, onCreated } = mountCard({ command });
    const selector = host.querySelector<HTMLSelectElement>('select[aria-label="Machine to add the project to"]');
    expect(selector?.value).toBe("");
    await act(async () => { selector!.value = "remote"; selector!.dispatchEvent(new Event("change", { bubbles: true })); });
    await typeInto(host.querySelector<HTMLInputElement>('input[aria-label="Folder path"]')!, "/remote/project");
    await vi.waitFor(() => expect(command).toHaveBeenCalledWith(expect.objectContaining({ type: "browse_directory", partialPath: "/remote/project", machine })));
    expect(host.querySelector<HTMLInputElement>('input[type="checkbox"]')?.disabled).toBe(true);
    expect(getButton(host, "New from title").disabled).toBe(true);
    await click(getButton(host, "Add project"));
    expect(command).toHaveBeenCalledWith(expect.objectContaining({ type: "open_project_folder", workspaceRoot: "/remote/project", machine }));
    expect(onCreated).toHaveBeenCalledWith("same-id", machine, remoteProject, expect.objectContaining({ projects: [remoteProject] }));
    expect(command).not.toHaveBeenCalledWith(expect.objectContaining({ type: "create_project" }));
  });

  it("explains an older machine and does not send project commands to it", async () => {
    const { host, command } = mountCard({});
    const selector = host.querySelector<HTMLSelectElement>('select[aria-label="Machine to add the project to"]');
    expect(selector).not.toBeNull();
    await act(async () => { selector!.value = "old"; selector!.dispatchEvent(new Event("change", { bubbles: true })); });
    expect(host.textContent).toContain("Update GOAT 2 on Old machine");
    expect(command).not.toHaveBeenCalledWith(expect.objectContaining({ type: "open_project_folder" }));
  });

  it("distinguishes an unprobed machine from an offline one", async () => {
    const { host } = mountCard({});
    const selector = host.querySelector<HTMLSelectElement>('select[aria-label="Machine to add the project to"]')!;
    await act(async () => { selector.value = "unknown"; selector.dispatchEvent(new Event("change", { bubbles: true })); });
    expect(host.textContent).toContain("Checking machine support");
    expect(getButton(host, "Add project").disabled).toBe(true);
    await act(async () => { selector.value = "offline"; selector.dispatchEvent(new Event("change", { bubbles: true })); });
    expect(host.textContent).toContain("Offline is offline");
    expect(getButton(host, "Add project").disabled).toBe(true);
  });

  it("reports a missing remote folder without creating a local folder", async () => {
    const command = vi.fn<HostClient["command"]>(async (frame) => frame.type === "open_project_folder"
      ? { type: "command_result", reqId: "r", ok: false, error: { code: "not_found", reason: "workspace_root_not_found", message: "Folder does not exist", retryable: false } }
      : { type: "command_result", reqId: "r", ok: true, value: {} });
    const { host, onCreated } = mountCard({ command });
    const selector = host.querySelector<HTMLSelectElement>('select[aria-label="Machine to add the project to"]')!;
    await act(async () => { selector.value = "remote"; selector.dispatchEvent(new Event("change", { bubbles: true })); });
    await typeInto(host.querySelector<HTMLInputElement>('input[aria-label="Folder path"]')!, "/remote/missing");
    await click(getButton(host, "Add project"));
    expect(host.querySelector('[role="alert"]')?.textContent).toContain("Folder does not exist");
    expect(command).not.toHaveBeenCalledWith(expect.objectContaining({ type: "create_project" }));
    expect(onCreated).not.toHaveBeenCalled();
  });

  it("only retries the owner lookup after a remote open succeeds but lookup fails", async () => {
    const machine = { nodeId: "remote", name: "Studio" };
    const project = makeProject("same-id", "Remote project", "/remote/project");
    const command = vi.fn<HostClient["command"]>(async (frame) => {
      if (frame.type === "open_project_folder") return { type: "command_result", reqId: "r", ok: true, value: { projectOpened: { project, created: true, machine } } };
      if (frame.type === "get_machine_new_thread_options") return { type: "command_result", reqId: "r", ok: false, error: { code: "unavailable", reason: "offline", message: "Lookup failed", retryable: true } };
      return { type: "command_result", reqId: "r", ok: true, value: {} };
    });
    const { host, onCreated } = mountCard({ command });
    const selector = host.querySelector<HTMLSelectElement>('select[aria-label="Machine to add the project to"]')!;
    await act(async () => { selector.value = "remote"; selector.dispatchEvent(new Event("change", { bubbles: true })); });
    const folder = host.querySelector<HTMLInputElement>('input[aria-label="Folder path"]')!;
    await typeInto(folder, "/remote/project");
    await click(getButton(host, "Add project"));
    expect(host.textContent).toContain("Lookup failed");
    await act(async () => { folder.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })); });
    expect(command.mock.calls.filter(([frame]) => frame.type === "open_project_folder")).toHaveLength(1);
    await click(getButton(host, "Retry"));
    expect(command.mock.calls.filter(([frame]) => frame.type === "open_project_folder")).toHaveLength(1);
    expect(command.mock.calls.filter(([frame]) => frame.type === "get_machine_new_thread_options")).toHaveLength(2);
    expect(onCreated).not.toHaveBeenCalled();
  });

  it("keeps the chosen owner through clone progress and cancellation", async () => {
    const machine = { nodeId: "remote", name: "Studio" };
    const remoteProject = makeProject("same-id", "Remote project", "/work/app");
    const command = vi.fn<HostClient["command"]>(async (frame) => {
      if (frame.type === "clone_project") return { type: "command_result", reqId: "r", ok: true, value: { projectCloneStarted: { cloneId: "clone-1", snapshot: runningClone } } };
      if (frame.type === "get_machine_new_thread_options") return { type: "command_result", reqId: "r", ok: true, value: { machineNewThreadOptions: { projects: [remoteProject], providers: [], worktreeProjectIds: [] } } };
      return { type: "command_result", reqId: "r", ok: true, value: { projectCloneAction: { applied: false } } };
    });
    const { host, command: sent, onCreated } = mountCard({ command });
    const selector = host.querySelector<HTMLSelectElement>('select[aria-label="Machine to add the project to"]')!;
    await act(async () => { selector.value = "remote"; selector.dispatchEvent(new Event("change", { bubbles: true })); });
    await startHostClone(host);
    expect(sent).toHaveBeenCalledWith(expect.objectContaining({ type: "clone_project", machine }));
    await click(host.querySelector<HTMLButtonElement>("[data-clone-cancel]")!);
    expect(sent).toHaveBeenCalledWith(expect.objectContaining({ type: "cancel_project_clone", cloneId: "clone-1", machine }));
    expect(host.querySelector('[role="alert"]')).not.toBeNull();
    expect(selector.disabled).toBe(true);
    await act(async () => { selector.value = "old"; selector.dispatchEvent(new Event("change", { bubbles: true })); });
    await click(host.querySelector<HTMLButtonElement>("[data-clone-cancel]")!);
    expect(sent).toHaveBeenLastCalledWith(expect.objectContaining({ type: "cancel_project_clone", cloneId: "clone-1", machine }));
    expect(onCreated).not.toHaveBeenCalled();
  });

  it("resolves a completed remote clone against its owner even when a local project has the same id", async () => {
    const machine = { nodeId: "remote", name: "Studio" };
    const remoteProject = makeProject("same-id", "Remote project", "/remote/app");
    const command = vi.fn<HostClient["command"]>(async (frame) => {
      if (frame.type === "clone_project") return { type: "command_result", reqId: "r", ok: true, value: { projectCloneStarted: { cloneId: "clone-1", snapshot: runningClone } } };
      if (frame.type === "get_machine_new_thread_options") return { type: "command_result", reqId: "r", ok: true, value: { machineNewThreadOptions: { projects: [remoteProject], providers: [], worktreeProjectIds: [] } } };
      return { type: "command_result", reqId: "r", ok: true, value: {} };
    });
    const { host, publish, onCreated } = mountCard({ command });
    const selector = host.querySelector<HTMLSelectElement>('select[aria-label="Machine to add the project to"]')!;
    await act(async () => { selector.value = "remote"; selector.dispatchEvent(new Event("change", { bubbles: true })); });
    await startHostClone(host);
    await act(async () => { publish({ ...runningClone, phase: "done", projectId: "same-id", sequence: 2 }); });
    expect(command).toHaveBeenCalledWith({ type: "get_machine_new_thread_options", machine });
    expect(onCreated).toHaveBeenCalledWith("same-id", machine, remoteProject, expect.objectContaining({ projects: [remoteProject] }));
  });

  it("resolves an already-terminal remote start snapshot on its owner", async () => {
    const machine = { nodeId: "remote", name: "Studio" };
    const remoteProject = makeProject("same-id", "Remote project", "/remote/app");
    const command = vi.fn<HostClient["command"]>(async (frame) => {
      if (frame.type === "clone_project") return { type: "command_result", reqId: "r", ok: true, value: { projectCloneStarted: { cloneId: "clone-1", snapshot: { ...runningClone, phase: "done", projectId: "same-id", sequence: 2 } } } };
      if (frame.type === "get_machine_new_thread_options") return { type: "command_result", reqId: "r", ok: true, value: { machineNewThreadOptions: { projects: [remoteProject], providers: [], worktreeProjectIds: [] } } };
      return { type: "command_result", reqId: "r", ok: true, value: {} };
    });
    const { host, onCreated } = mountCard({ command });
    const selector = host.querySelector<HTMLSelectElement>('select[aria-label="Machine to add the project to"]')!;
    await act(async () => { selector.value = "remote"; selector.dispatchEvent(new Event("change", { bubbles: true })); });
    await startHostClone(host);
    expect(onCreated).toHaveBeenCalledWith("same-id", machine, remoteProject, expect.objectContaining({ projects: [remoteProject] }));
  });

  it("ends a remote wait when its owner no longer retains the clone", async () => {
    const command = vi.fn<HostClient["command"]>(async (frame) => {
      if (frame.type === "clone_project") return { type: "command_result", reqId: "r", ok: true, value: { projectCloneStarted: { cloneId: "clone-1", snapshot: runningClone } } };
      if (frame.type === "get_project_clone") return { type: "command_result", reqId: "r", ok: false, error: { code: "not_found", reason: "project_clone_not_found", message: "Clone no longer retained", retryable: false } };
      return { type: "command_result", reqId: "r", ok: true, value: {} };
    });
    const { host, publishUnavailable, onCreated } = mountCard({ command });
    const selector = host.querySelector<HTMLSelectElement>('select[aria-label="Machine to add the project to"]')!;
    await act(async () => { selector.value = "remote"; selector.dispatchEvent(new Event("change", { bubbles: true })); });
    await startHostClone(host);
    publishUnavailable("Connection lost");
    expect(selector.disabled).toBe(true);
    await act(async () => { selector.value = "old"; selector.dispatchEvent(new Event("change", { bubbles: true })); });
    await click(getButton(host, "Retry status"));
    expect(command).toHaveBeenCalledWith({ type: "get_project_clone", cloneId: "clone-1", machine: { nodeId: "remote", name: "Studio" } });
    expect(host.textContent).toContain("Clone no longer retained");
    expect(host.querySelector("[data-clone-progress]")).toBeNull();
    expect(onCreated).not.toHaveBeenCalled();
  });
});

describe("AddProjectCard -> Clone repository mode", () => {
  it("validates inputs, runs direct clone handler, registers resulting cwd, and calls onCreated", async () => {
    const onCloneRepository = vi.fn<CloneRepositoryHandler>(async () => ({
      ok: true,
      cwd: "/work/cloned-demo",
    }));
    const { host, command, onCreated } = mountCard({ onCloneRepository });

    await click(getButton(host, "Clone repository"));

    // Invalid URL shows inline error before calling handler.
    const repoInput = host.querySelector<HTMLInputElement>('input[aria-label="Repository URL"]');
    const destInput = host.querySelector<HTMLInputElement>('input[aria-label="Destination folder path"]');
    expect(repoInput).not.toBeNull();
    expect(destInput).not.toBeNull();

    // Submit with invalid repo
    await typeInto(repoInput as HTMLInputElement, "bad url");
    const submitButtons = Array.from(host.querySelectorAll<HTMLButtonElement>("button")).filter(
      (b) => b.textContent?.trim() === "Clone repository",
    );
    await click(submitButtons[submitButtons.length - 1] as HTMLButtonElement);
    expect(host.querySelector('[role="alert"]')?.textContent).toContain("Enter a valid repository URL");
    expect(onCloneRepository).not.toHaveBeenCalled();

    // Switch to SSH, enter valid repository URL + destination, and submit
    await click(getButton(host, "SSH"));
    await typeInto(repoInput as HTMLInputElement, "https://git.example.com/team/demo-repo.git");
    await typeInto(destInput as HTMLInputElement, "/work/cloned-demo");
    await click(submitButtons[submitButtons.length - 1] as HTMLButtonElement);

    expect(onCloneRepository).toHaveBeenCalledWith({
      repository: "https://git.example.com/team/demo-repo.git",
      protocol: "ssh",
      destination: "/work/cloned-demo",
      title: "",
      cloneUrl: "git@git.example.com:team/demo-repo.git",
    });
    expect(command).toHaveBeenCalledWith({
      type: "open_project_folder",
      workspaceRoot: "/work/cloned-demo",
    });
    expect(onCreated).toHaveBeenCalledWith("prj-cloned");
  });

  it("preserves user input and reports error inline + toast when direct clone fails", async () => {
    const onCloneRepository = vi.fn<CloneRepositoryHandler>(async () => ({
      ok: false,
      error: "Permission denied (publickey).",
    }));
    const { host, command, onCreated } = mountCard({ onCloneRepository });

    await click(getButton(host, "Clone repository"));
    const repoInput = host.querySelector<HTMLInputElement>('input[aria-label="Repository URL"]') as HTMLInputElement;
    const destInput = host.querySelector<HTMLInputElement>('input[aria-label="Destination folder path"]') as HTMLInputElement;
    const titleInput = host.querySelector<HTMLInputElement>('input[aria-label="New project name"]') as HTMLInputElement;

    await typeInto(repoInput, "https://code.example.com/team/private.git");
    await typeInto(destInput, "/work/private");
    await typeInto(titleInput, "Private Repo");

    const submitButtons = Array.from(host.querySelectorAll<HTMLButtonElement>("button")).filter(
      (b) => b.textContent?.trim() === "Clone repository",
    );
    await click(submitButtons[submitButtons.length - 1] as HTMLButtonElement);

    expect(host.querySelector('[role="alert"]')?.textContent).toBe("Permission denied (publickey).");
    expect(mocks.projectSettingsToast).toHaveBeenCalledWith(
      "error",
      "Failed to clone repository",
      "Permission denied (publickey).",
    );
    expect(command).not.toHaveBeenCalled();
    expect(onCreated).not.toHaveBeenCalled();
    // Inputs are preserved!
    expect(repoInput.value).toBe("https://code.example.com/team/private.git");
    expect(destInput.value).toBe("/work/private");
    expect(titleInput.value).toBe("Private Repo");
  });

  it("shows copyable guidance after the host refuses cloning as unavailable", async () => {
    const writeText = vi.fn(async () => undefined);
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });

    const command = vi.fn<HostClient["command"]>(async () => ({ type: "command_result", reqId: "r-1", ok: false, error: { code: "unavailable", reason: "not_available", message: "Unavailable", retryable: false } }));
    const { host, onCreated } = mountCard({ command });

    await click(getButton(host, "Clone repository"));
    expect(host.querySelector("[data-clone-fallback]")).toBeNull();

    const repoInput = host.querySelector<HTMLInputElement>('input[aria-label="Repository URL"]') as HTMLInputElement;
    const destInput = host.querySelector<HTMLInputElement>('input[aria-label="Destination folder path"]') as HTMLInputElement;
    const titleInput = host.querySelector<HTMLInputElement>('input[aria-label="New project name"]') as HTMLInputElement;

    await typeInto(repoInput, "https://git.example.com/team/cli-tool.git");
    await typeInto(destInput, "/work/cli-tool");
    await typeInto(titleInput, "CLI Tool");

    const submitButtons = Array.from(host.querySelectorAll<HTMLButtonElement>("button")).filter((button) => button.textContent?.trim() === "Clone repository");
    await click(submitButtons[submitButtons.length - 1]!);
    expect(host.querySelector("[data-clone-fallback]")).not.toBeNull();

    const cmdEl = host.querySelector("[data-clone-command]");
    expect(cmdEl?.textContent).toBe("git clone -- https://git.example.com/team/cli-tool.git /work/cli-tool");

    await click(host.querySelector<HTMLButtonElement>("[data-clone-copy-command]") as HTMLButtonElement);
    expect(writeText).toHaveBeenCalledWith("git clone -- https://git.example.com/team/cli-tool.git /work/cli-tool");
    expect(host.querySelector("[data-clone-copy-command]")?.textContent).toBe("Copied");

    // Never fakes success before user switches to From folder and confirms.
    expect(command).toHaveBeenCalledTimes(1);
    expect(onCreated).not.toHaveBeenCalled();

    // Clicking "Use cloned folder" switches to From folder pre-populated with destination + title!
    await click(host.querySelector<HTMLButtonElement>("[data-use-cloned-folder]") as HTMLButtonElement);
    const folderInput = host.querySelector<HTMLInputElement>('input[aria-label="Folder path"]');
    const folderTitleInput = host.querySelector<HTMLInputElement>('input[aria-label="New project name"]');
    expect(folderInput?.value).toBe("/work/cli-tool");
    expect(folderTitleInput?.value).toBe("CLI Tool");
  });

  it("shows live progress and sends cancellation to the host", async () => {
    const command = vi.fn<HostClient["command"]>(async (frame) => ({ type: "command_result", reqId: "r", ok: true, value: frame.type === "clone_project" ? { projectCloneStarted: { cloneId: "clone-1", snapshot: runningClone } } : { projectCloneAction: { applied: true } } }));
    const { host, publish, onCreated } = mountCard({ command });
    await startHostClone(host);
    expect(command).toHaveBeenCalledWith({ type: "clone_project", remoteUrl: "https://github.com/acme/app.git", destinationPath: "/work/app", protocol: "https" });
    publish({ ...runningClone, percent: 73, detail: "2 MiB/s", sequence: 2 });
    expect(host.querySelector("[data-clone-progress]")?.textContent).toContain("Receiving objects · 73% · 2 MiB/s");
    expect(host.querySelector("progress")?.value).toBe(73);
    await click(host.querySelector<HTMLButtonElement>("[data-clone-cancel]")!);
    expect(command).toHaveBeenCalledWith({ type: "cancel_project_clone", cloneId: "clone-1" });
    publish({ ...runningClone, phase: "cancelled", sequence: 3 });
    expect(host.querySelector('[role="alert"]')?.textContent).toContain("cancelled");
    expect(host.querySelector("[data-clone-progress]")).toBeNull();
    expect(onCreated).not.toHaveBeenCalled();
  });

  it("reports when the host does not apply a cancellation", async () => {
    const command = vi.fn<HostClient["command"]>(async (frame) => ({ type: "command_result", reqId: "r", ok: true, value: frame.type === "clone_project" ? { projectCloneStarted: { cloneId: "clone-1", snapshot: runningClone } } : { projectCloneAction: { applied: false } } }));
    const { host, onCreated } = mountCard({ command });
    await startHostClone(host);
    await click(host.querySelector<HTMLButtonElement>("[data-clone-cancel]")!);
    expect(host.querySelector('[role="alert"]')?.textContent).toBeTruthy();
    expect(host.querySelector("[data-clone-progress]")).not.toBeNull();
    expect(onCreated).not.toHaveBeenCalled();
  });

  it("selects a project when the initial clone snapshot is already terminal", async () => {
    const snapshot: ProjectCloneSnapshot = { ...runningClone, phase: "done", projectId: "prj-1", sequence: 2 };
    const command = vi.fn<HostClient["command"]>(async () => ({ type: "command_result", reqId: "r", ok: true, value: { projectCloneStarted: { cloneId: "clone-1", snapshot } } }));
    const { host, onCreated } = mountCard({ command });
    await startHostClone(host);
    expect(onCreated).toHaveBeenCalledExactlyOnceWith("prj-1");
  });

  it("reports host clone failure and re-enables the form", async () => {
    const command = vi.fn<HostClient["command"]>(async () => ({ type: "command_result", reqId: "r", ok: true, value: { projectCloneStarted: { cloneId: "clone-1", snapshot: runningClone } } }));
    const { host, publish } = mountCard({ command });
    await startHostClone(host);
    publish({ ...runningClone, phase: "failed", errorReason: "authentication_failed", error: "Permission denied", sequence: 2 });
    expect(host.querySelector('[role="alert"]')?.textContent).toBe("Authentication failed: Permission denied");
    expect(mocks.projectSettingsToast).toHaveBeenCalledWith("error", "Failed to clone repository", "Authentication failed: Permission denied");
    expect(host.querySelector<HTMLInputElement>('input[aria-label="Repository URL"]')?.disabled).toBe(false);
  });

  it("shows admission failures without offering the unavailable fallback", async () => {
    const command = vi.fn<HostClient["command"]>(async () => ({ type: "command_result", reqId: "r", ok: false, error: { code: "invalid_request", reason: "invalid_url", message: "Rejected by host", retryable: false } }));
    const { host } = mountCard({ command });
    await startHostClone(host);
    expect(host.querySelector('[role="alert"]')?.textContent).toBe("Invalid repository URL: Rejected by host");
    expect(host.querySelector("[data-clone-fallback]")).toBeNull();
    expect(host.querySelector<HTMLInputElement>('input[aria-label="Repository URL"]')?.disabled).toBe(false);
  });

  it("opens the registered project when the host clone completes", async () => {
    const command = vi.fn<HostClient["command"]>(async () => ({ type: "command_result", reqId: "r", ok: true, value: { projectCloneStarted: { cloneId: "clone-1", snapshot: runningClone } } }));
    const { host, publish, onCreated } = mountCard({ command });
    await startHostClone(host);
    publish({ ...runningClone, phase: "done", projectId: "prj-1", sequence: 2 });
    expect(onCreated).toHaveBeenCalledOnce();
    expect(onCreated).toHaveBeenCalledWith("prj-1");
    expect(command).toHaveBeenCalledTimes(1);
  });

  it("normalizes owner/repo shorthand through window.goat2Desktop.cloneRepository and registers the cloned folder", async () => {
    const cloneRepository = vi.fn(async () => ({ ok: true as const, cwd: "/work/acme-app" }));
    (window as { goat2Desktop?: unknown }).goat2Desktop = {
      platform: "linux",
      revealWindow: vi.fn(async () => undefined),
      setNotificationBadge: vi.fn(async () => undefined),
      cloneRepository,
    };

    const { host, command, onCreated } = mountCard({});
    await click(getButton(host, "Clone repository"));

    const repoInput = host.querySelector<HTMLInputElement>('input[aria-label="Repository URL"]') as HTMLInputElement;
    const destInput = host.querySelector<HTMLInputElement>('input[aria-label="Destination folder path"]') as HTMLInputElement;

    await click(getButton(host, "SSH"));
    await typeInto(repoInput, "acme/app");
    await typeInto(destInput, "/work/acme-app");

    const submitButtons = Array.from(host.querySelectorAll<HTMLButtonElement>("button")).filter(
      (b) => b.textContent?.trim() === "Clone repository",
    );
    await click(submitButtons[submitButtons.length - 1] as HTMLButtonElement);

    expect(cloneRepository).toHaveBeenCalledWith({
      url: "git@github.com:acme/app.git",
      destination: "/work/acme-app",
      protocol: "ssh",
    });
    expect(command).toHaveBeenCalledWith({
      type: "open_project_folder",
      workspaceRoot: "/work/acme-app",
    });
    expect(onCreated).toHaveBeenCalledWith("prj-cloned");
  });

  it("renders Clone repository labels and guidance in Korean locale", async () => {
    setWebLocaleForTest("ko");
    const { host } = mountCard({});

    expect(host.textContent).toContain("폴더에서 추가");
    expect(host.textContent).toContain("저장소 복제");
    expect(host.textContent).toContain("이름으로 새로 만들기");

    await click(getButton(host, "저장소 복제"));
    expect(host.textContent).toContain("저장소 URL");
    expect(host.textContent).toContain("복제 프로토콜");
    expect(host.querySelector("[data-clone-fallback]")).toBeNull();
  });
});
