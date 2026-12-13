// Chromium browser proof of Answer Read-Aloud TTS inside the real V1ThreadTimeline (Light & Dark).
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import type { ThreadCard } from "@goat2/contracts-rs";
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost, item as makeItem, line as makeLine } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { V1I18n } from "../i18n.tsx";
import { V1ThreadTimeline } from "../timeline/V1ThreadTimeline.tsx";
import { defaultReadAloudManager } from "./readAloudManager.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const AT = "2026-12-14T01:00:00Z";

function fixtureLines(threadId: string) {
  const replyMarkdown = [
    "I updated the speech pipeline and verified the build.",
    "",
    "```ts",
    "export function greet(name: string) { return `Hello, ${name}`; }",
    "```",
    "",
    "Click **Read aloud** below to listen with local browser synthesis, or press `Escape` to stop.",
  ].join("\n");

  return [
    makeLine(1, AT, {
      type: "input.accepted",
      inputId: "in-1",
      from: { kind: "user" },
      mode: "followup",
      text: "Summarize the Read-Aloud changes.",
      clientRequestId: "demo-in-1",
    }),
    makeLine(2, AT, { type: "run.started", runId: "r1", inputIds: ["in-1"], generation: 1, engineRef: null }),
    makeLine(3, AT, {
      type: "item.completed",
      runId: "r1",
      engineLocator: null,
      item: makeItem(threadId, "r1", "asst-1", AT, {
        type: "assistant_message",
        messageId: "m-asst-1",
        text: replyMarkdown,
        streaming: false,
      }),
    }),
    makeLine(4, AT, { type: "run.finished", runId: "r1", outcome: "completed" }),
  ];
}

let root: Root | null = null;
let host: HTMLDivElement | null = null;
let restoreSynth: (() => void) | null = null;

afterEach(() => {
  defaultReadAloudManager.stop();
  act(() => root?.unmount());
  host?.remove();
  root = null;
  host = null;
  restoreSynth?.();
  restoreSynth = null;
  document.documentElement.classList.remove("dark");
  document.documentElement.removeAttribute("data-theme");
  document.documentElement.removeAttribute("data-reduced-motion");
});

for (const theme of ["light", "dark"] as const) {
  it(`renders Read-Aloud TTS active wave in real V1ThreadTimeline (${theme})`, async () => {
    await page.viewport(820, 620);
    document.documentElement.classList.toggle("dark", theme === "dark");
    document.documentElement.setAttribute("data-theme", theme);

    const spokenTexts: string[] = [];
    const synthDescriptor = Object.getOwnPropertyDescriptor(window, "speechSynthesis");
    const fakeSynth = {
      speak: vi.fn((u: SpeechSynthesisUtterance) => {
        spokenTexts.push(u.text);
      }),
      cancel: vi.fn(),
      getVoices: vi.fn(() => []),
    };
    Object.defineProperty(window, "speechSynthesis", {
      configurable: true,
      value: fakeSynth,
    });
    restoreSynth = () => {
      if (synthDescriptor) Object.defineProperty(window, "speechSynthesis", synthDescriptor);
    };

    const world = demoWorld();
    const base = Object.values(world.threads)[0]!.card;
    const card: ThreadCard = { ...base, id: `t-read-aloud-${theme}`, kind: "user" };
    const lines = fixtureLines(card.id);
    world.threads[card.id] = { card, lines };

    const client = new HostClient(new FakeHost(world, { connect: "open" }), {
      outbox: memoryStorage(),
      cache: null,
      demo: null,
    });
    await vi.waitFor(() => expect(client.getSnapshot().connection).toBe("open"));
    const stopWatch = client.watchThread(card.id);
    await vi.waitFor(() => expect(client.getSnapshot().state.threads[card.id]?.caughtUp).toBe(true));

    host = document.createElement("div");
    host.setAttribute("data-v1", "");
    host.className = "bg-background p-5 text-foreground";
    host.style.cssText = "width:760px;height:460px;display:flex;flex-direction:column";
    document.body.append(host);
    root = createRoot(host);

    await act(async () => {
      root!.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(AT), desktop: false, build: null },
          children: createElement(V1I18n, {
            children: createElement(V1ThreadTimeline, {
              threadId: card.id,
              lines,
              streaming: {},
              onOpenThread: vi.fn(),
            }),
          }),
        }),
      );
    });

    await vi.waitFor(() => expect(host!.querySelector("[data-read-aloud-button]")).not.toBeNull());
    const readBtn = host.querySelector<HTMLButtonElement>("[data-read-aloud-button]")!;
    expect(readBtn.getAttribute("aria-pressed")).toBe("false");
    expect(readBtn.getAttribute("data-read-aloud-state")).toBe("idle");

    await act(async () => {
      readBtn.click();
    });

    expect(readBtn.getAttribute("aria-pressed")).toBe("true");
    expect(readBtn.getAttribute("data-read-aloud-state")).toBe("speaking");
    expect(host.querySelector(".read-aloud-wave")).not.toBeNull();
    expect(spokenTexts.join(" ")).toContain("Code block in ts omitted.");
    expect(spokenTexts.join(" ")).not.toContain("return `Hello");

    // Active meta row stays visible (opacity-100) even without hover
    const metaRow = readBtn.parentElement!;
    expect(metaRow.classList.contains("opacity-100")).toBe(true);
    await vi.waitFor(() => expect(getComputedStyle(metaRow).opacity).toBe("1"));

    await page.screenshot({
      element: host,
      path: `../../../../.vitest/read-aloud-cli-wizard/read-aloud-${theme}.png`,
    });

    // Reduced-motion attribute freezes wave bar animation cleanly
    document.documentElement.setAttribute("data-reduced-motion", "true");
    const firstBar = host.querySelector<HTMLElement>(".read-aloud-wave-bar")!;
    expect(getComputedStyle(firstBar).animationName).toBe("none");

    // Escape stops cleanly
    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(readBtn.getAttribute("aria-pressed")).toBe("false");
    expect(readBtn.getAttribute("data-read-aloud-state")).toBe("idle");
    stopWatch();
  });
}
