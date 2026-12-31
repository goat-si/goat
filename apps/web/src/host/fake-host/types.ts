// FakeHost's shared types and constants (the public ones are re-exported by ../fakeHost.ts).
import type { PullRequestSummary,CommandError,DirectoryBrowse } from "@goat2/contracts-rs";
import type { MachineNewThreadOptions,Project } from "@goat2/contracts-rs";
import type { FakeProviders } from "../fakeProviders.ts";
import { type FakeRepo } from "../fakeRefs.ts";
import { type FleetUpdateCheckResult } from "../fleetUpdateRpc.ts";
import type {
BotProfile,ClientFrame,CommandValue,GlobalSkillEntry,LogLine,ThreadCard,TurnItem
} from "../wire.ts";



export type FakeCommandFrame = Extract<ClientFrame, { reqId: string; clientRequestId: string }>;

export type ArtifactCommandFrame = Extract<FakeCommandFrame, { type: `artifact_${string}` }>;

export function isArtifactFrame(frame: FakeCommandFrame): frame is ArtifactCommandFrame {
  return frame.type.startsWith("artifact_");
}

const VAULT_FRAMES = ["update_secret_metadata", "reveal_secret_field", "vault_totp_code", "hold_composer_secret", "list_vault_audit", "lock_vault", "unlock_vault", "scrub_thread_secret", "create_vault_item", "change_vault_password", "save_vault_login", "check_vault_login"] as const;

export type VaultCommandFrame = Extract<FakeCommandFrame, { type: (typeof VAULT_FRAMES)[number] }>;

type SecretFrame = VaultCommandFrame | Extract<FakeCommandFrame, { type: "provider_auth_respond" | "answer_secret_request" | "answer_secret_envelope" }>;
const SECRET_FRAMES: ReadonlyArray<string> = [...VAULT_FRAMES, "provider_auth_respond", "answer_secret_request", "answer_secret_envelope"];

/** The demo host refuses these before its dedupe cache. */
export function isSecretFrame(frame: FakeCommandFrame): frame is SecretFrame {
  return SECRET_FRAMES.includes(frame.type);
}

export function isClientSettingsFrame(frame: FakeCommandFrame): frame is Extract<FakeCommandFrame, { type: "client_settings_get" | "client_settings_update" }> {
  const type = (frame as { type: string }).type;
  return type === "client_settings_get" || type === "client_settings_update";
}

export type Ev = LogLine extends infer L ? (L extends LogLine ? Omit<L, "v" | "seq" | "at"> : never) : never;

export type StopAgentTarget = Extract<ClientFrame, { type: "stop_agents" }>["targets"][number];

export type StopAgentResult = NonNullable<CommandValue["stopAgents"]>[number];

export interface FakeThread {
  card: ThreadCard;
  lines: LogLine[];
  /** What the engine would read back for an item whose log line omits its output (get_turn_item, P3-R 2b). */
  details?: Record<string, TurnItem>;
  /** Reply-only native subagent activity steps returned by get_turn_item (G25 2C). */
  subagentActivities?: Record<string, import("@goat2/contracts-rs").SubagentActivity>;
  /** Running tool items sent after the replay, as goat2-host resends them (item_started), each with its live output so
   * far and a later chunk (text_append command_output, P3-R live output scene). */
  running?: { item: TurnItem; output: string; later?: string }[];
  /** Native work that runs on after its turn, sent after the replay and until it is stopped (thread_live_work). */
  liveWork?: import("@goat2/contracts-rs").ThreadLiveWork;
  /** Files the thread keeps for its frames (the host's asset service), served by create_asset_url as data: URLs. */
  assets?: Record<string, { mime: string; body: string }>;
}

/** Where the fake host says the keybindings file lives (goat2-host: <dataDir>/keybindings.json). */
export const FAKE_KEYBINDINGS_PATH = "~/.goat2/keybindings.json";

export interface FakeWorld {
  /** Host files outside every workspace (scene "bot-file-links"): absolute path -> UTF-8 text, or null for a binary file. */
  hostFiles?: Readonly<Record<string, string | null>>;
  forgePullRequests?: {
    cwd?: string;
    host: string;
    repository: string;
    items: PullRequestSummary[];
    issues?: import("@goat2/contracts-rs").IssueDetail[];
    details?: Record<number, import("@goat2/contracts-rs").PullRequestDetail>;
    issueComments?: Record<number, import("@goat2/contracts-rs").IssueCommentPage>;
    baseBranches?: Record<number, string[]>;
    labels?: Record<number, ReadonlyArray<import("@goat2/contracts-rs").PullRequestLabelCandidate>>;
    assignees?: Record<number, import("@goat2/contracts-rs").PullRequestAssigneeCandidate[]>;
    milestones?: Record<number, import("@goat2/contracts-rs").PullRequestMilestoneCandidateList>;
    timelines?: Record<number, import("@goat2/contracts-rs").PullRequestActivity>;
    viewedFiles?: Record<number, import("@goat2/contracts-rs").PullRequestViewedFiles>;
    diffs?: Record<number, import("@goat2/contracts-rs").PullRequestDiffResult>;
    authoredNumbers?: ReadonlyArray<number>;
    reviewingNumbers?: ReadonlyArray<number>;
    error?: CommandError;
  };
  epoch: string;
  workspaceRestoreScene?: boolean;
  /** The "worktree-handoff" scene: handoff_worktree moves the thread to a demo worktree (its setup script fails). */
  worktreeHandoffScene?: boolean;
  cleanupPreview?: { requiresConfirmation: boolean };
  bots: BotProfile[];
  /** Legacy remote Bot Home for the file and artifact link scene. */
  botHomeNodeId?: string;
  threads: Record<string, FakeThread>;
  /** Provider scenes (fakeProviders.ts); without it the host serves an empty provider list and refuses provider commands. */
  providers?: FakeProviders;
  /** subscribe_projects (P3-T project scripts, demoWorld.ts withProjectScripts): the projects served, deleted ones kept
   * with deletedAt as goat2-host keeps their rows (the feed lists the others); none when absent. The project commands
   * (C5-15, fakeProjects.ts) change it. */
  projects?: Project[];
  /** subscribe_projects and the project commands refused like goat2-host before lane P5-P's projects module
   * (ws/mod.rs and core/commands.rs not_available). */
  projectsRefused?: string;
  /** list_refs: repository folder (absolute) -> its refs. Any other folder answers isRepo: false, as the real host does
   * for a folder outside a repository. */
  refs?: Record<string, FakeRepo>;
  /** Remote list_refs by peer nodeId -> repository folder (absolute) -> its refs (lane N7). */
  remoteRefs?: Record<string, Record<string, FakeRepo>>;
  /** Remote get_machine_new_thread_options by peer nodeId (lane N7). */
  machineOptions?: Record<string, MachineNewThreadOptions>;
  /** Lane RP: browse_directory with `machine` (that machine's folders by partialPath). */
  machineBrowse?: Record<string, Record<string, DirectoryBrowse>>;
  /** W4-3 global skills directory shown by rescan_global_skills in demo/tests. */
  globalSkillsDir?: string;
  /** W4-3 initial global skills served by rescan_global_skills / remove_global_skill. */
  globalSkills?: GlobalSkillEntry[];
  /** Skills of threads on other machines by nodeId: host_status remoteSkills, and rescan_global_skills with
   * `machine` answers that machine's list (H4). */
  remoteSkills?: Record<string, GlobalSkillEntry[]>;
  /** Projects of other machines by nodeId (#4631 relay): host_status remoteProjects (with remotePanels, which every
   * such host has), and subscribe_projects with `machine` answers that machine's list. A machine not listed answers
   * remote_outdated in goat2-host's words, as its sender gate does for an owner without ui_remote_panels.projects/1. */
  remoteProjects?: Record<string, Project[]>;
}

export interface FakeOptions {
  /** "never": the socket stays connecting (send-first scenes). */
  connect?: "open" | "never";
  /** Delay before frames are delivered, ms. */
  latency?: number;
  /** Delay between demo run steps, ms. */
  runStepMs?: number;
  /** Delay between an idle send's input.accepted (startsRun) and its run.started, ms: the engine start window the real
   * host has (permit + process start). 0 starts in the same tick. */
  startDelayMs?: number;
  now?: () => string;
  fleetUpdates?: FleetUpdateCheckResult;
  /** Opt into Plan interaction mode in focused tests. Off by default as on goat2-host (owner 2026-12-05): Plan is
   * refused, an explicit default is accepted, and a thread saved in plan mode loads as default. */
  planModeEnabled?: boolean;
}

/** goat2-host's refusal while the session's TUI is open (core/actor.rs check_tui_free). */
export const TUI_HOLDS = "This session is open in the terminal. Close it or send from there.";

/** Where the demo machine's CLIs live: goat2-host lists a TUI terminal's program by the absolute path it resolved
 * (terminal/service.rs info: hc's [launcher, --terminal-tui, program] shown as program + display args). */
export const FAKE_TUI_PROGRAMS = { codex: "/opt/homebrew/bin/codex", claudeAgent: "/opt/homebrew/bin/claude" } as const;

/** The frames FakeHost.run answers: every command except those send() answers before the dedupe cache. */
export type RunFrame = Exclude<FakeCommandFrame, { type: "terminal_open" | "measure_storage" | "compact_storage" | "workspace_list_entries" | "workspace_read_file" | "workspace_write_file" | "workspace_asset_url" | "workspace_git_status" | "client_settings_get" | "client_settings_update" | "read_appearance" | "update_appearance" | "codex_hooks" } | ArtifactCommandFrame | VaultCommandFrame>;
