import type { Project } from "@goat2/contracts-rs";
import { webT } from "../../../../i18n/index.ts";
import type { ForgePort } from "./forgePort.ts";
import type { IssueExecute } from "./IssueWriteControls.tsx";
import type { ProjectPullRequestPageState, WorkspacePullRequestProject } from "./pullRequestsScreen.logic.ts";

type ProjectWithIdentity = Pick<Project, "id"> & Partial<Pick<Project, "repositoryIdentity">>;

export function issueRepositoriesForPages(pages: readonly ProjectPullRequestPageState[], projects: readonly ProjectWithIdentity[], workspaceProjects: readonly WorkspacePullRequestProject[]) {
  const repositories = pages.filter((page) => page.host.toLowerCase() === "github.com" || projects.some((project) => project.id === page.projectId && project.repositoryIdentity?.provider === "github")).map((page) => ({ title: page.projectTitle, cwd: page.cwd, host: page.host, repository: page.repository }));
  for (const project of workspaceProjects) {
    if (repositories.some((repository) => repository.cwd === project.workspaceRoot)) continue;
    const identity = projects.find((item) => item.id === project.id)?.repositoryIdentity;
    if (identity?.provider !== "github") continue;
    try {
      const parsed = new URL(`https://${identity.canonicalKey}`);
      const segments = parsed.pathname.split("/").filter(Boolean);
      if (parsed.username || parsed.password || parsed.search || parsed.hash || segments.length !== 2 || segments.some((segment) => !/^[A-Za-z0-9_.-]+$/u.test(segment) || segment === "." || segment === "..")) continue;
      repositories.push({ title: project.title, cwd: project.workspaceRoot, host: parsed.host, repository: segments.join("/") });
    } catch { /* An invalid configured identity cannot be used for a write. */ }
  }
  return repositories;
}

export function issueExecutor(port: ForgePort): IssueExecute {
  return async (target, input) => {
    if (!port.issueWrite) throw new Error(webT("pullRequestPanel.issueLoadFailed"));
    return port.issueWrite({ cwd: target.cwd, issue: { host: target.host, repository: target.repository, number: target.number }, input, ...(target.threadId ? { threadId: target.threadId } : {}), ...(target.machine ? { machine: target.machine } : {}), ...(target.expectedAccountId ? { expectedAccountId: target.expectedAccountId } : {}) });
  };
}
