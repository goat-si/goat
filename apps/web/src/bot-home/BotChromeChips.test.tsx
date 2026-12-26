// @vitest-environment jsdom
// Red-first unit tests for the cohesive monochrome SVG chrome icon & chip system across Web Bot Sidebar,
// BotInspector (Suggested / Tasks / Routines / Computers), and BotLibrary (file-type SVGs + Memory card).
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ChatAttachment, FleetMachine, FleetSnapshot, LogLine } from "@goat2/contracts-rs";
import { item, line } from "../host/fakeHost.ts";
import type { ThreadCard } from "../host/wire.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import type { RoutineEntry, RoutinesStorePort } from "../settings/routines/types.ts";
import { BotLibraryView } from "../slot-features/bot-inspector/BotLibrary.tsx";
import { BotOverviewComputers } from "../slot-features/bot-inspector/BotOverviewComputers.tsx";
import { BotOverviewRoutines } from "../slot-features/bot-inspector/BotOverviewRoutines.tsx";
import { BotOverviewTasks } from "../slot-features/bot-inspector/BotOverviewTasks.tsx";
import { click, mountBotHome, setUpDom, tearDown, waitFor } from "./botHomeAppHarness.tsx";
import { slackStatusStore } from "../slot-features/bot-inspector/connectStatus.ts";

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

describe("Bot Home row states", () => {
  it("leads the preview with Working or Needs you in words, without an icon or a second dot", async () => {
    setUpDom();
    const { container } = await mountBotHome();
    const line = (id: string) => container.querySelector<HTMLElement>(`[data-bot-row="${id}"] .bh-row-line`)!;
    expect(line("ci").textContent).toBe("Working · 3/5 checks passing");
    expect(line("reviewer").textContent).toBe("Needs you · Your call on #7712");
    expect(line("ci").parentElement!.querySelector("svg, [data-bot-unread]")).toBeNull();
    expect(line("reviewer").parentElement!.querySelector("svg, [data-bot-unread]")).toBeNull();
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
