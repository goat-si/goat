// Verification scenes (?fake=<board id>): the UI state each Paper board shows. Fake host only.
import type { UiState } from "./ui-state/uiState.ts";
import { threadKey } from "./host/threadIdentity.ts";

const base: Partial<UiState> = { mode: "bots", botId: "reviewer", sidebarOpen: true, panelOpen: true, panelThreadId: null, pinned: ["main", "ci", "release"], railBots: [] };
const threadDetailsScenes = new Map<string, Partial<UiState>>([
  ["pr-watch", { ...base, mode: "threads", threadId: "t-billing", panelOpen: false }],
  ["worker-graph", { mode: "threads", threadId: "t-atlas", panelOpen: false }],
]);

export function sceneUi(scene: string): Partial<UiState> {
  const details = threadDetailsScenes.get(scene);
  if (details) return { ...details };
  switch (scene) {
    case "2R-1": case "1KL4-1": case "1FKW-0": return base;
    case "FF-1": return { ...base, sidebarOpen: false };
    case "12P-1": case "U8-1": return { ...base, pinned: [] };
    case "25D-0": return { ...base, pinned: [], panelThreadId: "t-review-7712" };
    case "1N65-1": return { ...base, mode: "threads", threadId: "t-billing" };
    case "worktree-restore": case "worktree-handoff": case "1NEM-1": case "1OXX-1": return { ...base, mode: "threads", threadId: "t-billing" };
    // Lane goat2_ts_composer_machine_picker: a fleet of several machines for the new thread's Run on picker.
    case "machine-picker": return { ...base, mode: "threads", threadId: "t-billing" };
    // #6109 (not a board): top sections with running, unread, waiting and failed threads (e2e/sidebar-top-sections-ux.spec.ts).
    case "sidebar-sections": return { ...base, mode: "threads", threadId: "t-billing" };
    // Lane F verification scenes (not boards): v1 plan card and compaction row; an interrupted run.
    case "v1-rows": case "v1-interrupted": return { ...base, mode: "threads", threadId: "t-billing" };
    // P3-R verification scenes (not boards): Explored reads in the billing turn; Settings > General (tool calls in chat).
    case "v1-workflow": case "v1-workflow-finished": case "v1-workflow-interrupted": case "v1-toolcalls": case "v1-minimap": case "v1-inspector": case "v1-live-output": case "v1-html-render": case "v1-html-lost": case "v1-3use-chips": return { ...base, mode: "threads", threadId: "t-billing" };
    // Rich block alignment (not boards): a reply with tables, a chart, a live-html visual and Mermaid in the billing
    // thread and in the Reviewer bot's chat, sidebar and side panels closed so the chat has spare width
    // (e2e/chat-rich-block-alignment.spec.ts).
    case "v1-rich-blocks": return { ...base, mode: "threads", threadId: "t-billing", sidebarOpen: false, panelOpen: false };
    case "v1-rich-blocks-bot": return { ...base, sidebarOpen: false, panelOpen: false };
    // GOAT Artifacts P1-D (not a board): the billing thread with a live visual, artifacts here and on Mac Studio.
    case "artifacts": return { ...base, mode: "threads", threadId: "t-billing", panelOpen: false };
    // goat2_ts_agents_panel_render verification scenes (not boards): subagents panel with app_owned + provider_native rows.
    case "agents-running": case "agents-native": return { ...base, mode: "threads", threadId: "t-coordinator" };
    // #4631 follow-up (not boards): t-copy runs on Studio Mac; its ≡ details show Studio Mac's project scripts, or why not.
    case "remote-project-scripts": case "remote-project-scripts-outdated": return { ...base, mode: "threads", threadId: threadKey("t-copy", { nodeId: "peer-studio" }) };
    case "settings-general": return { ...base, mode: "settings", settingsPath: "/settings/general", settingsSearch: {} };
    // Settings > Channels with the bot-channels fake host (messenger connections and sidecar slots).
    case "settings-channels": return { ...base, mode: "settings", settingsPath: "/settings/channels", settingsSearch: {} };
    // Settings > Storage with the host's folder measurement (measure_storage).
    case "storage-measure": return { ...base, mode: "settings", settingsPath: "/settings/storage", settingsSearch: {} };
    // #4245 verification scenes (not boards): Settings > Appearance; the Reviewer bot with a long table-and-code answer.
    case "settings-appearance": return { ...base, mode: "settings", settingsPath: "/settings/appearance", settingsSearch: {} };
    case "bot-long-answer": case "bot-reply-group": return base;
    // Owner bug 2026-12-11 (not a board): the Reviewer bot links a folder and files outside its workspace.
    case "bot-file-links": case "bot-file-links-remote": return base;
    // Codex "no response" (not a board): the Reviewer bot ends runs with a placeholder instead of an answer.
    case "bot-no-reply": return base;
    // Quoted replies (not boards): the Reviewer bot's chat and the billing thread, each with an answer to quote.
    case "quote-reply": return { ...base, panelOpen: false };
    case "quote-reply-thread": return { ...base, mode: "threads", threadId: "t-billing", panelOpen: false };
    // Part 2 provider boards (design/paper/part2, GOAT 2 redesign): Providers list + detail, sign-in, catalog, cloud
    // opt-in, repair; the bot's model page.
    case "1PBB-2": return { ...base, mode: "settings", settingsPath: "/settings/providers", settingsSearch: { instanceId: "codex" } };
    case "1Q0P-2": return { ...base, mode: "settings", settingsPath: "/settings/providers", settingsSearch: { instanceId: "antigravity" } };
    case "1QAN-2": return { ...base, mode: "settings", settingsPath: "/settings/providers", settingsSearch: { view: "add" } };
    case "2LET-2": return { ...base, mode: "settings", settingsPath: "/settings/providers", settingsSearch: { instanceId: "claudeAgent" } };
    case "2LEU-2": return { ...base, mode: "settings", settingsPath: "/settings/providers", settingsSearch: { instanceId: "omo" } };
    case "2LEV-2": return { ...base, mode: "settings", settingsPath: "/settings/providers", settingsSearch: {} };
    // Issue 4258 verification scene: a newly joined machine's providers.
    case "new-machine": return { ...base, mode: "settings", settingsPath: "/settings/providers", settingsSearch: { instanceId: "claudeAgent" } };
    case "1QM8-2": return { ...base, botId: "main" };
    case "1QYE-2": return { ...base, botId: "main", mode: "settings", settingsPath: "/settings/goat-bot", settingsSearch: { botId: "main" } };
    // #4245 verification scene (not a board): a member bot's settings, whose Lifecycle card can archive and delete it.
    case "settings-bot-member": return { ...base, mode: "settings", settingsPath: "/settings/goat-bot", settingsSearch: { botId: "reviewer" } };
    // Mandatory Cloud Auth Gate & Unified Fleet+Devices Control Center verification scenes (#260 / #265).
    case "auth-gate":
    case "auth-gate-device":
    case "auth-gate-waitlist":
    case "auth-gate-mesh-pending":
    case "auth-gate-mesh-pending-qr":
    case "auth-gate-mesh-waiting":
    case "auth-gate-mesh-conflict":
    case "auth-gate-mesh-conflict-fleet":
    case "account-join-dock":
      return base;
    case "fleet-unified":
      return { ...base, mode: "settings", settingsPath: "/settings/fleet", settingsSearch: { tab: "table" } };
    // P3-2 verification scene (not a board): Usage with an offline machine's last limits from the fleet usage feed.
    case "usage-fleet-offline":
      return { ...base, mode: "usage" };
    // M5 Remote MCP Connect & M6 Hosted Browser Workspace verification scenes (#363, #364 §4).
    case "fleet-remote-mcp":
      return { ...base, mode: "settings", settingsPath: "/settings/fleet", settingsSearch: { tab: "routing" } };
    case "hosted-workspace":
    case "hosted-all-offline":
    case "hosted-mobile-handoff":
    case "hosted-mobile-lite":
      return base;
    default: return base;
  }
}
