// @vitest-environment jsdom
// The timeline's deferred parts (#7115): the room a saved visual keeps while its chunk loads, and no part in the row's
// own static imports.
import { readFileSync } from "node:fs";
import { act, createElement, type ComponentProps } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { htmlRenderFrameHeight } from "@goat2/client/runtime/shared/htmlRender";

const gate = vi.hoisted(() => {
  let open!: () => void;
  const opened = new Promise<void>((resolve) => { open = resolve; });
  return { open, opened };
});
vi.mock("../components/chat/HtmlRenderFrame", async () => {
  await gate.opened;
  return { HtmlRenderFrame: () => createElement("p", { "data-frame": "" }, "visual") };
});
import { HtmlRenderFrame } from "./deferredTimelineParts.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

it("holds a saved visual's height until its chunk arrives", async () => {
  const htmlRender = { attachmentId: "a1", title: "Chart", mode: "wide", height: 333 } as unknown as ComponentProps<typeof HtmlRenderFrame>["htmlRender"];
  const host = document.createElement("div");
  const root = createRoot(host);
  await act(async () => { root.render(createElement(HtmlRenderFrame, { htmlRender, environmentId: "env", threadRef: undefined } as unknown as ComponentProps<typeof HtmlRenderFrame>)); });
  const pending = host.querySelector<HTMLElement>("[data-html-render-pending]");
  expect(pending?.getAttribute("aria-busy")).toBe("true");
  expect((pending?.firstElementChild as HTMLElement).style.height).toBe(htmlRenderFrameHeight(htmlRender, 0) + "px");
  await act(async () => { gate.open(); await HtmlRenderFrame.preload(); });
  expect(host.querySelector("[data-frame]")?.textContent).toBe("visual");
  expect(host.querySelector("[data-html-render-pending]")).toBeNull();
  await act(async () => root.unmount());
});

it("keeps every part out of the timeline's static imports", () => {
  for (const file of ["../components/chat/TimelineWorkEntryRow.tsx", "../components/chat/TimelineV2EventRow.tsx", "../components/chat/TimelineAssistantRows.tsx", "../components/chat/ViewedToolImages.tsx", "timelineHelpers.tsx", "V1ThreadTimeline.tsx"]) {
    const source = readFileSync(new URL(file, import.meta.url), "utf8");
    expect(source.match(/^import (?!type ).*from "[^"]*\/(?:V2ItemInspector|HtmlRenderFrame|FileChangeInlineDiff|MediaGenCard)(?:\.tsx)?";$/gmu), file).toBeNull();
  }
});
