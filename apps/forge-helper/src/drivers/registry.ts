import type { ServerSettings } from "../../../../packages/v1/contracts/src/settings.ts";
import { isAbsolute } from "node:path";
import { ForgeError, hasOnlyKeys, isObject, type ForgeDriver, type ForgeProviderStatus } from "../protocol.ts";
import type { ProviderRuntime } from "./runtime.ts";
import type { ProviderAdapter, ProviderAdapterFactory } from "./types.ts";

// The closed settings boundary uses these provider IDs; v1 itself determines output order and labels.
const kinds = new Set(["github", "cursor-origin", "gitlab", "gitcafe", "forgejo", "bitbucket", "azure-devops"]);
const bad = (): never => { throw new ForgeError("bad_request"); };
const cleanString = (value: unknown): value is string => typeof value === "string" && value.length > 0 &&
  value === value.trim() && Buffer.byteLength(value, "utf8") <= 512 && !/\p{Cc}/u.test(value);
const destination = (value: unknown): value is string => {
  if (!cleanString(value) || value.includes("://") || value.includes("/")) return false;
  try {
    const url = new URL(`https://${value}`);
    return !url.username && !url.password && url.pathname === "/" && !url.search && !url.hash && url.host === value.toLowerCase();
  } catch { return false; }
};

export interface V1Settings {
  readonly sourceControlHosts: Readonly<Record<string, Record<string, unknown>>>;
  readonly trustedHosts: Readonly<Record<string, readonly string[]>>;
  /** The host's credential context folder (its data folder): a GitLab read from exactly this
   * folder names its merge request by URL and is read without a checkout. */
  readonly credentialContext?: string;
}

/** Closed and value-free settings boundary. Credentials can only enter on a request snapshot. */
export function parseV1Settings(seed: unknown): V1Settings {
  if (seed === undefined) return { sourceControlHosts: {}, trustedHosts: {} };
  if (!isObject(seed) || !hasOnlyKeys(seed, ["sourceControlHosts", "trustedHosts", "credentialContext"])) return bad();
  const context = seed.credentialContext;
  if (context !== undefined && (typeof context !== "string" || context.length === 0 || context.length > 4096 ||
      context !== context.trim() || /\p{Cc}/u.test(context) || !isAbsolute(context))) return bad();
  const hostsInput = seed.sourceControlHosts === undefined ? {} : seed.sourceControlHosts;
  const trustedInput = seed.trustedHosts === undefined ? {} : seed.trustedHosts;
  if (!isObject(hostsInput) || !isObject(trustedInput)) return bad();
  const hosts: Array<[string, Record<string, unknown>]> = [];
  for (const [kind, value] of Object.entries(hostsInput)) {
    if (!kinds.has(kind) || !isObject(value)) return bad();
    if (kind === "github") {
      if (!hasOnlyKeys(value, ["hosts"]) || (value.hosts !== undefined && !isObject(value.hosts))) return bad();
      const choices: Array<[string, { account?: string; enabled?: boolean }]> = [];
      for (const [host, choice] of Object.entries(value.hosts ?? {})) {
        if (!destination(host) || !isObject(choice) || !hasOnlyKeys(choice, ["account", "enabled"]) ||
            (choice.account !== undefined && !cleanString(choice.account)) ||
            (choice.enabled !== undefined && typeof choice.enabled !== "boolean")) return bad();
        choices.push([host, { ...(choice.account === undefined ? {} : { account: choice.account }),
          ...(choice.enabled === undefined ? {} : { enabled: choice.enabled }) }]);
      }
      hosts.push([kind, value.hosts === undefined ? {} : { hosts: Object.fromEntries(choices) }]);
    } else if (kind === "bitbucket") {
      if (!hasOnlyKeys(value, ["email"]) || (value.email !== undefined && !cleanString(value.email))) return bad();
      hosts.push([kind, value.email === undefined ? {} : { email: value.email }]);
    } else {
      if (!hasOnlyKeys(value, [])) return bad();
      hosts.push([kind, {}]);
    }
  }
  const trusted: Array<[string, string[]]> = [];
  for (const [kind, value] of Object.entries(trustedInput)) {
    if (!kinds.has(kind) || !Array.isArray(value) || !value.every(destination)) return bad();
    trusted.push([kind, [...value]]);
  }
  return { sourceControlHosts: Object.fromEntries(hosts), trustedHosts: Object.fromEntries(trusted),
    ...(context === undefined ? {} : { credentialContext: context }) };
}

export interface V1Driver extends ForgeDriver { dispose(): Promise<void> }
interface RegistryOverrides {
  readonly runtime: ProviderRuntime;
  readonly factories: Readonly<Record<string, ProviderAdapterFactory>>;
}

/** One shared runtime; each provider is built on demand once per helper generation. */
export function createV1Driver(settings: V1Settings, overrides?: RegistryOverrides): V1Driver {
  type Definitions = typeof import("@goat/source-control-definitions/registry").builtInSourceControlDefinitions.definitions;
  let runtime = overrides?.runtime;
  let initialization: Promise<{ definitions: Definitions; runtime: ProviderRuntime }> | undefined;
  const instances = new Map<string, Promise<ProviderAdapter>>();
  let disposing: Promise<void> | undefined;
  const generation = new AbortController();
  const load: Record<string, () => Promise<ProviderAdapterFactory>> = {
    github: async () => (await import("./github.ts")).makeGitHubAdapter,
    "cursor-origin": async () => (await import("./cursor-origin.ts")).createCursorOriginAdapter,
    gitlab: async () => {
      const { makeGitLabAdapter } = await import("./gitlab.ts");
      const context = settings.credentialContext === undefined ? {} : { credentialContext: settings.credentialContext };
      return (shared, signal) => makeGitLabAdapter(shared, { ...context, ...(signal ? { signal } : {}) });
    },
    gitcafe: async () => (await import("./gitcafe.ts")).createGitCafeAdapter,
    forgejo: async () => (await import("./forgejo.ts")).createForgejoAdapter,
    bitbucket: async () => (await import("./bitbucket.ts")).createBitbucketAdapter,
    "azure-devops": async () => (await import("./azure-devops.ts")).createAzureDevOpsAdapter,
  };
  const initialize = () => {
    if (disposing) throw new ForgeError("unavailable");
    if (initialization) return initialization;
    const pending = (async () => {
      const { builtInSourceControlDefinitions } = await import("@goat/source-control-definitions/registry");
      const definitions = builtInSourceControlDefinitions.definitions;
      if (definitions.length !== kinds.size || definitions.some((definition) => !kinds.has(definition.kind))) throw new ForgeError("unavailable");
      runtime ??= (await import("./runtime.ts")).makeProviderRuntime({
        get: () => ({ sourceControlHosts: settings.sourceControlHosts }) as ServerSettings,
        trustedHosts: (kind) => settings.trustedHosts[kind] ?? [],
      });
      return { definitions, runtime };
    })();
    initialization = pending;
    void pending.catch(() => { if (initialization === pending) initialization = undefined; });
    return pending;
  };
  const instance = (kind: string): Promise<ProviderAdapter> => {
    if (disposing) throw new ForgeError("unavailable");
    const existing = instances.get(kind);
    if (existing) return existing;
    const pending = (async () => {
      const shared = await initialize();
      const loader = Object.entries(load).find(([name]) => name === kind)?.[1];
      const factory = overrides ? overrides.factories[kind] : loader ? await loader() : undefined;
      if (!factory) throw new ForgeError("unavailable");
      const adapter = await factory(shared.runtime, generation.signal);
      if (adapter?.kind !== kind) throw new ForgeError("unavailable");
      return adapter;
    })();
    instances.set(kind, pending);
    // A transient construction failure must not poison subsequent requests.
    void pending.catch(() => { if (instances.get(kind) === pending) instances.delete(kind); });
    return pending;
  };
  // Construction belongs to the generation, not the request that happened to start it.
  // Detach each cancelled waiter without aborting other callers or retaining a listener.
  const wait = <T>(promise: Promise<T>, signal: AbortSignal): Promise<T> => {
    if (signal.aborted) return Promise.reject(new ForgeError("cancelled"));
    return new Promise<T>((resolve, reject) => {
      const abort = () => { signal.removeEventListener("abort", abort); reject(new ForgeError("cancelled")); };
      signal.addEventListener("abort", abort, { once: true });
      promise.then((value) => { signal.removeEventListener("abort", abort); resolve(value); },
        (error) => { signal.removeEventListener("abort", abort); reject(error); });
      if (signal.aborted) abort();
    });
  };
  const select = async (provider: string | undefined, signal: AbortSignal) => {
    if (signal.aborted) throw new ForgeError("cancelled");
    if (provider === undefined || !kinds.has(provider)) throw new ForgeError("unavailable");
    try { return await wait(instance(provider), signal); }
    catch (error) {
      if (signal.aborted || (error instanceof ForgeError && error.code === "cancelled")) throw new ForgeError("cancelled");
      throw new ForgeError("unavailable");
    }
  };
  const unavailable = (kind: string, label: string): ForgeProviderStatus => ({
    kind, label, status: "missing", version: null, installHint: "Provider unavailable.",
    detail: "Provider unavailable.", auth: { status: "unknown", account: null, host: null, detail: null },
  });
  return {
    async writePullRequest(method, key, input, signal, context) {
      if (!context.credential) throw new ForgeError("unauthenticated");
      const adapter = await select(context.credential.provider, signal);
      if (!adapter.writePullRequest) throw new ForgeError("unavailable");
      return adapter.writePullRequest(method, key, input, context.credential, signal);
    },
    async pauseUpdates(credential, signal) {
      if (signal.aborted) throw new ForgeError("cancelled");
      const pending = instances.get(credential.provider);
      if (!pending) return [];
      let adapter: ProviderAdapter;
      try { adapter = await wait(pending, signal); }
      catch (error) { if (signal.aborted) throw new ForgeError("cancelled"); return []; }
      return adapter.pauseUpdates ? adapter.pauseUpdates(credential, signal) : [];
    },
    async refusalReport(credential, signal) {
      if (signal.aborted) throw new ForgeError("cancelled");
      const pending = instances.get(credential.provider);
      if (!pending) return [];
      let adapter: ProviderAdapter;
      try { adapter = await wait(pending, signal); } catch { if (signal.aborted) throw new ForgeError("cancelled"); return []; }
      return adapter.refusalReport ? adapter.refusalReport(credential, signal) : [];
    },
    async quotaReport(credential, signal) {
      if (signal.aborted) throw new ForgeError("cancelled");
      const pending = instances.get(credential.provider);
      if (!pending) return [];
      let adapter: ProviderAdapter;
      try { adapter = await wait(pending, signal); }
      catch { if (signal.aborted) throw new ForgeError("cancelled"); return []; }
      return adapter.quotaReport ? adapter.quotaReport(credential, signal) : [];
    },
    async spendReport(credential, signal) {
      if (signal.aborted) throw new ForgeError("cancelled");
      const pending = instances.get(credential.provider);
      // A provider this helper generation never built has spent nothing.
      if (!pending) return { windows: [] };
      let adapter: ProviderAdapter;
      try { adapter = await wait(pending, signal); }
      catch { if (signal.aborted) throw new ForgeError("cancelled"); return { windows: [] }; }
      if (!adapter.spendReport) throw new ForgeError("unavailable");
      return adapter.spendReport(credential, signal);
    },
    async restorePauses(credential, pauses, signal) {
      if (!pauses.length) return;
      const adapter = await select(credential.provider, signal);
      if (!adapter.restorePauses) throw new ForgeError("bad_request");
      await adapter.restorePauses(credential, pauses, signal);
    },
    async resolveGitLabCliCredential(input, signal) {
      const adapter = await select("gitlab", signal) as ProviderAdapter & {
        resolveGitLabCliCredential?: NonNullable<ForgeDriver["resolveGitLabCliCredential"]>;
      };
      if (signal.aborted) throw new ForgeError("cancelled");
      if (!adapter.resolveGitLabCliCredential) throw new ForgeError("unavailable");
      try { return await adapter.resolveGitLabCliCredential(input, signal); }
      catch (error) { if (signal.aborted) throw new ForgeError("cancelled"); throw error; }
    },
    async getIssue(key, signal, context) {
      if (!context.credential || context.credential.provider !== "github") throw new ForgeError("unavailable");
      const adapter = await select(context.credential.provider, signal);
      if (!adapter.getIssue) throw new ForgeError("unavailable");
      return adapter.getIssue(key, context.credential, signal);
    },
    async getIssueComments(key, signal, context) {
      if (!context.credential || context.credential.provider !== "github") throw new ForgeError("unavailable");
      const adapter = await select(context.credential.provider, signal);
      if (!adapter.getIssueComments) throw new ForgeError("unavailable");
      return adapter.getIssueComments(key, context.credential, signal);
    },
    async searchIssues(key, signal, context) {
      if (!context.credential || context.credential.provider !== "github") throw new ForgeError("unavailable");
      const adapter = await select(context.credential.provider, signal);
      if (!adapter.searchIssues) throw new ForgeError("unavailable");
      return adapter.searchIssues(key, context.credential, signal);
    },
    async getPullRequest(key, signal, context) {
      const credential = context.credential;
      const adapter = await select(credential?.provider, signal);
      if (signal.aborted) throw new ForgeError("cancelled");
      if (!credential) throw new ForgeError("unavailable");
      return adapter.getPullRequest(key, credential, signal);
    },
    async listPullRequests(key, signal, context) {
      if (!context.credential) throw new ForgeError("unauthenticated");
      if ((key.involvement === "assigned" || key.involvement === "mentions") && context.credential.provider !== "github") throw new ForgeError("unavailable");
      const adapter = await select(context.credential.provider, signal);
      if (!adapter.listPullRequests) throw new ForgeError("unavailable");
      return adapter.listPullRequests(key, context.credential, signal);
    },
    async searchPullRequests(key, signal, context) {
      if (!context.credential) throw new ForgeError("unauthenticated");
      const adapter = await select(context.credential.provider, signal);
      if (!adapter.searchPullRequests) throw new ForgeError("unavailable");
      return adapter.searchPullRequests(key, context.credential, signal);
    },
    async getPullRequestDetail(key, signal, context) {
      const credential = context.credential;
      const adapter = await select(credential?.provider, signal);
      if (signal.aborted) throw new ForgeError("cancelled");
      if (!credential) throw new ForgeError("unavailable");
      return adapter.getPullRequestDetail(key, credential, signal);
    },
    async getPullRequestActivity(key, signal, context) {
      const credential = context.credential;
      const adapter = await select(credential?.provider, signal);
      if (signal.aborted) throw new ForgeError("cancelled");
      if (!adapter.getPullRequestActivity) throw new ForgeError("unavailable");
      if (!credential) throw new ForgeError("unavailable");
      return adapter.getPullRequestActivity(key, credential, signal);
    },
    async getRepositoryParent(key, signal, context) {
      const credential = context.credential;
      if (!credential) throw new ForgeError("unauthenticated");
      const adapter = await select(credential.provider, signal);
      if (!adapter.getRepositoryParent) throw new ForgeError("unavailable");
      return adapter.getRepositoryParent(key, credential, signal);
    },
    async getCheckoutInfo(key, signal, context) {
      const credential = context.credential;
      if (!credential) throw new ForgeError("unauthenticated");
      const adapter = await select(credential.provider, signal);
      if (!adapter.getCheckoutInfo) throw new ForgeError("unavailable");
      return adapter.getCheckoutInfo(key, credential, signal);
    },
    async getPullRequestDeployments(key, signal, context) {
      const credential = context.credential;
      if (!credential) throw new ForgeError("unauthenticated");
      const adapter = await select(credential.provider, signal);
      if (!adapter.getPullRequestDeployments) throw new ForgeError("unavailable");
      return adapter.getPullRequestDeployments(key, credential, signal);
    },
    async getPullRequestWorkflowRuns(key, signal, context) {
      const credential = context.credential;
      if (!credential) throw new ForgeError("unauthenticated");
      const adapter = await select(credential.provider, signal);
      if (!adapter.getPullRequestWorkflowRuns) throw new ForgeError("unavailable");
      return adapter.getPullRequestWorkflowRuns(key, credential, signal);
    },
    async getPullRequestCheckLog(key, signal, context) {
      const credential = context.credential;
      if (!credential) throw new ForgeError("unauthenticated");
      const adapter = await select(credential.provider, signal);
      if (!adapter.getPullRequestCheckLog) throw new ForgeError("unavailable");
      return adapter.getPullRequestCheckLog(key, credential, signal);
    },
    async getPullRequestViewedFiles(key, signal, context) {
      const credential = context.credential;
      if (!credential) throw new ForgeError("unauthenticated");
      const adapter = await select(credential.provider, signal);
      if (!adapter.getPullRequestViewedFiles) throw new ForgeError("unavailable");
      return adapter.getPullRequestViewedFiles(key, credential, signal);
    },
    async getPullRequestTimeline(key, signal, context) {
      const credential = context.credential;
      if (!credential) throw new ForgeError("unauthenticated");
      const adapter = await select(credential.provider, signal);
      if (!adapter.getPullRequestTimeline) throw new ForgeError("unavailable");
      return adapter.getPullRequestTimeline(key, credential, signal);
    },
    async getPullRequestDiff(key, signal, context) {
      const credential = context.credential;
      if (!credential) throw new ForgeError("unauthenticated");
      const adapter = await select(credential.provider, signal);
      if (!adapter.getPullRequestDiff) throw new ForgeError("unavailable");
      return adapter.getPullRequestDiff(key, credential, signal);
    },
    async getPullRequestDiffFileContents(key, signal, context) {
      const credential = context.credential;
      if (!credential) throw new ForgeError("unauthenticated");
      const adapter = await select(credential.provider, signal);
      if (!adapter.getPullRequestDiffFileContents) throw new ForgeError("unavailable");
      return adapter.getPullRequestDiffFileContents(key, credential, signal);
    },
    async getProviderStatus(request, signal) {
      if (signal.aborted) throw new ForgeError("cancelled");
      const { definitions } = await wait(initialize(), signal);
      return Promise.all(definitions.map(async (definition) => {
        const kind = String(definition.kind);
        try {
          const adapter = await select(kind, signal);
          const status = await adapter.status({ ...(request.cwd === undefined ? {} : { cwd: request.cwd }),
            ...(request.credential?.provider === kind ? { credential: request.credential } : {}) }, signal);
          if (signal.aborted) throw new ForgeError("cancelled");
          if (status.kind === kind) return status;
        } catch (error) {
          if (signal.aborted || (error instanceof ForgeError && error.code === "cancelled")) throw new ForgeError("cancelled");
          if (error instanceof ForgeError && error.code === "rate_limited") throw error;
        }
        return unavailable(kind, definition.label);
      }));
    },
    dispose() {
      return disposing ??= (async () => {
        generation.abort();
        try { await Promise.allSettled([...instances.values(), ...(initialization ? [initialization] : [])]); }
        finally { if (runtime) await runtime.dispose(); }
      })();
    },
  };
}
