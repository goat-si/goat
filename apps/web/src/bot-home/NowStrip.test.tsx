// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ThreadCard } from "../host/wire.ts";
import type { NowItem } from "./nowItems.ts";
import { NowStrip, workingDurationLabel } from "./NowStrip.tsx";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import koCatalog from "../i18n/translations/ko.json";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
});

function render(node: ReturnType<typeof createElement>): HTMLElement {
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

function makeCard(id: string, patch: Partial<ThreadCard> = {}): ThreadCard {
  return {
    id,
    kind: "worker",
    title: `Thread ${id}`,
    projectId: null,
    botId: null,
    parent: null,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" },
      runtimeMode: "full-access",
      cwd: "/repo",
    },
    engineRef: null,
    status: "running",
    needsYou: null,
    latestAnswerExcerpt: "",
    children: { running: 0, total: 0 },
    followUpMode: "steer",
    archivedAt: null,
    updatedAt: "2026-12-01T10:00:00Z",
    epoch: "e1",
    appliedSeq: 1,
    cardSeq: 1,
    ...patch,
  } as ThreadCard;
}

describe("NowStrip", () => {
  it("uses native <button type='button'> with zero div[role='button'] and zero nested buttons", () => {
    const onOpen = vi.fn();
    const needsCard = makeCard("t-needs", {
      title: "Release Bot",
      status: "needs_you",
      machine: { nodeId: "peer-1", name: "Mac Studio" },
    });
    const runningCard = makeCard("t-run", {
      title: "Run tests",
      status: "running",
      activeRunStartedAt: new Date(Date.now() - 125_000).toISOString(),
    });
    const items: NowItem[] = [
      { kind: "needs-you", card: needsCard, question: "Ship release?" },
      { kind: "running", card: runningCard },
    ];

    const host = render(createElement(NowStrip, { items, providers: [], onOpen }));

    expect(host.querySelectorAll('div[role="button"]')).toHaveLength(0);
    expect(host.querySelectorAll("button button")).toHaveLength(0);

    const buttons = [...host.querySelectorAll<HTMLButtonElement>("button[data-now-item]")];
    expect(buttons).toHaveLength(2);
    expect(buttons[0]!.type).toBe("button");
    expect(buttons[0]!.getAttribute("data-now-item")).toBe("needs-you");
    expect(buttons[0]!.textContent).toContain("Ship release?");
    expect(buttons[0]!.textContent).toContain("Release Bot · Mac Studio");
    expect(buttons[0]!.querySelector("[data-now-answer]")?.tagName).toBe("SPAN");

    expect(buttons[1]!.type).toBe("button");
    expect(buttons[1]!.getAttribute("data-now-item")).toBe("running");
    expect(buttons[1]!.querySelector("[data-now-working]")?.textContent).toContain("Working 2m");

    act(() => {
      buttons[0]!.click();
      buttons[1]!.click();
    });
    expect(onOpen).toHaveBeenNthCalledWith(1, needsCard);
    expect(onOpen).toHaveBeenNthCalledWith(2, runningCard);
  });

  it("formats working duration labels cleanly across seconds, minutes, and hours", () => {
    expect(workingDurationLabel(0)).toBe("0s");
    expect(workingDurationLabel(45_000)).toBe("45s");
    expect(workingDurationLabel(185_000)).toBe("3m");
    expect(workingDurationLabel(3_900_000)).toBe("1h 5m");
    expect(workingDurationLabel(Number.NaN)).toBe("0s");
  });

  it("renders NowStrip section, Answer badge, and Working label in Korean", async () => {
    await loadWebLocale("ko");
    setWebLocaleForTest("ko");
    const needsCard = makeCard("t-ko-needs", { title: "릴리스 봇", status: "needs_you" });
    const runningCard = makeCard("t-ko-run", { title: "테스트 실행", status: "running" });
    const host = render(createElement(NowStrip, {
      items: [
        { kind: "needs-you", card: needsCard, question: "배포할까요?" },
        { kind: "running", card: runningCard },
      ],
      providers: [],
      onOpen: vi.fn(),
    }));
    expect(host.querySelector('[data-now-strip]')?.getAttribute("aria-label")).toBe(koCatalog["botHome.nowLabel"]);
    expect(host.querySelector('[data-now-answer]')?.textContent).toBe(koCatalog["botHome.nowAnswer"]);
    expect(host.querySelector('[data-now-working]')?.textContent).toBe(koCatalog["botHome.nowWorking"]);
  });
});
