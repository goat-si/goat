// Adapted from Orca src/main/azure-devops/repository-ref.ts:1-206 @ 1ff2ea4ccf43
// (github.com/stablyai/orca, MIT, Copyright (c) 2026 Lovecast Inc.) and
// src/shared/git/remotes/azure-devops-organization-name.ts. GOAT 2 reads the reference from the
// admitted PR key instead of probing the checkout's remote, adds the organization URL that
// _apis/connectionData lives under, and compares links in v1's canonical spelling
// (web/src/v1/packages/source-control-azure-devops/src/shared/definition.ts:35-60).

export type AzureDevOpsRepoRef = {
  host: string;
  project: string;
  repository: string;
  apiBaseUrl: string;
  webBaseUrl: string;
  /** Where the collection-level identity read (_apis/connectionData) lives. */
  organizationUrl: string;
  organization: string | null;
};

/** A vs-ssh remote's org becomes the API hostname that receives the PAT, so only plain org names pass. */
export function isAzureDevOpsOrganizationName(value: string): boolean {
  return /^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?$/i.test(value);
}

function decodeSegment(value: string): string {
  try { return decodeURIComponent(value); } catch { return value; }
}

function joinUrl(origin: string, segments: readonly string[]): string {
  const path = segments.map(encodeURIComponent).join("/");
  return path ? `${origin.replace(/\/+$/, "")}/${path}` : origin.replace(/\/+$/, "");
}

function splitPath(path: string): string[] {
  return path
    .replace(/\/+$/, "")
    .replace(/\.git$/i, "")
    .split("/")
    .map((part) => part.trim())
    .filter(Boolean)
    .map(decodeSegment);
}

function parseGitHttpPath(parts: readonly string[]): { prefix: string[]; project: string; repository: string } | null {
  const gitIndex = parts.findIndex((part) => part.toLowerCase() === "_git");
  if (gitIndex < 1 || gitIndex + 1 >= parts.length || gitIndex + 2 !== parts.length) return null;
  const project = parts[gitIndex - 1];
  const repository = parts[gitIndex + 1];
  if (!project || !repository) return null;
  return { prefix: parts.slice(0, gitIndex - 1), project, repository };
}

// Azure's cloud clone URLs omit the project when the repository has the same name.
function restoreOmittedProject(parts: string[], projectIndex: number): string[] {
  const repository = parts[projectIndex + 1];
  return repository && parts[projectIndex]?.toLowerCase() === "_git" ? parts.toSpliced(projectIndex, 0, repository) : parts;
}

function parseDevAzureUrl(url: URL): AzureDevOpsRepoRef | null {
  const parsed = parseGitHttpPath(restoreOmittedProject(splitPath(url.pathname), 1));
  const organization = parsed?.prefix[0];
  if (!parsed || !organization || parsed.prefix.length !== 1 || !isAzureDevOpsOrganizationName(organization)) return null;
  return {
    host: "dev.azure.com",
    organization,
    project: parsed.project,
    repository: parsed.repository,
    apiBaseUrl: joinUrl("https://dev.azure.com", [organization, parsed.project]),
    webBaseUrl: joinUrl("https://dev.azure.com", [organization, parsed.project, "_git", parsed.repository]),
    organizationUrl: joinUrl("https://dev.azure.com", [organization]),
  };
}

function parseVisualStudioUrl(url: URL): AzureDevOpsRepoRef | null {
  const parts = splitPath(url.pathname);
  const projectIndex = parts[0]?.toLowerCase() === "defaultcollection" ? 1 : 0;
  const parsed = parseGitHttpPath(restoreOmittedProject(parts, projectIndex));
  const suffix = ".visualstudio.com";
  const host = url.hostname.toLowerCase();
  if (!parsed || !host.endsWith(suffix) || parsed.prefix.length !== projectIndex) return null;
  const organization = host.slice(0, -suffix.length);
  if (!organization || !isAzureDevOpsOrganizationName(organization)) return null;
  return {
    host,
    organization,
    project: parsed.project,
    repository: parsed.repository,
    apiBaseUrl: joinUrl(url.origin, [...parsed.prefix, parsed.project]),
    webBaseUrl: joinUrl(url.origin, [...parsed.prefix, parsed.project, "_git", parsed.repository]),
    organizationUrl: url.origin,
  };
}

/**
 * The repository a PR key names, on the snapshot's own origin. The key's repository is v1's
 * web path up to and including _git/<name> (lowercase); the origin says http or https.
 */
export function azureDevOpsRepoRefForKey(origin: string, host: string, repository: string): AzureDevOpsRepoRef | null {
  let base: URL;
  try { base = new URL(origin); } catch { return null; }
  if (base.origin !== origin || base.host.toLowerCase() !== host.toLowerCase() || base.username || base.password) return null;
  if (!/^[^?#\s\\]+$/.test(repository) || repository.startsWith("/") || repository.split("/").some((part) => !part || part === "." || part === "..")) return null;
  let url: URL;
  try { url = new URL(`${origin}/${repository}`); } catch { return null; }
  if (url.origin !== base.origin || url.search || url.hash) return null;
  const hostname = url.hostname.toLowerCase();
  if (hostname === "dev.azure.com") return url.protocol === "https:" ? parseDevAzureUrl(url) : null;
  if (hostname.endsWith(".visualstudio.com")) return url.protocol === "https:" ? parseVisualStudioUrl(url) : null;
  // Azure DevOps Server: identified by the _git path; the collection is the path before the project.
  const parsed = parseGitHttpPath(splitPath(url.pathname));
  if (!parsed || !["http:", "https:"].includes(url.protocol)) return null;
  return {
    host: url.host.toLowerCase(),
    organization: null,
    project: parsed.project,
    repository: parsed.repository,
    apiBaseUrl: joinUrl(url.origin, [...parsed.prefix, parsed.project]),
    webBaseUrl: joinUrl(url.origin, [...parsed.prefix, parsed.project, "_git", parsed.repository]),
    organizationUrl: joinUrl(url.origin, parsed.prefix),
  };
}

/**
 * One spelling for every Azure DevOps Services link of a repository (v1 definition.ts
 * canonicalRepositoryKey): <org>.visualstudio.com[/DefaultCollection] becomes dev.azure.com/<org>.
 * Segments are decoded and lowercased; Azure names are case-insensitive.
 */
export function canonicalAzureDevOpsPath(value: string): string | null {
  let url: URL;
  try { url = new URL(value); } catch { return null; }
  if (url.username || url.password) return null;
  const parts = url.pathname.split("/").filter(Boolean).map((part) => decodeSegment(part).toLowerCase());
  const host = url.host.toLowerCase();
  if (host.endsWith(".visualstudio.com") && url.protocol === "https:") {
    const organization = host.slice(0, -".visualstudio.com".length);
    const rest = parts[0] === "defaultcollection" ? parts.slice(1) : parts;
    return ["dev.azure.com", organization, ...rest].join("/");
  }
  return [host, ...parts].join("/");
}

/** True when a provider link is this repository's pull request page. */
export function isAzureDevOpsPullRequestLink(ref: AzureDevOpsRepoRef, link: string, number: number): boolean {
  const expected = canonicalAzureDevOpsPath(`${ref.webBaseUrl}/pullrequest/${number}`);
  const actual = canonicalAzureDevOpsPath(link.replace(/\/+$/, ""));
  return expected !== null && actual === expected;
}
