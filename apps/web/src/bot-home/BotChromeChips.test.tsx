// @vitest-environment jsdom
// Red-first unit tests for the cohesive monochrome SVG chrome icon & chip system across Web Bot Sidebar,
// ConnectHub, BotInspector (Suggested / Tasks / Routines / Computers), and BotLibrary (file-type SVGs + Memory card).
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ChatAttachment, FleetMachine, FleetSnapshot, LogLine } from "@goat2/contracts-rs";
import { item, line } from "../host/fakeHost.ts";
import type { ThreadCard } from "../host/wire.ts";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import type { RoutineEntry, RoutinesStorePort } from "../settings/routines/types.ts";
import { BotLibraryView } from "../slot-features/bot-inspector/BotLibrary.tsx";
import { BotOverviewComputers } from "./BotOverviewComputers.tsx";
import { BotOverviewRoutines } from "../slot-features/bot-inspector/BotOverviewRoutines.tsx";
import { BotOverviewTasks } from "../slot-features/bot-inspector/BotOverviewTasks.tsx";
import { ConnectHub } from "./ConnectHub.tsx";
import { click, mountBotHome, setUpDom, tearDown, waitFor } from "./botHomeAppHarness.tsx";
import { slackStatusStore, type ChannelsHubState } from "./connectStatus.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = new Date("2026-12-04T12:00:00Z");
let cleanup: (() => void) | null = null;

afterEach(() => {
  cleanup?.();
  cleanup = null;
  tearDown();
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
});

function renderNode(node: ReturnType<typeof createElement>, locale: "en" | "ko" = "en"): HTMLElement {
  setWebLocaleForTest(locale);
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => {
    root.render(node);
  });
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

function makeTask(id: string, patch: Partial<ThreadCard> = {}): ThreadCard {
  return {
    id,
    kind: "worker",
    title: `Task ${id}`,
    projectId: null,
    botId: "main",
    parent: { threadId: "t-bot", byItemId: `i-${id}` },
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" },
      runtimeMode: "full-access",
      cwd: "/repo",
    },
    engineRef: null,
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: "",
    children: { running: 0, total: 0 },
    followUpMode: "steer",
    archivedAt: null,
    updatedAt: "2026-12-04T11:30:00Z",
    epoch: "e1",
    appliedSeq: 1,
    cardSeq: 1,
    ...patch,
  } as ThreadCard;
}

function makeRoutine(id: string, patch: Partial<RoutineEntry> = {}): RoutineEntry {
  return {
    id,
    title: `Routine ${id}`,
    prompt: "Check CI",
    enabled: true,
    schedule: { type: "interval", everyMs: 3_600_000 },
    nextRunAt: null,
    lastRunAt: "2026-12-04T10:00:00Z",
    lastRunStatus: "succeeded",
    lastRunError: null,
    lastRunThreadId: null,
    boundThreadId: "t-bot",
    notificationPolicy: "important_updates",
    projectTitle: null,
    createdBy: "user",
    createdByThreadId: null,
    createdByThreadTitle: null,
    createdAt: "2026-12-01T00:00:00Z",
    ...patch,
  };
}

function makeMachine(nodeId: string, name: string, state: string): FleetMachine {
  return { status: { machine: { nodeId, name }, state } };
}

const att = (id: string, name: string, mimeType: string, type: "image" | "file" = mimeType.startsWith("image/") ? "image" : "file"): ChatAttachment =>
  ({ type, id, name, mimeType, sizeBytes: 4096 });

function msgLine(seq: number, at: string, attachments: ChatAttachment[]): LogLine {
  return line(seq, at, {
    type: "item.completed",
    runId: "r",
    engineLocator: null,
    item: item("t", "r", "i-" + seq, at, {
      type: "assistant_message",
      messageId: "m-" + seq,
      text: "attached",
      attachments,
      streaming: false,
    }),
  } as never);
}

describe("Web Bot Sidebar & ConnectHub SVG chrome chips", () => {
  it("renders compact SVG status chips for Working and Needs you roster rows while keeping text labels", async () => {
    setUpDom();
    const { container } = await mountBotHome();

    const workingChip = container.querySelector<HTMLElement>('[data-bot-row="ci"] [data-chrome-chip="bot-working"]');
    expect(workingChip).not.toBeNull();
    expect(workingChip?.textContent).toBe("Working");
    const workingSvg = workingChip?.querySelector("svg");
    expect(workingSvg).not.toBeNull();
    expect(workingSvg?.getAttribute("aria-hidden")).toBe("true");

    const needsChip = container.querySelector<HTMLElement>('[data-bot-row="reviewer"] [data-chrome-chip="bot-needs-you"]');
    expect(needsChip).not.toBeNull();
    expect(needsChip?.textContent).toBe("Needs you");
    expect(needsChip?.querySelector("[data-bot-needs-you-dot]")).not.toBeNull();
  });

  it("renders ConnectHub bespoke computer/channel SVG icons and neutral status count chips", () => {
    const host = renderNode(
      createElement(ConnectHub, {
        computers: { kind: "ready", online: 22, total: 24 },
        slack: { kind: "ready", status: "connected" },
        onOpenComputers: vi.fn(),
        onOpenChannels: vi.fn(),
      }),
    );

    const compIcon = host.querySelector<SVGElement>('[data-connect-hub-line="computers"] [data-chrome-icon="computer"] svg');
    const chanIcon = host.querySelector<SVGElement>('[data-connect-hub-line="channels"] [data-chrome-icon="channel"] svg');
    expect(compIcon).not.toBeNull();
    expect(chanIcon).not.toBeNull();
    expect(compIcon?.getAttribute("aria-hidden")).toBe("true");
    expect(chanIcon?.getAttribute("aria-hidden")).toBe("true");

    const compChip = host.querySelector<HTMLElement>('[data-connect-hub-line="computers"] [data-chrome-chip="hub-status"]');
    const chanChip = host.querySelector<HTMLElement>('[data-connect-hub-line="channels"] [data-chrome-chip="hub-status"]');
    expect(compChip).not.toBeNull();
    expect(chanChip).not.toBeNull();
    expect(compChip?.textContent).toContain("22 of 24 online");
    expect(chanChip?.textContent).toContain("Slack connected");
  });

  it("shortens the channel count to fit the line and keeps the whole sentence in the accessible name", async () => {
    const ready = { kind: "ready", totalCount: 2, status: "connected" } as const;
    const lineFor = (channels: ChannelsHubState, locale: "en" | "ko") => {
      const host = renderNode(createElement(ConnectHub, { computers: { kind: "ready", online: 1, total: 1 }, slack: { kind: "ready", status: "connected" }, channels, onOpenComputers: vi.fn(), onOpenChannels: vi.fn() }), locale);
      const line = host.querySelector('[data-connect-hub-line="channels"]');
      return [line?.querySelector("[data-connect-hub-status]")?.textContent, line?.getAttribute("aria-label")];
    };
    const two: ChannelsHubState = { ...ready, connectedCount: 2, connectedPlatforms: ["slack", "telegram"] };
    const one: ChannelsHubState = { ...ready, connectedCount: 1, connectedPlatforms: ["telegram"] };
    expect(lineFor(two, "en")).toEqual(["2 connected", "Channels, 2 channels connected. Open Channels settings"]);
    expect(lineFor(one, "en")).toEqual(["1 connected", "Channels, Telegram connected. Open Channels settings"]);
    await loadWebLocale("ko");
    expect(lineFor(two, "ko")).toEqual(["2개 연결됨", "채널, 채널 2개 연결됨. 채널 설정 열기"]);
    expect(lineFor(one, "ko")).toEqual(["1개 연결됨", "채널, Telegram 연결됨. 채널 설정 열기"]);
  });
});

describe("BotInspector Home facts and icons: Suggested, Tasks, Routines, Computers", () => {
  it("renders bespoke 16px SVG icon badges on Suggested cards (connect-slack and create-routine)", async () => {
    setUpDom();
    const { container } = await mountBotHome({}, (client) => {
      slackStatusStore(client, async () => ({ kind: "ready", config: null, linkedUsers: [] }));
      const real = client.command.bind(client);
      vi.spyOn(client, "command").mockImplementation(((frame: Parameters<typeof real>[0], ...rest: unknown[]) =>
        frame.type === "list_scheduled_tasks"
          ? Promise.resolve({ type: "command_result", reqId: "routines", ok: true, value: { scheduledTasks: [] } })
          : (real as (...args: unknown[]) => ReturnType<typeof real>)(frame, ...rest)) as typeof real);
    });

    await waitFor(() => container.querySelectorAll("[data-suggestion]").length === 2, "both suggestions");
    const slackBadge = container.querySelector<HTMLElement>('[data-suggestion="connect-slack"] [data-suggestion-icon="connect-slack"]');
    const routineBadge = container.querySelector<HTMLElement>('[data-suggestion="create-routine"] [data-suggestion-icon="create-routine"]');
    expect(slackBadge).not.toBeNull();
    expect(routineBadge).not.toBeNull();
    expect(slackBadge?.querySelector('svg[aria-hidden="true"]')).not.toBeNull();
    expect(routineBadge?.querySelector('svg[aria-hidden="true"]')).not.toBeNull();
  });

  it("names a remote task's machine with an SVG icon, as text without a pill", () => {
    const host = renderNode(
      createElement(BotOverviewTasks, {
        tasks: [makeTask("remote-1", { status: "running", machine: { nodeId: "peer-1", name: "Mac Studio" } })],
        now: NOW,
        onOpenTask: vi.fn(),
      }),
    );

    const peer = host.querySelector<HTMLElement>('[data-task-peer]');
    expect(peer).not.toBeNull();
    expect(peer?.textContent).toBe("Mac Studio");
    expect(peer?.querySelector('svg[aria-hidden="true"]')).not.toBeNull();
    expect(peer?.closest(".bh-chip")).toBeNull();
  });

  it("shows a routine's cadence with a clock and the section count as text without a pill", async () => {
    const store: RoutinesStorePort = {
      listRoutines: vi.fn(() => Promise.resolve({ ok: true, routines: [makeRoutine("r1")] } as const)),
      setRoutineEnabled: vi.fn(() => Promise.resolve({ ok: true } as const)),
      createRoutine: vi.fn(),
      updateRoutine: vi.fn(),
      runRoutineNow: vi.fn(),
      deleteRoutine: vi.fn(),
    };
    const host = renderNode(
      createElement(BotOverviewRoutines, {
        store,
        botThreadId: "t-bot",
        connection: "open",
        now: () => NOW,
        onOpenRoutines: vi.fn(),
      }),
    );
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });

    const cadence = host.querySelector<HTMLElement>('[data-routine-row="r1"] [data-routine-cadence]');
    expect(cadence).not.toBeNull();
    expect(cadence?.textContent).toBe("Every hour");
    expect(cadence?.querySelector('svg[aria-hidden="true"]')).not.toBeNull();
    expect(host.querySelector(".bh-chip")).toBeNull();

    const count = host.querySelector<HTMLElement>('[data-routines-count]');
    expect(count).not.toBeNull();
    expect(count?.textContent).toBe("1");
  });

  it("renders machine SVG glyphs and shows the online count and roles as text without a pill", () => {
    const snapshot = {
      machines: [makeMachine("local-0", "Studio", "online"), makeMachine("peer-1", "Linux Box", "online")],
      home: { nodeId: "peer-1", voterCount: 1 },
    } as FleetSnapshot;
    const host = renderNode(
      createElement(BotOverviewComputers, {
        snapshot,
        unavailable: null,
        connection: "open",
        onManageMachines: vi.fn(),
      }),
    );

    const count = host.querySelector<HTMLElement>('[data-computers-count]');
    expect(count).not.toBeNull();
    expect(count?.textContent).toBe("2/2 online");

    const rows = [...host.querySelectorAll<HTMLElement>("[data-computer-row]")];
    expect(rows).toHaveLength(2);
    for (const row of rows) {
      expect(row.querySelector('[data-chrome-icon="computer"] svg[aria-hidden="true"]')).not.toBeNull();
    }
    expect(rows[0]?.querySelector('[data-computer-tag]')?.textContent).toBe("This computer");
    expect(rows[1]?.querySelector('[data-computer-tag]')?.textContent).toBe("Home");
    expect(host.querySelector(".bh-chip")).toBeNull();
  });
});

describe("BotLibrary bespoke file-type SVG icons & Memory card separation", () => {
  it("renders distinct monochrome SVG icons for image, code, doc, sheet, and generic file attachments", () => {
    const lines: LogLine[] = [
      msgLine(1, "2026-12-04T11:00:00Z", [
        att("f-img", "mockup.png", "image/png", "image"),
        att("f-code", "router.tsx", "text/plain"),
        att("f-xml", "manifest.xml", "application/xml"),
        att("f-doc", "spec.pdf", "application/pdf"),
        att("f-docx", "proposal.docx", "application/vnd.openxmlformats-officedocument.wordprocessingml.document"),
        att("f-sheet", "metrics.csv", "text/csv"),
        att("f-xlsx", "budget.xlsx", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"),
        att("f-bin", "archive.zip", "application/zip"),
      ]),
    ];

    const host = renderNode(
      createElement(BotLibraryView, {
        botName: "Reviewer",
        view: { lines, hasOlder: false, caughtUp: true },
        online: true,
        now: NOW,
        onOpenMemory: vi.fn(),
      }),
    );

    const expected: ReadonlyArray<readonly [string, string]> = [
      ["f-img", "image"],
      ["f-code", "code"],
      ["f-xml", "code"],
      ["f-doc", "doc"],
      ["f-docx", "doc"],
      ["f-sheet", "sheet"],
      ["f-xlsx", "sheet"],
      ["f-bin", "file"],
    ];
    const paths = new Set<string>();
    for (const [id, fileType] of expected) {
      const iconWrap = host.querySelector<HTMLElement>(`[data-library-item="${id}"] [data-library-file-type="${fileType}"]`);
      expect(iconWrap, `expected file-type icon "${fileType}" for ${id}`).not.toBeNull();
      const svg = iconWrap?.querySelector('svg[aria-hidden="true"]');
      expect(svg).not.toBeNull();
      paths.add(svg?.innerHTML ?? "");
    }
    // Every one of the 5 file types renders its own distinct SVG artwork.
    expect(paths.size).toBe(5);
  });

  it("separates Memory into an elevated neutral card with a bespoke memory SVG icon and segmented filter pills", async () => {
    setUpDom();
    const { container } = await mountBotHome();
    const libTab = await waitFor(() => container.querySelector<HTMLElement>('[data-inspector-tab="library"]'), "Library tab");
    await click(libTab, "Library tab");

    const memoryCard = await waitFor(() => container.querySelector<HTMLElement>("[data-library-memory]"), "Memory card");
    expect(memoryCard.querySelector('[data-chrome-icon="memory"] svg[aria-hidden="true"]')).not.toBeNull();

    const segmented = container.querySelector<HTMLElement>('[data-library-segmented="true"]');
    expect(segmented).not.toBeNull();
    expect(segmented?.querySelectorAll("[data-library-filter]")).toHaveLength(3);
  });
});
