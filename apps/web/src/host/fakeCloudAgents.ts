// Demo cloud agents (?fake=<scene>&demo=cloud and the tests): cloud_agent and the Git steps of a handoff, answered as goat2-host does.
// seen keeps every frame it answered, so a test can prove what was asked and what never was. Nothing here talks to a provider.
import type { CloudAgentCapabilities, CloudAgentModel, CloudAgentProviderOverview, CloudAgentRepoResult, CloudAgentRequest, CloudAgentSessionState, CloudAgentTimelineEntry, GitStatusFile, GitStatusResult, WorkspaceEntry } from "@goat2/contracts-rs";
import type { FakeCommandFrame } from "./fake-host/types.ts";
import type { CommandError, CommandResult, CommandValue } from "./wire.ts";

type Answer = Omit<CommandResult, "reqId">;
type Frame<T extends FakeCommandFrame["type"]> = Extract<FakeCommandFrame, { type: T }>;

const ok = (value: CommandValue): Answer => ({ type: "command_result", ok: true, value });
const refuse = (reason: string, message: string, code: CommandError["code"] = "failed_precondition"): Answer => ({ type: "command_result", ok: false, error: { code, reason, message, retryable: false } });
const git = (path: string, insertions: number, deletions: number): GitStatusFile => ({ path, insertions, deletions });

const CAN: CloudAgentCapabilities = {
  operatingSystems: [], vmPresets: [], models: [], githubAccess: "provider_app", steer: true, sleep: false, keepAwake: false, spendingLimit: false, resourceSamples: false,
};
const DEVIN: CloudAgentCapabilities = {
  ...CAN, operatingSystems: ["linux", "windows"], sleep: true, keepAwake: true, spendingLimit: true, resourceSamples: true,
  vmPresets: [{ id: "small", label: "Small", cpus: 4, memoryGb: 16, diskGb: 100 }, { id: "gpu", label: "GPU", cpus: 8, memoryGb: 64, diskGb: 400, gpu: "A10G" }],
  models: [{ id: "swe-2", label: "SWE-2", efforts: ["low", "high"] }, { id: "swe-2-fast", label: "SWE-2 Fast", efforts: [] }],
};

const providers = (): CloudAgentProviderOverview[] => [
  { providerId: "devinCloud", available: true, capabilities: DEVIN, selectedInstanceId: "devin-work", accounts: [
    { providerInstanceId: "devin-work", displayName: "Work", state: "ready", health: { status: "open" } },
    { providerInstanceId: "devin-personal", displayName: "Personal", state: "ready", health: { status: "open" } },
    { providerInstanceId: "devin-old", displayName: "Old team", state: "closed", health: { status: "closed", closedReason: "paused", diagnosticReason: "Paused in Settings." } },
  ] },
  { providerId: "grokCloud", available: true, capabilities: { ...CAN, models: [{ id: "grok-build", label: "Grok Build", efforts: [] }] }, accounts: [
    { providerInstanceId: "grok", displayName: "xAI", state: "ready", health: { status: "cooldown", cooldownUntil: "2026-12-24T18:00:00Z" } },
    // Signed in to Grok Build without an API key: it can start and be read, and takes no message or stop.
    { providerInstanceId: "grok-build", displayName: "Grok Build", state: "ready", health: { status: "open" }, capabilities: { ...CAN, operatingSystems: ["linux"], steer: false, send: false, stop: false } },
    { providerInstanceId: "grok-none", displayName: "Signed out", state: "credential_missing" },
  ] },
  { providerId: "codexCloud", available: true, capabilities: CAN, accounts: [] },
  { providerId: "antigravityCloud", available: true, capabilities: { ...CAN, spendingLimit: true }, accounts: [{ providerInstanceId: "antigravity", displayName: "Gemini key", state: "ready", health: { status: "open" } },
    { providerInstanceId: "antigravity-2", displayName: "Google sign-in", state: "credential_missing" }] },
  { providerId: "claudeCloud", available: false, capabilities: { ...CAN, steer: false, stop: false, readStatus: false, timeline: "external_only" }, accounts: [] },
];

function session(id: string, title: string, lifecycle: CloudAgentSessionState["lifecycle"], at: string, more: Partial<CloudAgentSessionState> = {}): CloudAgentSessionState {
  return {
    id, providerId: "devinCloud", providerInstanceId: "devin-work", sessionId: "devin-" + id, lifecycle, title, repository: "github.com/goat-si/goat", branch: "main",
    url: "https://app.devin.ai/sessions/" + id, createdAt: at, updatedAt: at, ...more,
  };
}

const sessions = (): CloudAgentSessionState[] => [
  session("s-run", "Speed up the search index", "running", "2026-12-24T02:40:00Z", { activeRunId: "run-1", spentCents: 120, maxCostCents: 500, resources: { at: "2026-12-24T02:40:00Z", cpuPercent: 64, memoryPercent: 41, diskPercent: 18 } }),
  session("s-wait", "Move billing to the new API", "waiting_input", "2026-12-24T02:20:00Z", { message: "Which currency should old invoices use?" }),
  session("s-limit", "Write load tests", "budget_paused", "2026-12-24T02:00:00Z", { spentCents: 500, maxCostCents: 500 }),
  session("s-pr", "Fix the date picker on Windows", "pr_ready", "2026-12-24T01:30:00Z", { pullRequestUrl: "https://github.com/goat-si/goat/pull/7300" }),
  session("s-sleep", "Clean up old feature flags", "sleeping", "2026-12-23T22:00:00Z", { spentCents: 80 }),
  session("s-grok", "Compare the two parsers", "expired", "2026-12-23T20:00:00Z", { providerId: "grokCloud", providerInstanceId: "grok", url: "https://cursor.com/agents/bc-1" }),
  session("s-grok-build", "Document the import format", "sleeping", "2026-12-23T18:00:00Z", { providerId: "grokCloud", providerInstanceId: "grok-build", url: "https://cursor.com/agents/bc-2", message: "The import format is described in docs/import.md." }),
];

const entry = (id: number, kind: CloudAgentTimelineEntry["kind"], at: string, more: Partial<CloudAgentTimelineEntry> = {}): CloudAgentTimelineEntry => ({ id, kind, at, ...more });
/** What this host kept of each conversation. A provider can tell every step, only its last words, or nothing. */
const timelines = (): Record<string, CloudAgentTimelineEntry[]> => ({
  "s-run": [
    entry(1, "user_message", "2026-12-24T02:10:00Z", { text: "Speed up the search index. Rebuilding it takes 40 seconds on the large workspace." }),
    entry(2, "tool_summary", "2026-12-24T02:14:00Z", { count: 12 }),
    entry(3, "agent_message", "2026-12-24T02:18:00Z", { text: "The rebuild reads every file twice. I changed it to read each file **once** and to keep the tokens:\n\n```ts\nconst tokens = cache.get(file.hash) ?? tokenize(file);\n```\n\nA full rebuild takes 11 seconds now." }),
    entry(4, "user_message", "2026-12-24T02:36:00Z", { text: "Good. Add a benchmark so it stays fast." }),
    entry(5, "tool_summary", "2026-12-24T02:39:00Z", { count: 4 }),
  ],
  "s-wait": [entry(1, "user_message", "2026-12-24T02:05:00Z", { text: "Move billing to the new API." })],
  "s-pr": [
    entry(1, "user_message", "2026-12-24T01:00:00Z", { text: "The date picker is cut off on Windows. Please fix it." }),
    entry(2, "tool_summary", "2026-12-24T01:20:00Z", { count: 21 }),
    entry(3, "agent_message", "2026-12-24T01:29:00Z", { text: "The popup used the height of the screen without the taskbar. It now uses the free height." }),
    entry(4, "pull_request", "2026-12-24T01:30:00Z", { url: "https://github.com/goat-si/goat/pull/7300" }),
  ],
});

export class FakeCloudAgents {
  readonly seen: FakeCommandFrame[] = [];
  providers = providers();
  sessions = sessions();
  timelines = timelines();
  /** What an account answers for the repository. Unlisted: accessible. */
  access: Record<string, Partial<CloudAgentRepoResult>> = {};
  /** The models a provider names for an account when it is asked about it. The next overview shows them, as on the host. */
  named: Record<string, CloudAgentModel[]> = {};
  /** The next frames of a kind that are refused, by frame type or cloud_agent kind. */
  refusals: Record<string, CommandError> = {};
  branch: string | null = "main";
  files: GitStatusFile[] = [];
  /** The files of new folders, by folder. */
  folders: Record<string, WorkspaceEntry[]> = {};
  unpushed = 0;
  upstreamRemote = "origin";
  readonly pushed = new Set<string>(["main"]);
  readonly remoteBranchOf: Record<string, string> = {};
  /** Counts the commits of the folder: its id is the commit's. */
  head = 1;
  /** Answers of this frame type wait for release(). The step itself is done at once, as on a slow connection. */
  hold: string | null = null;
  private readonly waiting: Array<() => void> = [];
  private started = 0;

  /** true: the answer waits. */
  holds(type: string, send: () => void): boolean {
    if (this.hold !== type) return false;
    this.waiting.push(send);
    return true;
  }
  release(): void {
    this.hold = null;
    for (const send of this.waiting.splice(0)) send();
  }
  private sha(): string { return this.head.toString(16).padStart(40, "0"); }

  /** null: not a frame of this scene. */
  answer(frame: FakeCommandFrame): Answer | null {
    switch (frame.type) {
      case "cloud_agent": return this.note(frame, frame.request.kind) ?? this.cloud(frame);
      case "git_status": return this.note(frame, frame.type) ?? ok({ gitStatus: this.status(frame.cwd) });
      case "git_run_action": return this.note(frame, frame.action) ?? this.run(frame);
      case "git_create_branch": return this.note(frame, frame.type) ?? ((this.branch = frame.branch), ok({ gitCreateBranch: { branch: frame.branch, checkedOut: true, commitSha: this.sha() } }));
      case "git_checkout_branch": return this.note(frame, frame.type) ?? ((this.branch = frame.branch), ok({ gitCheckoutBranch: { branch: frame.branch, commitSha: this.sha() } }));
      case "workspace_list_entries": {
        const entries = this.entriesOf(frame.directoryPath);
        return entries ? this.note(frame, frame.type) ?? ok({ workspaceListing: { entries, truncated: false } }) : null;
      }
      default: return null;
    }
  }

  /** What is in a folder: its own list, or what the changed paths say about it. null: not a folder of this scene. */
  entriesOf(folder: string): WorkspaceEntry[] | null {
    const known = this.folders[folder];
    if (known) return known;
    const prefix = folder === "" ? "" : folder + "/";
    const inside = this.files.filter((file) => file.path.startsWith(prefix) && file.path !== prefix);
    if (inside.length === 0) return null;
    const names = [...new Set(inside.map((file) => file.path.slice(prefix.length).split("/")[0] ?? ""))];
    return names.map((name) => ({ path: prefix + name, kind: inside.some((file) => file.path.startsWith(prefix + name + "/")) || this.folders[prefix + name] ? "directory" as const : "file" as const }));
  }

  private filesIn(folder: string): string[] {
    return (this.folders[folder] ?? []).filter((entry) => entry.ignored !== true).flatMap((entry) => (entry.kind === "directory" ? this.filesIn(entry.path) : [entry.path]));
  }

  private note(frame: FakeCommandFrame, kind: string): Answer | null {
    this.seen.push(frame);
    const error = this.refusals[kind];
    if (!error) return null;
    delete this.refusals[kind];
    return { type: "command_result", ok: false, error };
  }

  private status(cwd: string): GitStatusResult {
    const upstream = this.branch !== null && this.pushed.has(this.branch);
    return {
      isRepo: true, hasPrimaryRemote: true, isDefaultRef: this.branch === "main", refName: this.branch, hasUpstream: upstream, ...(upstream ? { upstreamRef: this.upstreamRemote + "/" + this.branch } : {}), aheadCount: this.unpushed, behindCount: 0, aheadOfDefaultCount: this.unpushed,
      hasWorkingTreeChanges: this.files.length > 0, pr: null,
      workingTree: { rootPath: cwd, files: this.files, insertions: this.files.reduce((sum, file) => sum + file.insertions, 0), deletions: this.files.reduce((sum, file) => sum + file.deletions, 0) },
    };
  }

  private run(frame: Frame<"git_run_action">): Answer {
    if (frame.featureBranch && frame.branchName) this.branch = frame.branchName;
    const branch = this.branch ?? "";
    const paths = frame.filePaths ?? [];
    const branchStep = { status: frame.featureBranch ? "created" : "skipped_not_requested", ...(frame.featureBranch ? { name: branch } : {}) };
    const step = (kind: string, commit: { status: string; commitSha?: string }): Answer | null => {
      const refused = this.refusals[kind];
      if (!refused) return null;
      delete this.refusals[kind];
      return { type: "command_result", ok: false, error: { ...refused, details: { completed: { branch: branchStep, commit, push: { status: "skipped_not_requested" }, pr: { status: "skipped_not_requested" } } } } };
    };
    const hook = step("after_branch", { status: "skipped_not_requested" });
    if (hook) return hook;
    if (frame.action === "commit_push") {
      // Git lists what is left of a new folder file by file once a part of it is committed.
      this.files = this.files.flatMap((file) => file.path.endsWith("/") && paths.some((path) => path.startsWith(file.path)) ? this.filesIn(file.path.slice(0, -1)).map((path) => git(path, 0, 0)) : [file])
        .filter((file) => !paths.includes(file.path));
      this.head += 1;
    }
    const commit = frame.action === "push" ? { status: "skipped_not_requested" } : { status: "created", commitSha: this.sha() };
    const failed = step("after_commit", commit);
    if (failed) return failed;
    this.pushed.add(branch);
    this.unpushed = 0;
    return ok({ gitAction: {
      action: frame.action, branch: branchStep,
      commit, push: { status: "pushed", branch, upstreamBranch: this.remoteBranchOf[branch] ?? (this.remoteBranchOf["*"] ?? "origin") + "/" + branch, setUpstream: true }, pr: { status: "skipped_not_requested" },
    } });
  }

  learn(account: string): void {
    const models = this.named[account];
    if (!models) return;
    this.providers = this.providers.map((provider) => ({ ...provider, accounts: provider.accounts.map((entry) =>
      entry.providerInstanceId === account ? { ...entry, capabilities: { ...(entry.capabilities ?? provider.capabilities ?? CAN), models } } : entry) }));
  }

  private cloud(frame: Frame<"cloud_agent">): Answer {
    const request: CloudAgentRequest = frame.request;
    switch (request.kind) {
      case "overview": return ok({ cloudAgent: { kind: "overview", providers: frame.machine ? [] : this.providers } });
      case "invalidatePreflight": return ok({ cloudAgent: { kind: "preflightInvalidated", accounts: 1 } });
      case "sessions": return ok({ cloudAgent: { kind: "sessions", sessions: frame.machine ? [] : this.sessions } });
      case "preflight": {
        const account = request.input.providerInstanceId ?? "";
        this.learn(account);
        const repoResults = request.input.repos.map((repo): CloudAgentRepoResult => {
          if (!repo.remoteUrl) return { access: "scratch_only", visibility: "unknown" };
          const branchKnown = !repo.branch || this.pushed.has(repo.branch);
          return { repository: "github.com/goat-si/goat", ...(repo.branch ? { branch: repo.branch } : {}), access: branchKnown ? "accessible" : "branch_not_on_remote", visibility: "private", ...this.access[account] };
        });
        const reached = repoResults.every((result) => result.access === "accessible");
        const siblings = (this.providers.find((provider) => provider.providerId === request.input.providerId)?.accounts ?? []).filter((entry) => entry.state === "ready" && entry.providerInstanceId !== account && !this.access[entry.providerInstanceId]);
        return ok({ cloudAgent: { kind: "preflight", preflight: {
          providerId: request.input.providerId, providerInstanceId: account, repoVisibility: repoResults[0]?.visibility ?? "unknown", repoResults,
          suggestedAlternatives: reached ? [] : siblings.map((entry) => ({ providerId: request.input.providerId, providerInstanceId: entry.providerInstanceId, coversAll: true, missingRepos: [] })),
          checkedAt: "2026-12-24T02:45:00Z", cached: false,
        } } });
      }
      case "session": {
        const known = this.sessions.find((entry) => entry.id === request.id);
        return known ? ok({ cloudAgent: this.sessionOf(known) }) : refuse("session_not_found", "There is no such cloud session here.", "not_found");
      }
      case "spawn": {
        const { input } = request;
        this.started += 1;
        const next = session("s-new-" + this.started, input.title ?? "", "booting", "2026-12-24T02:50:0" + this.started + "Z", {
          providerId: input.providerId, providerInstanceId: input.providerInstanceId ?? "", activeRunId: "run-new-" + this.started,
          ...(input.repos[0]?.branch ? { branch: input.repos[0].branch } : {}), ...(input.maxCostCents ? { maxCostCents: input.maxCostCents } : {}),
        });
        this.sessions = [next, ...this.sessions];
        this.say(next.id, input.prompt);
        return ok({ cloudAgent: this.sessionOf(next) });
      }
      case "control": return this.control(request.id, request.control);
    }
  }

  private control(id: string, control: Extract<CloudAgentRequest, { kind: "control" }>["control"]): Answer {
    const known = this.sessions.find((entry) => entry.id === id);
    if (!known) return refuse("session_not_found", "There is no such cloud session here.", "not_found");
    if (control.kind === "send" && !control.allowWake && known.lifecycle === "sleeping") return refuse("would_wake", "The session's machine sleeps, and this step does not wake it.");
    const patch: Partial<CloudAgentSessionState> = control.kind === "sleep" ? { lifecycle: "sleeping", keepAwake: false } : control.kind === "stop" ? { lifecycle: "expired" }
      : control.kind === "keepAwake" ? { keepAwake: true } : control.kind === "cancelKeepAwake" ? { keepAwake: false }
      : { lifecycle: "running", activeRunId: "run-" + id, ...(control.kind === "raiseBudgetAndResume" ? { maxCostCents: control.maxCostCents } : {}) };
    const { activeRunId: _over, ...rest } = known;
    const next = { ...rest, ...patch };
    this.sessions = this.sessions.map((entry) => (entry.id === id ? next : entry));
    if (control.kind === "send") this.say(id, control.text);
    return ok({ cloudAgent: this.sessionOf(next) });
  }

  private say(id: string, text: string): void {
    const known = this.timelines[id] ?? [];
    this.timelines[id] = [...known, entry(known.length + 1, "user_message", "2026-12-24T02:50:00Z", { text })];
  }
  private sessionOf(session: CloudAgentSessionState) {
    const timeline = this.timelines[session.id];
    return { kind: "session" as const, session, ...(timeline ? { timeline } : {}) };
  }
}

/** A changed folder with a new folder in it that holds a secret, and an ignored file that never shows. */
export function withLocalWork(scene: FakeCloudAgents): FakeCloudAgents {
  scene.files = [git("apps/web/src/search/index.ts", 48, 12), git("apps/web/src/search/rank.ts", 9, 3), git(".env.local", 2, 0), git("services/api/", 0, 0)];
  scene.folders = {
    "services/api": [{ path: "services/api/server.ts", kind: "file" }, { path: "services/api/.env", kind: "file" }, { path: "services/api/dist", kind: "directory", ignored: true }, { path: "services/api/routes", kind: "directory" }],
    "services/api/routes": [{ path: "services/api/routes/health.ts", kind: "file" }],
  };
  return scene;
}
