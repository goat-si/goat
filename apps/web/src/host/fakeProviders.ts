// Fake host provider world for verification scenes and the browser prototype only (marked Demo in the UI). It serves
// the approved provider frames (docs/part2/provider-wire.md) from a fixed list: the states of Paper board 1PBB-2
// (drawn from v1 916b5ccc code), v1's default model ids per driver (packages/contracts/src/model.ts:126-160) and the
// ACP registry agents of board 1QAN-2 (live registry index, 2026-11-28). It never runs or signs in to a real provider:
// install and sign-in flows step through v1's phases on a timer, and a demo sign-in completes only when a test or the
// scene calls completeAuth.
// Capabilities are not shown by the provider screens; the demo entries carry lane C's capabilities fixture
// (packages/contracts-rs/test/fixtures.gen.ts, kept in sync by lane C's drift test) so they are whole
// ServerProviderEntry values. Real capabilities always come from the host, per driver.
import { provider_capabilities__example as CAPABILITIES } from "@goat2/contracts-rs/test-fixtures";
import type { ProviderCapabilities } from "@goat2/contracts-rs";
import type {
  AcpRegistrySearchAgent, ProviderAuthState, ProviderCommandBody, ProviderCommandValue, ProviderInstallState,
  ProviderProbeResult, ServerProviderEntry, ServerProviderModel,
} from "../providers/wire.ts";

export type ProviderCommandOutcome =
  | { ok: true; value: ProviderCommandValue }
  | { ok: false; error: { code: "not_found" | "invalid_request" | "failed_precondition" | "unavailable" | "conflict"; reason: string; message: string; retryable: false } };

const model = (slug: string, name: string, isDefault = false): ServerProviderModel =>
  ({ slug, name, isCustom: false, ...(isDefault ? { isDefault: true } : {}), capabilities: null });

/** Codex models offer reasoning effort and service tier (v1 codex option descriptors; goat2-engine-codex probe.rs): Standard
 * and Fast, plus Ultrafast where the catalog lists it (GPT-6.1 Sol here). */
const codexModel = (slug: string, name: string, isDefault = false, ultrafast = false): ServerProviderModel => ({
  ...model(slug, name, isDefault),
  capabilities: { optionDescriptors: [{ type: "select", id: "reasoningEffort", label: "Reasoning", currentValue: "high",
    options: [{ id: "low", label: "Low" }, { id: "medium", label: "Medium" }, { id: "high", label: "High", isDefault: true }] },
    { type: "select", id: "serviceTier", label: "Service Tier", currentValue: "default",
      options: [{ id: "default", label: "Standard", isDefault: true }, { id: "fast", label: "Fast" },
        ...(ultrafast ? [{ id: "ultrafast", label: "Ultrafast", description: "Even faster, more expensive" }] : [])] }] },
});

/** A Cursor model with a Fast switch and no reasoning steps (native Cursor catalog maps Cursor's "fast" to
 * fastMode); Cursor reports Fast on as its default, which v1 shows as off until chosen (withImplicitFastModeDefault). */
const cursorFastModel = (slug: string, name: string): ServerProviderModel => ({
  ...model(slug, name),
  capabilities: { optionDescriptors: [{ type: "boolean", id: "fastMode", label: "Fast Mode", currentValue: true }] },
});

/** An ACP agent's model with the session Mode select and an agent boolean config option (goat2-engine-acp probe_models.rs):
 * neither is reasoning or speed, so the picker shows them as option rows. */
const acpOptionsModel = (slug: string, name: string): ServerProviderModel => ({
  ...model(slug, name, true),
  capabilities: { optionDescriptors: [{ type: "select", id: "mode", label: "Mode", currentValue: "ask",
    options: [{ id: "ask", label: "Ask", isDefault: true }, { id: "code", label: "Code" }] },
    { type: "boolean", id: "webSearch", label: "Web search", currentValue: false }] },
});

const probe = (at: string, p: Partial<ProviderProbeResult> & Pick<ProviderProbeResult, "installed" | "status">): ProviderProbeResult =>
  ({ version: null, auth: { status: "unknown" }, models: [], checkedAt: at, ...p });

const setup = (canAuthenticate: boolean, canInstall: boolean) => ({ canAuthenticate, canInstall });

/** What a registry agent advertises after initialize (v1 ProviderAuthMethod); v1 shows "Discovering sign-in methods…"
 * until an auth state lists methods (ProviderAuthenticationSection.tsx:68-73), so a host sends them idle. */
const agentAuth = (instanceId: string): ProviderAuthState => ({
  instanceId, phase: "idle", flowId: null, authorizationUrl: null, expiresAt: null, message: null,
  methods: [{ id: "agent-login", name: "Sign in with the agent", description: null, type: "agent" }],
});

/** Boards 1PBB-2 / 1QAN-2: every local v1 driver kind (providerDriverMeta.ts) with the state the boards show. Grok and
 * fx are installed but not added (catalog "On this Mac"); Muse is off and not installed (catalog "1-click install"). */
export function demoProviderEntries(at: string): ServerProviderEntry[] {
  const e = (instanceId: string, driver: string, p: ProviderProbeResult, extra: Partial<ServerProviderEntry> = {}): ServerProviderEntry => {
    const supported = driver === "codex";
    return { instanceId, driver, showInteractionModeToggle: supported, planMode: supported ? { supported: true } : { supported: false, reason: "the selected provider does not support Plan mode" }, enabled: true, capabilities: CAPABILITIES as ProviderCapabilities, probe: p, ...extra };
  };
  const codexModels = [codexModel("gpt-6.1-sol", "GPT-6.1 Sol", true, true), codexModel("gpt-6.1-terra", "GPT-6.1 Terra"), codexModel("gpt-6-luna", "GPT-6 Luna"), codexModel("gpt-6-astra", "GPT-6 Astra")];
  return [
    e("codex", "codex", probe(at, { installed: true, version: "0.167.0", cli: "present", status: "ready", binaryPath: "/Users/you/.local/bin/codex",
      auth: { status: "authenticated", type: "chatgpt", label: "ChatGPT Pro", email: "you@example.com", canLogout: true },
      models: codexModels }),
      { displayName: "Personal", setup: setup(true, true), environment: ["HTTPS_PROXY", "OPENAI_ORG_ID"] }),
    e("codex-2", "codex", probe(at, { installed: true, version: "0.167.0", cli: "present", status: "ready", binaryPath: "/Users/you/.local/bin/codex",
      auth: { status: "authenticated", type: "chatgpt", label: "ChatGPT Team", email: "you@example.com", canLogout: true },
      models: codexModels }),
      { displayName: "Work", setup: setup(true, true) }),
    e("claudeAgent", "claudeAgent", probe(at, { installed: true, version: "2.1.332", cli: "present", status: "warning",
      auth: { status: "unauthenticated" }, message: "Not signed in",
      models: [model("claude-opus-5-5", "Claude Opus 5.5", true), model("claude-sonnet-5-5", "Claude Sonnet 5.5"), model("claude-haiku-5-5", "Claude Haiku 5.5")] }),
      { setup: setup(true, true) }),
    e("grok", "grok", probe(at, { installed: true, version: "0.9.1", cli: "present", status: "ready", auth: { status: "authenticated", label: "SuperGrok" },
      models: [model("grok-code", "Grok Code", true)] }), { enabled: false, setup: setup(true, true) }),
    e("fx", "fx", probe(at, { installed: true, version: "1.2.0", cli: "present", status: "ready", auth: { status: "unknown" },
      models: [model("default", "fx default", true)] }), { enabled: false, setup: setup(false, true) }),
    e("antigravity", "antigravity", probe(at, { installed: true, version: "1.4.2", cli: "present", status: "warning",
      auth: { status: "unauthenticated", action: { elicitationId: "agy-signin-1", url: "https://accounts.google.com/o/oauth2/v2/auth?client_id=antigravity-demo", message: "Sign in with Google to see Antigravity limits." } },
      message: "Sign in with Google to see Antigravity limits.", models: [model("antigravity-default", "Antigravity default", true)] }),
      { setup: setup(true, true) }),
    e("opencode", "opencode", probe(at, { installed: true, version: "1.19.4", cli: "present", status: "ready", auth: { status: "authenticated", label: "3 providers" },
      models: [model("openai/gpt-5", "GPT-5 (OpenAI)", true), model("opencode/big-pickle", "Big Pickle")] }), { setup: setup(true, true) }),
    e("cursor", "cursor", probe(at, { installed: true, version: null, status: "ready", auth: { status: "authenticated", label: "Cursor account", email: "you@example.com" },
      models: [model("auto", "Auto", true), cursorFastModel("composer-2", "Composer 2")] }), { setup: setup(true, false) }),
    e("muse", "muse", probe(at, { installed: false, cli: "missing", status: "error", message: "Muse is not installed" }), { enabled: false, setup: setup(true, true) }),
    e("pi", "pi", probe(at, { installed: true, version: "0.42.0", cli: "present", status: "ready", auth: { status: "authenticated" },
      models: [model("default", "Pi settings model", true)] }), { setup: setup(false, true) }),
    e("omo", "omo", probe(at, { installed: true, version: "0.42.0", cli: "present", status: "error", auth: { status: "unknown" },
      message: "Runtime target missing. Reinstall to repair." }), { setup: setup(false, true) }),
    e("acp-kimi-code", "acpRegistry", probe(at, { installed: true, version: "2.8.1", status: "ready", auth: { status: "authenticated" },
      models: [acpOptionsModel("default", "Kimi default")] }), { displayName: "Kimi Code", acpAgentId: "kimi-code", setup: setup(true, true), authFlow: agentAuth("acp-kimi-code") }),
    e("acp-kilo", "acpRegistry", probe(at, { installed: true, version: "7.8.31", status: "warning", auth: { status: "authenticated" },
      models: [model("default", "Kilo default", true)], message: "Updating to 7.8.32" }),
      { displayName: "Kilo", acpAgentId: "kilo", setup: setup(true, true), authFlow: agentAuth("acp-kilo"),
        install: { driver: "acpRegistry", operationId: "install-kilo", phase: "downloading", downloadedBytes: 31_000_000, totalBytes: 50_000_000, version: "7.8.32", installedVersion: "7.8.31", canRemove: false, message: null } }),
  ];
}


/** Board 2LEV-2 (first run): nothing added yet; Codex, Claude and Cursor are on this Mac, the rest is not installed. */
export function firstRunProviderEntries(at: string): ServerProviderEntry[] {
  const found = new Set(["codex", "claudeAgent", "cursor"]);
  return demoProviderEntries(at).filter((e) => e.driver !== "acpRegistry" && e.instanceId === e.driver).map((e) => {
    const { displayName: _name, install: _install, ...rest } = e;
    return found.has(e.driver) ? { ...rest, enabled: false }
      : { ...rest, enabled: false, probe: { ...rest.probe, installed: false, cli: "missing" as const, status: "error" as const, version: null, auth: { status: "unknown" as const }, models: [] } };
  });
}

/**
 * Issue 4258 (scene "new-machine"): a newly joined machine as its host lists it. Codex is ready; Claude is installed but
 * signed out; the person switched Cursor on though it is not installed and OpenCode off. GOAT switched the other
 * built-ins off because they are not installed there (status "disabled", installed: false, cli: "missing").
 */
export function newMachineProviderEntries(at: string): ServerProviderEntry[] {
  const missing = (p: ProviderProbeResult): ProviderProbeResult => ({ ...p, installed: false, cli: "missing", status: "error", version: null,
    auth: { status: "unknown" }, models: [], message: "The CLI was not found on PATH." });
  return demoProviderEntries(at).filter((e) => e.driver !== "acpRegistry" && e.instanceId === e.driver).map((e) => {
    const { displayName: _name, install: _install, ...rest } = e;
    if (e.driver === "codex" || e.driver === "claudeAgent") return { ...rest, enabled: true };
    if (e.driver === "cursor") return { ...rest, enabled: true, setup: setup(false, false), probe: missing(rest.probe) };
    if (e.driver === "opencode") return { ...rest, enabled: false, probe: { ...rest.probe, status: "disabled", auth: { status: "unknown" }, models: [], message: "Turned off in settings." } };
    return { ...rest, enabled: false, probe: { ...missing(rest.probe), status: "disabled" } };
  });
}

const agent = (id: string, name: string, version: string, description: string, distribution: "binary" | "npx" | "uvx"): AcpRegistrySearchAgent =>
  ({ id, name, version, description, authors: [], license: null, website: null, repository: null,
    icon: `https://cdn.agentclientprotocol.com/registry/v1/latest/${id}.svg`, distribution, integrity: "registry" });

/** Board 1QAN-2 rows; ids, versions and distributions as in the live index (cdn.agentclientprotocol.com/registry/v1/latest/registry.json, 2026-11-29). */
export const DEMO_REGISTRY: AcpRegistrySearchAgent[] = [
  agent("kimi-code", "Kimi Code", "2.8.1", "Moonshot AI's next-gen coding agent", "npx"),
  agent("kilo", "Kilo", "7.8.32", "The open source coding agent", "binary"),
  agent("kiro", "Kiro CLI", "3.6.2", "The Kiro coding agent", "binary"),
  agent("qwen-code", "Qwen Code", "0.28.7", "Alibaba's Qwen coding assistant", "npx"),
];

export interface FakeProvidersOptions { now?: () => string; stepMs?: number }

export class FakeProviders {
  readonly entries: ServerProviderEntry[];
  readonly registry: AcpRegistrySearchAgent[];
  private listeners = new Set<(list: ServerProviderEntry[]) => void>();
  private readonly now: () => string;
  private readonly stepMs: number;
  private seq = 0;
  /** What a switched-off instance reported before; the host checks it again when it is switched on. */
  private readonly beforeOff = new Map<string, ProviderProbeResult>();

  constructor(entries: ServerProviderEntry[], registry: AcpRegistrySearchAgent[] = DEMO_REGISTRY, opts: FakeProvidersOptions = {}) {
    this.entries = entries;
    this.registry = registry;
    this.now = opts.now ?? (() => new Date().toISOString());
    this.stepMs = opts.stepMs ?? 400;
  }

  /** The fake host forwards each providers subscription here. */
  onList(cb: (list: ServerProviderEntry[]) => void): () => void {
    this.listeners.add(cb);
    cb(this.list());
    return () => { this.listeners.delete(cb); };
  }
  /** As the host does: a signed-in account of a provider with several is called what its sign-in says it is. */
  list() {
    const nameOf = (e: ServerProviderEntry) => {
      const auth = e.probe.auth;
      if (e.driver === "acpRegistry" || auth.status !== "authenticated" || this.entries.filter((x) => x.driver === e.driver).length < 2) return undefined;
      const email = auth.email;
      const at = email?.indexOf("@") ?? -1;
      return email && at > 0 ? `${email[0]}•••${email.slice(at)}` : auth.label;
    };
    return this.entries.map((e) => {
      const { accountName: _name, ...rest } = e;
      const name = nameOf(e);
      if (!name) return rest;
      const duplicate = this.entries.some((other) => other.instanceId !== e.instanceId && other.driver === e.driver && nameOf(other) === name);
      return { ...rest, accountName: duplicate ? `${name} (${e.instanceId})` : name };
    });
  }
  private changed() { const l = this.list(); for (const cb of this.listeners) cb(l); }
  private entry(instanceId: string) { return this.entries.find((e) => e.instanceId === instanceId); }
  private replace(next: ServerProviderEntry) {
    const i = this.entries.findIndex((e) => e.instanceId === next.instanceId);
    if (i >= 0) this.entries[i] = next; else this.entries.push(next);
    this.changed();
  }
  private missing(instanceId: string): ProviderCommandOutcome {
    return { ok: false, error: { code: "not_found", reason: "provider_not_found", message: `No provider instance ${instanceId}.`, retryable: false } };
  }

  /** Tests/E2E: inject a live ProviderWireUsage snapshot onto an instance and notify subscribers. */
  setUsage(instanceId: string, usage: ServerProviderEntry["usage"]) {
    const e = this.entry(instanceId);
    if (!e) throw new Error(`No fake provider ${instanceId}`);
    if (usage === undefined) {
      const { usage: _removed, ...rest } = e;
      this.replace(rest);
    } else {
      this.replace({ ...e, enabled: true, usage });
    }
  }

  /** What the host says about an account's ability to take work; undefined for a plain open one. */
  setHealth(instanceId: string, accountHealth: ServerProviderEntry["accountHealth"]) {
    const e = this.entry(instanceId);
    if (!e) throw new Error(`No fake provider ${instanceId}`);
    const { accountHealth: _before, ...rest } = e;
    this.replace(accountHealth ? { ...rest, accountHealth } : rest);
  }

  rename(instanceId: string, name: string) {
    const e = this.entry(instanceId);
    if (!e) return;
    const { displayName: _before, ...rest } = e;
    this.replace(name ? { ...rest, displayName: name } : rest);
  }

  /** The host's answer to a sign-in on an account another entry already uses: refused, and signed out again. */
  refuseSignIn(instanceId: string, siblingId: string) {
    const e = this.entry(instanceId);
    const alias = this.entry(siblingId)?.displayName;
    if (!e) return;
    this.replace({ ...e, authFlow: { instanceId, phase: "failed", flowId: e.authFlow?.flowId ?? null, authorizationUrl: null, expiresAt: null,
      message: `This account is already signed in as ${alias ?? siblingId}. This entry was signed out again.`,
      failure: { reason: "duplicate_account", instanceId: siblingId, ...(alias ? { alias } : {}) } } });
  }

  /** Answers a provider command, or null when the frame is not one. */
  run(body: { type: string } & Record<string, unknown>): ProviderCommandOutcome | null {
    const f = body as ProviderCommandBody;
    switch (f.type) {
      case "refresh_providers": {
        const at = this.now();
        for (const e of this.entries) if (!f.instanceId || e.instanceId === f.instanceId) e.probe = { ...e.probe, checkedAt: at };
        this.changed();
        return { ok: true, value: {} };
      }
      case "provider_install_start": {
        const e = this.entry(f.instanceId);
        if (!e) return this.missing(f.instanceId);
        if (e.setup && !e.setup.canInstall) return { ok: false, error: { code: "failed_precondition", reason: "install_unsupported", message: "This provider cannot be installed from GOAT.", retryable: false } };
        const operationId = `install-${++this.seq}`;
        const state: ProviderInstallState = { driver: e.driver, operationId, phase: "downloading", downloadedBytes: 0, totalBytes: 40_000_000, version: e.probe.version ?? "1.0.0", installedVersion: e.probe.installed ? e.probe.version : null, canRemove: false, message: null };
        this.replace({ ...e, install: state });
        this.stepInstall(e.instanceId, operationId, 0);
        return { ok: true, value: { installState: state } };
      }
      case "provider_install_cancel": {
        const e = this.entry(f.instanceId);
        if (!e) return this.missing(f.instanceId);
        const state: ProviderInstallState = { ...(e.install ?? idleInstallFor(e.driver)), phase: "cancelled", message: "Install cancelled." };
        this.replace({ ...e, install: state });
        return { ok: true, value: { installState: state } };
      }
      // As the real host (providers/lifecycle.rs): an update is the installer of an installed CLI.
      case "update_provider": {
        const e = this.entry(f.instanceId);
        if (!e) return this.missing(f.instanceId);
        if (e.setup && !e.setup.canInstall) return { ok: false, error: { code: "unavailable", reason: "not_available", message: "This provider does not support one-click updates.", retryable: false } };
        if (!e.probe.installed) return { ok: false, error: { code: "invalid_request", reason: "invalid_request", message: "This provider is not installed on this machine. Install it first.", retryable: false } };
        return this.run({ type: "provider_install_start", instanceId: f.instanceId });
      }
      // Only a CLI the host installed itself (install.canRemove) is removed.
      case "provider_install_remove": {
        const e = this.entry(f.instanceId);
        if (!e) return this.missing(f.instanceId);
        if (e.install?.canRemove !== true) return { ok: false, error: { code: "invalid_request", reason: "invalid_request", message: "GOAT did not install this CLI, so it does not remove it. Remove it the way it was installed.", retryable: false } };
        const state: ProviderInstallState = { ...idleInstallFor(e.driver), message: "Removed from this machine." };
        const { message: _old, ...probeRest } = e.probe;
        this.replace({ ...e, install: state, probe: { ...probeRest, installed: false, version: null, status: "error", message: "Not installed" } });
        return { ok: true, value: { installState: state } };
      }
      // The pasted address finishes a waiting browser sign-in of the running flow (verifying, then signed in).
      case "provider_auth_complete": {
        const e = this.entry(f.instanceId);
        if (!e) return this.missing(f.instanceId);
        const flow = e.authFlow;
        if (!flow || flow.flowId !== f.flowId || flow.phase !== "waiting") return { ok: false, error: { code: "not_found", reason: "provider_not_found", message: `No running sign-in flow ${f.flowId} for provider instance ${f.instanceId}.`, retryable: false } };
        const state: ProviderAuthState = { instanceId: e.instanceId, phase: "verifying", flowId: f.flowId, authorizationUrl: null, expiresAt: null, message: "Checking provider sign-in." };
        this.replace({ ...e, authFlow: state });
        setTimeout(() => this.completeAuth(e.instanceId), this.stepMs);
        return { ok: true, value: { authState: state } };
      }
      // The host keeps a binary another instance still uses.
      case "uninstall_acp_registry_managed_binary": {
        const removed = !this.entries.some((x) => x.driver === "acpRegistry" && x.acpAgentId === f.agentId);
        return { ok: true, value: { registryUninstall: { agentId: f.agentId, removed } } };
      }
      case "provider_auth_start": {
        const e = this.entry(f.instanceId);
        if (!e) return this.missing(f.instanceId);
        const methods = [
          { id: "browser", name: "Browser", description: null, type: "agent" as const },
          { id: "api-key", name: "API key", description: null, type: "credentials" as const },
          { id: "consent", name: "Browser with consent", description: null, type: "agent" as const },
          { id: "terminal", name: "Terminal", description: null, type: "terminal" as const },
        ];
        const flowId = `auth-${++this.seq}`;
        const interactionId = `interaction-${this.seq}`;
        const base = { instanceId: e.instanceId, phase: "waiting" as const, flowId, expiresAt: null, methods };
        const url = e.probe.auth.action?.url ?? `https://example.com/${e.driver}/sign-in?demo=1`;
        const state: ProviderAuthState =
          f.methodId === "api-key" ? { ...base, authorizationUrl: null, message: null, interaction: { type: "credentials", id: interactionId, fields: [{ name: "apiKey", label: "API key", secret: true }] } }
          : f.methodId === "consent" ? { ...base, authorizationUrl: url, message: null, interaction: { type: "browser", id: interactionId, url, requiresConsent: true } }
          : f.methodId === "terminal" ? { ...base, authorizationUrl: null, message: null, interaction: { type: "terminal", id: interactionId, output: "Paste the code from the browser:" } }
          : { ...base, authorizationUrl: url, message: e.probe.auth.action?.message ?? null, interaction: { type: "browser", id: interactionId, url, requiresConsent: false } };
        this.replace({ ...e, authFlow: state });
        return { ok: true, value: { authState: state } };
      }
      case "provider_auth_cancel": {
        const e = this.entry(f.instanceId);
        if (!e) return this.missing(f.instanceId);
        const state: ProviderAuthState = { instanceId: e.instanceId, phase: "cancelled", flowId: f.flowId, authorizationUrl: null, expiresAt: null, message: null };
        this.replace({ ...e, authFlow: state });
        return { ok: true, value: { authState: state } };
      }
      case "provider_auth_logout": {
        const e = this.entry(f.instanceId);
        if (!e) return this.missing(f.instanceId);
        const state: ProviderAuthState = { instanceId: e.instanceId, phase: "idle", flowId: null, authorizationUrl: null, expiresAt: null, message: null };
        const { authFlow: _drop, ...rest } = e;
        this.replace({ ...rest, probe: { ...e.probe, status: "warning", auth: { status: "unauthenticated" }, message: "Not signed in" } });
        return { ok: true, value: { authState: state } };
      }
      case "accept_acp_registry_url_auth": {
        const e = this.entry(f.instanceId);
        if (!e) return this.missing(f.instanceId);
        const accepted = e.probe.auth.action?.elicitationId === f.elicitationId;
        if (accepted) this.run({ type: "provider_auth_start", instanceId: f.instanceId });
        return { ok: true, value: { accepted } };
      }
      case "search_acp_registry": {
        const q = f.query.trim().toLowerCase();
        const agents = this.registry.filter((a) => !q || [a.id, a.name, a.description].some((s) => s.toLowerCase().includes(q)));
        return { ok: true, value: { registrySearch: { agents: agents.slice(0, f.limit ?? agents.length) } } };
      }
      case "prepare_acp_registry_agent": {
        const a = this.registry.find((x) => x.id === f.agentId);
        if (!a) return { ok: false, error: { code: "not_found", reason: "agent_not_found", message: `${f.agentId} is not in the ACP registry.`, retryable: false } };
        return { ok: true, value: { registryPrepare: { agentId: a.id, version: a.version, distribution: a.distribution, prepared: true } } };
      }
      // The real host (core/commands/providers.rs list_acp_sessions): registry instances only; Kilo plays an agent
      // without sessionCapabilities.list, which the host refuses as not_available instead of an empty list.
      case "list_acp_registry_sessions": {
        const e = this.entry(f.instanceId);
        if (!e) return this.missing(f.instanceId);
        if (e.driver !== "acpRegistry") return { ok: false, error: { code: "invalid_request", reason: "invalid_request", message: "Only ACP Registry agents list their sessions.", retryable: false } };
        if (e.instanceId === "acp-kilo") return { ok: false, error: { code: "unavailable", reason: "not_available", message: "This ACP agent does not list its sessions.", retryable: false } };
        const session = (id: string, title: string | null) => ({ sessionId: id, cwd: "/work", additionalDirectories: [], title, updatedAt: this.now(), importedThreadId: null });
        const page = f.cursor === undefined
          ? { sessions: [session("demo-1", "Fix the build"), session("demo-2", "Review the diff")], nextCursor: "demo-page-2" }
          : f.cursor === "demo-page-2" ? { sessions: [session("demo-3", null)], nextCursor: null } : null;
        if (!page) return { ok: false, error: { code: "invalid_request", reason: "invalid_request", message: "The ACP session list expired. List sessions again.", retryable: false } };
        return { ok: true, value: { acpSessions: { ...page, canLoad: true, canResume: false, canDelete: false } } };
      }
      case "set_provider_instance": {
        if (f.createOnly && this.entries.some((e) => e.instanceId.toLowerCase() === f.instanceId.toLowerCase()))
          return { ok: false, error: { code: "conflict", reason: "instance_exists", message: `Provider instance ${f.instanceId} already exists.`, retryable: false } };
        // The real host's instance-id rule (crates/goat2-host/src/providers/mod.rs valid_instance_id) and its
        // refusal of a new id that differs from an existing one only in letter case.
        if (!/^[A-Za-z][A-Za-z0-9_-]{0,63}$/.test(f.instanceId))
          return { ok: false, error: { code: "invalid_request", reason: "invalid_request", message: `instance id ${f.instanceId} must start with a letter and use only letters, digits, _ or - (at most 64)`, retryable: false } };
        if (!this.entry(f.instanceId) && this.entries.some((e) => e.instanceId.toLowerCase() === f.instanceId.toLowerCase()))
          return { ok: false, error: { code: "invalid_request", reason: "invalid_request", message: `instance id ${f.instanceId} differs only in letter case from an existing instance`, retryable: false } };
        const prev = this.entry(f.instanceId);
        // The real host keeps an instance's driver and, for a registry instance, its agent (providers/mod.rs
        // set_instance, lane E goat2_host_instance_lock): a change is refused and nothing is saved.
        if (prev && prev.driver !== f.driver)
          return { ok: false, error: { code: "invalid_request", reason: "invalid_request", message: `${prev.instanceId} uses driver ${prev.driver}; it cannot change to ${f.driver}`, retryable: false } };
        if (prev && prev.driver === "acpRegistry" && (prev.acpAgentId ?? null) !== (f.acpAgentId ?? null))
          return { ok: false, error: { code: "invalid_request", reason: "invalid_request", message: `${prev.instanceId} already runs agent ${prev.acpAgentId ?? "none"}; it cannot become ${f.acpAgentId ?? "none"}`, retryable: false } };
        const a = f.acpAgentId ? this.registry.find((x) => x.id === f.acpAgentId) : undefined;
        if (f.acpAgentId && !a && !prev) return { ok: false, error: { code: "not_found", reason: "agent_not_found", message: `${f.acpAgentId} is not in the ACP registry.`, retryable: false } };
        const base: ServerProviderEntry = prev ?? {
          instanceId: f.instanceId, driver: f.driver, enabled: f.enabled, capabilities: CAPABILITIES as ProviderCapabilities, setup: setup(true, true),
          planMode: f.driver === "codex" ? { supported: true } : { supported: false, reason: "the selected provider does not support Plan mode" },
          probe: probe(this.now(), { installed: true, version: a?.version ?? null, status: "warning", auth: { status: "unauthenticated" },
            models: [model("default", `${a?.name ?? f.driver} default`, true)], message: "Not signed in" }),
          ...(f.driver === "acpRegistry" ? { authFlow: agentAuth(f.instanceId) } : {}),
        };
        // The rest of the instance is replaced, as lane E's host does (core/commands.rs SetProviderInstance): an
        // omitted name is cleared.
        const { displayName: _name, acpAgentId: _agent, ...rest } = base;
        // As the host (goat2-host-engines providers/instances.rs status_only): an instance that is off reports no sign-in,
        // version or models.
        if (prev?.enabled && !f.enabled) {
          this.beforeOff.set(f.instanceId, prev.probe);
          rest.probe = { checkedAt: this.now(), installed: true, version: null, status: "disabled", auth: { status: "unknown" }, models: [], message: "Turned off in settings." };
        } else if (prev && !prev.enabled && f.enabled) {
          rest.probe = this.beforeOff.get(f.instanceId) ?? rest.probe;
          this.beforeOff.delete(f.instanceId);
        }
        const window = f.config?.autoCompactWindow;
        if (window !== undefined) {
          rest.config = [...(rest.config ?? []).filter((key) => key !== "autoCompactWindow"), ...(window === null ? [] : ["autoCompactWindow"])];
          if (window === null) delete rest.autoCompactWindow;
          else rest.autoCompactWindow = Number(window);
        }
        this.replace({ ...rest, driver: f.driver, enabled: f.enabled, ...(f.displayName ? { displayName: f.displayName } : {}), ...(f.acpAgentId ? { acpAgentId: f.acpAgentId } : {}) });
        return { ok: true, value: {} };
      }
      default:
        return null;
    }
  }

  /** A demo sign-in finishing in the browser: the flow succeeds and the probe reports the account. */
  completeAuth(instanceId: string, email = "you@example.com") {
    const e = this.entry(instanceId);
    if (!e) return;
    const flow = e.authFlow;
    const { message: _signedOutMessage, ...probeRest } = e.probe;
    this.replace({
      ...e,
      authFlow: { instanceId, phase: "succeeded", flowId: flow?.flowId ?? null, authorizationUrl: null, expiresAt: null, message: null },
      probe: { ...probeRest, status: "ready", auth: { status: "authenticated", email, canLogout: true }, checkedAt: this.now() },
    });
  }

  private stepInstall(instanceId: string, operationId: string, step: number) {
    setTimeout(() => {
      const e = this.entry(instanceId);
      if (!e?.install || e.install.operationId !== operationId || e.install.phase === "cancelled") return;
      const total = e.install.totalBytes ?? 1;
      if (step < 2) {
        this.replace({ ...e, install: { ...e.install, downloadedBytes: Math.round(total * (step + 1) / 3) } });
        return this.stepInstall(instanceId, operationId, step + 1);
      }
      if (step === 2) {
        this.replace({ ...e, install: { ...e.install, phase: "verifying", downloadedBytes: total } });
        return this.stepInstall(instanceId, operationId, step + 1);
      }
      const version = e.install.version;
      const signedIn = e.probe.auth.status === "authenticated";
      const { message: _oldMessage, ...probeRest } = e.probe;
      this.replace({
        ...e,
        install: { ...e.install, phase: "succeeded", installedVersion: version },
        probe: { ...probeRest, installed: true, version, cli: "present", checkedAt: this.now(),
          status: signedIn ? "ready" : "warning",
          auth: e.probe.auth.status === "unknown" ? { status: "unauthenticated" } : e.probe.auth,
          ...(signedIn ? {} : { message: "Not signed in" }) },
      });
    }, this.stepMs);
  }
}

function idleInstallFor(driver: string): ProviderInstallState {
  return { driver, operationId: null, phase: "idle", downloadedBytes: 0, totalBytes: null, version: null, installedVersion: null, canRemove: false, message: null };
}
