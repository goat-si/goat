// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Project } from "@goat2/contracts-rs";
import { setWebLocaleForTest } from "../../i18n/index.ts";
import { ProjectTaskFolderSecretsCard } from "./ProjectTaskFolderSecretsCard.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
let cleanup: (() => void) | null = null;

async function mount(node: React.ReactElement) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  await act(async () => root.render(node));
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

afterEach(() => {
  cleanup?.();
  cleanup = null;
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
});

function sampleProject(): Project {
  return {
    id: "proj-1",
    title: "GOAT",
    workspaceRoot: "/repo/main",
    scripts: [],
    memberRoots: [
      { id: "main", path: "/repo/main", primary: true },
      { id: "web", path: "/repo/web", primary: false },
    ],
  } as unknown as Project;
}

describe("ProjectTaskFolderSecretsCard", () => {
  it("lists task folder members, removes non-primary member, and runs project.secrets_check", async () => {
    setWebLocaleForTest("en");
    const onSaveMembers = vi.fn(async () => {});
    const onCheckSecrets = vi.fn(async () => [
      { key: "OPENAI_API_KEY", source: "1password", status: "ok" },
      { key: "STRIPE_SECRET", source: "aws", status: "missing", reason: "Vault locked" },
    ]);

    const host = await mount(
      createElement(ProjectTaskFolderSecretsCard, {
        project: sampleProject(),
        onSaveMembers,
        onCheckSecrets,
      }),
    );

    expect(host.querySelector('[data-task-folder-member="main"]')).not.toBeNull();
    expect(host.querySelector('[data-task-folder-member="web"]')).not.toBeNull();

    await act(async () => host.querySelector<HTMLButtonElement>('[data-task-folder-remove="web"]')?.click());
    expect(onSaveMembers).toHaveBeenCalledWith([{ path: "/repo/main", primary: true }]);

    await act(async () => host.querySelector<HTMLButtonElement>('[data-project-secrets-check-btn]')?.click());
    expect(onCheckSecrets).toHaveBeenCalledWith("proj-1");
    expect(host.querySelector('[data-project-secret-row="OPENAI_API_KEY"]')).not.toBeNull();
    expect(host.querySelector('[data-project-secret-row="STRIPE_SECRET"]')?.textContent).toContain("Vault locked");
  });
});
