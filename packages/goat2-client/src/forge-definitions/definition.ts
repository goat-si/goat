import type { PullRequestAction, PullRequestReviewVerdict, RepositoryIdentity } from "@goat2/contracts-rs";
import { canonicalRepositoryPath, normalizeGitRemoteUrl, parseGitRemoteRepository, userlessScpRemoteHost } from "./git.ts";
import { URL, type ForgeUrl } from "./url.ts";

export type SourceControlProviderInfo<Kind extends string = string> = { readonly kind: Kind; readonly name: string; readonly baseUrl: string };

/** Lowercase host (no port) and canonical repo path; `authority` retains port when host identity includes it. */
export interface ChangeRequestLink {
  readonly host: string;
  readonly repository: string;
  readonly number: number;
  readonly authority?: string;
}

export interface ParsedChangeRequestUrl extends ChangeRequestLink {
  readonly repositoryUrl: string;
}

export interface ChangeRequestTerminology {
  readonly shortLabel: string;
  /** Includes article because it depends on pronunciation (e.g. "an MR"). */
  readonly shortLabelWithArticle: string;
  readonly singular: string;
  readonly plural: string;
}

export interface ChangeRequestUrlInput {
  readonly host: string;
  readonly repository: string;
  readonly number: number;
  readonly remoteUrl?: string | undefined;
  readonly webUrl?: string | undefined;
}

export type ChangeRequestProjectIdentity = Pick<
  RepositoryIdentity,
  "canonicalKey" | "locator" | "webUrl" | "displayName" | "owner" | "name"
>;

export type ChangeRequestHostIdentity =
  | {
      readonly canonicalKey?: string | undefined;
      readonly locator?: { readonly remoteUrl: string } | undefined;
      readonly webUrl?: string | undefined;
    }
  | null
  | undefined;

export type RepositorySelectorIdentity = Pick<
  RepositoryIdentity,
  "provider" | "displayName" | "owner" | "name"
>;

export interface GitRemoteHost {
  readonly remoteUrl: string;
  /** Lowercase; keeps port for HTTP remotes, never SSH. */
  readonly host: string;
  readonly hostname: string;
}

export interface ChangeRequestCheckoutInput {
  readonly number: number;
  readonly headBranch: string;
  readonly headRepositoryNameWithOwner?: string | null | undefined;
  readonly repositoryUrl?: string | null | undefined;
}

export interface SourceControlMediaUrl {
  readonly fetchUrl: string;
  readonly fileName: string;
  readonly kind?: "image" | "video";
  /** True when bytes at `fetchUrl` never change and may be cached by URL. */
  readonly immutable?: true;
}

export interface ReferenceAutolink {
  readonly index: number;
  readonly text: string;
  readonly label: string;
  readonly url: string;
  readonly kind: "reference" | "commit" | "mention";
}

/** Plain-data icon so web and mobile share artwork without UI runtimes; paths only. */
export interface SourceControlIcon {
  readonly viewBox: string;
  /** Always `gradientUnits="userSpaceOnUse"`. */
  readonly gradients?: ReadonlyArray<SourceControlIconGradient>;
  readonly paths: ReadonlyArray<SourceControlIconPath>;
}

export interface SourceControlIconGradient {
  readonly id: string;
  readonly x1: number;
  readonly y1: number;
  readonly x2: number;
  readonly y2: number;
  readonly transform?: string;
  readonly stops: ReadonlyArray<{
    readonly offset: number;
    readonly color: string;
    readonly opacity?: number;
  }>;
}

export type SourceControlIconPaint = string | { readonly gradient: string };

export interface SourceControlIconPath {
  readonly d: string;
  readonly fill?: SourceControlIconPaint;
  readonly fillRule?: "evenodd" | "nonzero";
  readonly fillOpacity?: number;
  readonly stroke?: string;
  readonly strokeWidth?: number;
}

export function isMonochromeSourceControlIcon(icon: SourceControlIcon): boolean {
  return icon.paths.every(
    (path) =>
      (path.fill === undefined || path.fill === "currentColor") &&
      (path.stroke === undefined || path.stroke === "currentColor"),
  );
}

export interface SourceControlHostCredentials {
  readonly cliName: string;
  readonly cliLabel: string;
  readonly loginCommand: string;
  readonly tokenEnvVar: string;
  readonly tokenAccess: string;
  readonly newTokenUrl: (host: string) => string;
}

export interface SourceControlDefinition<Kind extends string = string> {
  readonly kind: Kind;
  readonly label: string;
  readonly pickerLabel: string;
  readonly icon: SourceControlIcon | null;
  readonly searchKeywords?: ReadonlyArray<string>;
  readonly credentials?: SourceControlHostCredentials;
  readonly changeRequest: ChangeRequestTerminology;
  readonly repositoryPathHint: string;
  readonly publicHost: string | null;
  readonly publishDescription: string;
  readonly publishHost: (signedInHost: string | null) => string;
  readonly newRepositoryOwner: (account: string | null) => { readonly owner: string | null } | null;
  readonly defaultCloneTransport: "https" | "ssh";
  readonly changeRequestUrl: (input: ChangeRequestUrlInput) => string | null;
  readonly parseChangeRequestUrl: (url: ForgeUrl) => ParsedChangeRequestUrl | null;
  /** Off a known host, return `url.href` when the path may already be a clone URL so no rewrite happens. */
  readonly repositoryUrlFromPage?: (url: ForgeUrl, known: boolean) => string | null;
  /** Candidate change request URL from a `reference` autolink (e.g. GitHub `#123` issue route); caller must verify. */
  readonly changeRequestUrlFromReferenceAutolink: (url: ForgeUrl) => string | null;
  readonly changeRequestActions: ReadonlySet<PullRequestAction>;
  readonly checkoutCommand: (changeRequest: ChangeRequestCheckoutInput) => string | null;
  readonly changeRequestCloseCommand?: RegExp;
  readonly changeRequestCreateCommand?: RegExp;
  readonly authorProfileUrl: (login: string, repositoryUrl: string) => string | null;
  readonly referenceAutolinks?: (
    text: string,
    repositoryUrl: string,
  ) => ReadonlyArray<ReferenceAutolink>;
  readonly hardLineBreaks?: boolean;
  readonly changeRequestChecksUrl?: (changeRequestUrl: string) => string;
  readonly changeRequestActionsWhenUnreported?: ReadonlySet<PullRequestAction>;
  /** `host` when one search reads every repository on the host (page size bounds all repos together). */
  readonly changeRequestListScope?: "host" | "repository";
  readonly reviewSummaryRequired: (verdict: PullRequestReviewVerdict) => boolean;
  readonly checkoutCommandArgument: (input: string) => string | null;
  readonly isChangeRequestReference: (url: string) => boolean;
  readonly isChangeRequestInRepository: (
    identity: ChangeRequestProjectIdentity,
    link: ChangeRequestLink,
  ) => boolean;
  readonly canReadChangeRequestOnHost: (
    identity: ChangeRequestProjectIdentity,
    link: ChangeRequestLink,
  ) => boolean;
  readonly checkoutChangeRequestHost: (identity: ChangeRequestProjectIdentity) => string | null;
  readonly changeRequestHeadRef?: (number: number) => string;
  readonly recognizeRemote: (remote: GitRemoteHost) => SourceControlProviderInfo<Kind> | null;
  readonly changeRequestHost?: (identity: ChangeRequestHostIdentity) => string;
  readonly repositorySelector?: (identity: RepositorySelectorIdentity) => string | null;
  /** Persisted keys depend on this output; must remain stable. */
  readonly repositoryKeyFromRemote?: (key: string) => string | null;
  readonly canonicalRepositoryKey?: (key: string) => string | null;
  readonly mediaUrl?: (url: ForgeUrl) => SourceControlMediaUrl | null;
  readonly rawFileUrl?: (input: {
    readonly repositoryUrl: string;
    readonly sha: string;
    readonly path: string;
  }) => string | null;
}

export function parseChangeRequestPath(url: ForgeUrl, route: RegExp): ParsedChangeRequestUrl | null {
  if (url.protocol !== "https:" && url.protocol !== "http:") return null;
  const match = route.exec(url.pathname);
  const repository = match?.[1];
  const number = Number(match?.[2]);
  return repository && Number.isSafeInteger(number) && number > 0
    ? {
        host: url.hostname.toLowerCase(),
        repository: canonicalRepositoryPath(repository),
        number,
        repositoryUrl: `${url.origin}/${repository}`,
      }
    : null;
}

export function repositoryUrlFromPagePath(url: ForgeUrl, route: RegExp): string | null {
  const repository = route.exec(url.pathname)?.[1];
  if (!repository) return null;
  // Keeps the credentials and port a private clone relies on.
  const repositoryUrl = new URL(url);
  repositoryUrl.pathname = `/${repository}`;
  repositoryUrl.search = "";
  repositoryUrl.hash = "";
  return repositoryUrl.href;
}

export function changeRequestUrlBelow(webUrl: string, route: string): string {
  return `${webUrl.replace(/\/+$/u, "")}/${route}`;
}

export function remoteWebOrigin(host: string, remoteUrl: string | undefined): string {
  try {
    const remote = new URL(remoteUrl ?? "");
    if (
      (remote.protocol === "http:" || remote.protocol === "https:") &&
      (remote.hostname.toLowerCase() === host.toLowerCase() ||
        remote.host.toLowerCase() === host.toLowerCase())
    ) {
      return remote.origin;
    }
  } catch {
    // SSH remotes do not specify the server's web origin.
  }
  return `https://${host}`;
}

export function defineSourceControl<const Definition extends SourceControlDefinition>(
  definition: Definition,
): Definition {
  return definition;
}

export function isChangeRequestAuthorityOfProject(
  identity: ChangeRequestProjectIdentity,
  link: ChangeRequestLink,
): boolean {
  if (link.authority === undefined) return true;
  try {
    const remote = new URL(identity.locator.remoteUrl);
    if (remote.protocol === "http:" || remote.protocol === "https:") {
      return remote.host.toLowerCase() === link.authority;
    }
  } catch {
    // SSH remotes do not specify the server's HTTP port.
  }
  return true;
}

export function projectChangeRequestHost<const Kind extends string | undefined>(
  identity: ChangeRequestHostIdentity,
  kind: Kind,
): string | Kind {
  const host = identity?.canonicalKey?.split("/")[0]?.trim();
  return host === undefined || host.length === 0 ? kind : host.toLowerCase();
}

export function isChangeRequestOnProjectHost(
  projectHost: string,
  identity: ChangeRequestProjectIdentity,
  link: ChangeRequestLink,
): boolean {
  if (!isChangeRequestAuthorityOfProject(identity, link)) return false;
  return projectHost === link.host.toLowerCase() || projectHost === link.authority;
}

function projectRepositoryPath(identity: ChangeRequestProjectIdentity): string | null {
  return (
    identity.displayName ??
    (identity.owner && identity.name ? `${identity.owner}/${identity.name}` : null)
  );
}

export function isChangeRequestInProjectRepository(
  projectHost: string,
  identity: ChangeRequestProjectIdentity,
  link: ChangeRequestLink,
): boolean {
  const repository = projectRepositoryPath(identity);
  return (
    repository !== null &&
    canonicalRepositoryPath(repository) === canonicalRepositoryPath(link.repository) &&
    isChangeRequestOnProjectHost(projectHost, identity, link)
  );
}

function hasBracketedHost(text: string): boolean {
  const atBracket = text.indexOf("@[");
  const hostStart = atBracket >= 0 ? atBracket + 1 : 0;
  return text.startsWith("[", hostStart) && text.includes("]", hostStart + 1);
}

// Follows Git's connect.c split (brackets on remote and host part) and ssh's last-"@" split.
function scpRemoteHost(remote: string): string | null {
  const colon = remote.indexOf(":");
  if (colon < 0 || remote.includes("://")) return null;
  const slash = remote.indexOf("/");
  if (slash >= 0 && slash < colon) return null;
  const userHost = remote.slice(0, colon);
  if (hasBracketedHost(remote) || hasBracketedHost(userHost)) return null;
  if (userHost.startsWith("-") || remote.startsWith("-", colon + 1)) return null;
  const at = userHost.lastIndexOf("@");
  const host = at > 0 ? userHost.slice(at + 1) : "";
  return host.trim().length > 0 ? host : null;
}

export function parseGitRemoteHost(remoteUrl: string): GitRemoteHost | null {
  const trimmed = remoteUrl.trim();
  if (trimmed.length === 0) return null;
  let host: string;
  const scpHost = scpRemoteHost(trimmed) ?? userlessScpRemoteHost(trimmed);
  if (scpHost) {
    host = scpHost.toLowerCase();
  } else {
    try {
      const url = new URL(trimmed);
      host = (url.protocol === "ssh:" ? url.hostname : url.host).toLowerCase();
    } catch {
      return null;
    }
  }
  if (host.length === 0) return null;
  let hostname: string;
  try {
    hostname = new URL(`https://${host}`).hostname.toLowerCase();
  } catch {
    hostname = host.replace(/:\d+$/u, "").toLowerCase();
  }
  return { remoteUrl: trimmed, host, hostname };
}

export function unknownRemoteProvider(remote: GitRemoteHost): SourceControlProviderInfo {
  return {
    kind: "unknown",
    name: remote.host,
    baseUrl: `https://${remote.host}`,
  };
}

function defaultRepositorySelector(
  identity: RepositorySelectorIdentity | null | undefined,
): string | null {
  if (!identity) return null;
  if (identity.displayName) return identity.displayName;
  return identity.owner && identity.name ? `${identity.owner}/${identity.name}` : null;
}

export const UNKNOWN_SOURCE_CONTROL_CLIENT: SourceControlDefinition = {
  kind: "unknown",
  label: "source control",
  pickerLabel: "source control",
  icon: null,
  changeRequest: {
    shortLabel: "change request",
    shortLabelWithArticle: "a change request",
    singular: "change request",
    plural: "change requests",
  },
  repositoryPathHint: "URL",
  publicHost: null,
  publishDescription: "Your signed-in server",
  publishHost: (signedInHost) => signedInHost ?? "your server",
  newRepositoryOwner: () => null,
  defaultCloneTransport: "ssh",
  changeRequestUrl: () => null,
  parseChangeRequestUrl: () => null,
  changeRequestUrlFromReferenceAutolink: () => null,
  changeRequestActions: new Set(),
  checkoutCommand: () => null,
  authorProfileUrl: () => null,
  reviewSummaryRequired: () => false,
  checkoutCommandArgument: () => null,
  isChangeRequestReference: () => false,
  checkoutChangeRequestHost: () => null,
  recognizeRemote: () => null,
  isChangeRequestInRepository: (identity, link) =>
    isChangeRequestInProjectRepository(
      projectChangeRequestHost(identity, "unknown"),
      identity,
      link,
    ),
  canReadChangeRequestOnHost: (identity, link) =>
    isChangeRequestOnProjectHost(projectChangeRequestHost(identity, "unknown"), identity, link),
};

export interface ParsedChangeRequest<D extends SourceControlDefinition = SourceControlDefinition> {
  readonly definition: D;
  readonly link: ParsedChangeRequestUrl;
}

export interface SourceControlMedia<D extends SourceControlDefinition = SourceControlDefinition> extends SourceControlMediaUrl {
  readonly definition: D;
}

export interface SourceControlDefinitionRegistry<D extends SourceControlDefinition = SourceControlDefinition> {
  readonly definitions: ReadonlyArray<D>;
  readonly get: (kind: string | null | undefined) => D;
  readonly find: (kind: string) => D | undefined;
  readonly findByPublicHost: (hostname: string) => D | undefined;
  readonly findByPublicDomain: (hostname: string) => D | undefined;
  readonly parseChangeRequestUrl: (url: string) => ParsedChangeRequest<D> | null;
  readonly findByChangeRequestUrl: (url: string) => D | undefined;
  readonly hostLabelForChangeRequestUrl: (url: string) => string;
  readonly isSameChangeRequest: (left: string, right: string) => boolean;
  readonly changeRequestUrlFromReferenceAutolink: (url: string) => string | null;
  readonly repositoryUrlFromPage: (url: string) => string | null;
  readonly recognizeRemote: (remoteUrl: string) => SourceControlProviderInfo<D["kind"]> | null;
  readonly repositoryKeyFromRemote: (remoteUrl: string) => string;
  readonly canonicalRepositoryKey: (key: string) => string;
  readonly findByRepositoryKey: (key: string) => D | undefined;
  readonly repositorySelector: (
    identity: RepositorySelectorIdentity | null | undefined,
  ) => string | null;
  readonly changeRequestHost: <const Kind extends string | undefined>(
    identity: ChangeRequestHostIdentity,
    kind: Kind,
  ) => string | Kind;
  readonly mediaUrl: (url: string) => SourceControlMedia<D> | null;
}

function httpUrl(value: string): ForgeUrl | null {
  try {
    const url = new URL(value);
    return url.protocol === "https:" || url.protocol === "http:" ? url : null;
  } catch {
    return null;
  }
}

function inOrder<D extends SourceControlDefinition>(
  definitions: ReadonlyArray<D>,
  firstKinds: ReadonlyArray<D["kind"]> | undefined,
): ReadonlyArray<D> {
  const first = (firstKinds ?? []).flatMap(
    (kind) => definitions.find((definition) => definition.kind === kind) ?? [],
  );
  return [...first, ...definitions.filter((definition) => !first.includes(definition))];
}

/** Claim host-specific URL routes before any-host ones; remote recognition uses a separate order for shared host labels. */
export function makeSourceControlDefinitionRegistry<D extends SourceControlDefinition>(
  definitions: ReadonlyArray<D>,
  options?: {
    readonly claimChangeRequestUrlsFirst?: ReadonlyArray<D["kind"]>;
    readonly recognizeRemotesIn?: ReadonlyArray<D["kind"]>;
    readonly unknown?: D;
  },
): SourceControlDefinitionRegistry<D> {
  const byKind = new Map<string, D>();
  for (const definition of definitions) {
    if (byKind.has(definition.kind)) {
      throw new Error(`Source control host '${definition.kind}' is defined more than once.`);
    }
    byKind.set(definition.kind, definition);
  }
  const claimOrder = inOrder(definitions, options?.claimChangeRequestUrlsFirst);
  const recognitionOrder = inOrder(definitions, options?.recognizeRemotesIn);
  const canonicalKeyPath = (key: string) => {
    const slash = key.indexOf("/");
    return slash < 0
      ? key
      : `${key.slice(0, slash)}/${canonicalRepositoryPath(key.slice(slash + 1))}`;
  };
  const repositoryKeyOwner = (written: string) => {
    const key = canonicalKeyPath(written);
    for (const definition of definitions) {
      const canonical = definition.canonicalRepositoryKey?.(key);
      if (canonical != null) return { definition, canonical };
    }
    return undefined;
  };
  const remoteOwner = (remote: GitRemoteHost) =>
    recognitionOrder.find((definition) => definition.recognizeRemote(remote) !== null);
  const parseChangeRequestUrl = (value: string): ParsedChangeRequest<D> | null => {
    const url = httpUrl(value);
    if (url === null) return null;
    for (const definition of claimOrder) {
      const link = definition.parseChangeRequestUrl(url);
      if (link !== null) return { definition, link };
    }
    return null;
  };
  return {
    definitions,
    get: (kind) =>
      (kind == null ? definitions[0] : byKind.get(kind)) ?? (options?.unknown ?? UNKNOWN_SOURCE_CONTROL_CLIENT as D),
    find: (kind) => byKind.get(kind),
    findByPublicHost: (hostname) => {
      const host = hostname.toLowerCase();
      return definitions.find((definition) => definition.publicHost === host);
    },
    findByPublicDomain: (hostname) => {
      const host = hostname.toLowerCase();
      return definitions.find(
        (definition) =>
          definition.publicHost !== null &&
          (host === definition.publicHost || host.endsWith(`.${definition.publicHost}`)),
      );
    },
    parseChangeRequestUrl,
    findByChangeRequestUrl: (url) => parseChangeRequestUrl(url)?.definition,
    hostLabelForChangeRequestUrl: (url) =>
      parseChangeRequestUrl(url)?.definition.label ?? "the host",
    isSameChangeRequest: (left, right) => {
      const a = parseChangeRequestUrl(left)?.link;
      const b = parseChangeRequestUrl(right)?.link;
      return (
        a !== undefined &&
        b !== undefined &&
        a.host === b.host &&
        a.repository === b.repository &&
        a.number === b.number &&
        a.authority === b.authority
      );
    },
    changeRequestUrlFromReferenceAutolink: (value) => {
      const url = httpUrl(value);
      if (url === null) return null;
      for (const definition of claimOrder) {
        const candidate = definition.changeRequestUrlFromReferenceAutolink(url);
        if (candidate !== null) return candidate;
      }
      return null;
    },
    repositoryUrlFromPage: (value) => {
      const url = httpUrl(value);
      if (url === null) return null;
      // A recognized host's paths are its own, so another host's any-host route never rewrites them.
      const remote = parseGitRemoteHost(value);
      const owner = remote === null ? undefined : remoteOwner(remote);
      if (owner) return owner.repositoryUrlFromPage?.(url, true) ?? null;
      // Elsewhere a path ending in `.git` is already a clone URL, whatever routes it contains.
      if (url.pathname.replace(/\/$/u, "").endsWith(".git")) return null;
      // On an unrecognized host, only rewrite when every route that matches agrees. A route that
      // answers with the page itself says it may already be the clone URL.
      const [repositoryUrl, ...others] = new Set(
        claimOrder.flatMap((definition) => definition.repositoryUrlFromPage?.(url, false) ?? []),
      );
      return repositoryUrl !== undefined && repositoryUrl !== url.href && others.length === 0
        ? repositoryUrl
        : null;
    },
    recognizeRemote: (remoteUrl) => {
      const remote = parseGitRemoteHost(remoteUrl);
      if (remote === null) return null;
      for (const definition of recognitionOrder) {
        const provider = definition.recognizeRemote(remote);
        if (provider !== null) return provider;
      }
      return unknownRemoteProvider(remote) as SourceControlProviderInfo<D["kind"]>;
    },
    repositoryKeyFromRemote: (remoteUrl) => {
      const key = normalizeGitRemoteUrl(remoteUrl);
      const written = parseGitRemoteRepository(remoteUrl, { keepGitSuffix: true });
      if (written === null) return key;
      for (const definition of definitions) {
        const spelled = definition.repositoryKeyFromRemote?.(`${written.host}/${written.path}`);
        if (spelled != null) return spelled;
      }
      return key;
    },
    canonicalRepositoryKey: (key) => repositoryKeyOwner(key)?.canonical ?? canonicalKeyPath(key),
    findByRepositoryKey: (key) => repositoryKeyOwner(key)?.definition,
    repositorySelector: (identity) =>
      identity?.provider === undefined
        ? defaultRepositorySelector(identity)
        : (byKind.get(identity.provider)?.repositorySelector ?? defaultRepositorySelector)(
            identity,
          ),
    changeRequestHost: (identity, kind) =>
      (kind === undefined ? undefined : byKind.get(kind)?.changeRequestHost?.(identity)) ??
      projectChangeRequestHost(identity, kind),
    mediaUrl: (value) => {
      const url = httpUrl(value);
      if (url === null) return null;
      for (const definition of definitions) {
        const media = definition.mediaUrl?.(url);
        if (media != null) return { ...media, definition };
      }
      return null;
    },
  };
}
