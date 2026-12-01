// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Project } from "@goat2/contracts-rs";
import { HostProvider } from "../../host/HostProvider.tsx";
import type { HostClient } from "../../host/client.ts";
import { setWebLocaleForTest } from "../../i18n/index.ts";
import { parseCloneRepositoryInput } from "./projectHelpers.ts";
import { AddProjectCard, type CloneRepositoryHandler } from "./AddProjectCard.tsx";

const mocks = vi.hoisted(() => ({
  projectSettingsToast: vi.fn(),
}));

vi.mock("@v1/surfaces", () => ({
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
  const client = { command, setDocumentHidden: vi.fn() } as unknown as HostClient;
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
  return { host, command, onCreated, onCancel };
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
  it("validates https, http, ssh, scp git@, and owner/repo shorthand across protocols", () => {
    const httpsShorthand = parseCloneRepositoryInput({
      repository: "acme/widgets",
      protocol: "https",
      destination: "/work/widgets",
      title: "",
    });
    expect(httpsShorthand).toEqual({
      ok: true,
      target: {
        cloneUrl: "https://github.com/acme/widgets.git",
        repoName: "widgets",
        destinationPath: "/work/widgets",
        projectTitle: "widgets",
        gitCloneCommand: "git clone https://github.com/acme/widgets.git /work/widgets",
      },
    });

    const sshShorthand = parseCloneRepositoryInput({
      repository: "acme/widgets",
      protocol: "ssh",
      destination: "/work/my widgets",
      title: "Widgets",
    });
    expect(sshShorthand).toEqual({
      ok: true,
      target: {
        cloneUrl: "git@github.com:acme/widgets.git",
        repoName: "widgets",
        destinationPath: "/work/my widgets",
        projectTitle: "Widgets",
        gitCloneCommand: "git clone git@github.com:acme/widgets.git '/work/my widgets'",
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
        cloneUrl: "git@code.example.com:team/service.git",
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
        repository: "acme/widgets",
        protocol: "https",
        destination: "   ",
        title: "",
      }),
    ).toEqual({ ok: false, reason: "missing_destination" });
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
    const repoInput = host.querySelector<HTMLInputElement>('input[aria-label="Repository URL or owner/repo"]');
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

    // Switch to SSH, enter valid owner/repo + destination, and submit
    await click(getButton(host, "SSH"));
    await typeInto(repoInput as HTMLInputElement, "acme/demo-repo");
    await typeInto(destInput as HTMLInputElement, "/work/cloned-demo");
    await click(submitButtons[submitButtons.length - 1] as HTMLButtonElement);

    expect(onCloneRepository).toHaveBeenCalledWith({
      repository: "acme/demo-repo",
      protocol: "ssh",
      destination: "/work/cloned-demo",
      title: "",
      cloneUrl: "git@github.com:acme/demo-repo.git",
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
    const repoInput = host.querySelector<HTMLInputElement>('input[aria-label="Repository URL or owner/repo"]') as HTMLInputElement;
    const destInput = host.querySelector<HTMLInputElement>('input[aria-label="Destination folder path"]') as HTMLInputElement;
    const titleInput = host.querySelector<HTMLInputElement>('input[aria-label="New project name"]') as HTMLInputElement;

    await typeInto(repoInput, "https://code.example.com/acme/private.git");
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
    expect(repoInput.value).toBe("https://code.example.com/acme/private.git");
    expect(destInput.value).toBe("/work/private");
    expect(titleInput.value).toBe("Private Repo");
  });

  it("shows honest git clone guidance + copyable command + 'Use cloned folder' switch when no clone handler is wired", async () => {
    const writeText = vi.fn(async () => undefined);
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });

    const { host, command, onCreated } = mountCard({});

    await click(getButton(host, "Clone repository"));
    expect(host.querySelector("[data-clone-fallback]")).not.toBeNull();

    const repoInput = host.querySelector<HTMLInputElement>('input[aria-label="Repository URL or owner/repo"]') as HTMLInputElement;
    const destInput = host.querySelector<HTMLInputElement>('input[aria-label="Destination folder path"]') as HTMLInputElement;
    const titleInput = host.querySelector<HTMLInputElement>('input[aria-label="New project name"]') as HTMLInputElement;

    await typeInto(repoInput, "acme/cli-tool");
    await typeInto(destInput, "/work/cli-tool");
    await typeInto(titleInput, "CLI Tool");

    const cmdEl = host.querySelector("[data-clone-command]");
    expect(cmdEl?.textContent).toBe("git clone https://github.com/acme/cli-tool.git /work/cli-tool");

    await click(host.querySelector<HTMLButtonElement>("[data-clone-copy-command]") as HTMLButtonElement);
    expect(writeText).toHaveBeenCalledWith("git clone https://github.com/acme/cli-tool.git /work/cli-tool");
    expect(host.querySelector("[data-clone-copy-command]")?.textContent).toBe("Copied");

    // Never fakes success before user switches to From folder and confirms.
    expect(command).not.toHaveBeenCalled();
    expect(onCreated).not.toHaveBeenCalled();

    // Clicking "Use cloned folder" switches to From folder pre-populated with destination + title!
    await click(host.querySelector<HTMLButtonElement>("[data-use-cloned-folder]") as HTMLButtonElement);
    const folderInput = host.querySelector<HTMLInputElement>('input[aria-label="Folder path"]');
    const folderTitleInput = host.querySelector<HTMLInputElement>('input[aria-label="New project name"]');
    expect(folderInput?.value).toBe("/work/cli-tool");
    expect(folderTitleInput?.value).toBe("CLI Tool");
  });

  it("renders Clone repository labels and guidance in Korean locale", async () => {
    setWebLocaleForTest("ko");
    const { host } = mountCard({});

    expect(host.textContent).toContain("폴더에서 추가");
    expect(host.textContent).toContain("저장소 복제");
    expect(host.textContent).toContain("이름으로 새로 만들기");

    await click(getButton(host, "저장소 복제"));
    expect(host.textContent).toContain("저장소 URL 또는 owner/repo");
    expect(host.textContent).toContain("복제 프로토콜");
    expect(host.textContent).toContain("이 호스트에서는 아직 직접 복제를 지원하지 않아요");
  });
});
