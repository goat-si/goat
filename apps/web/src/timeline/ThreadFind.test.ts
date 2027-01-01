// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { item, line } from "../host/fakeHost.ts";
import { projectGoat2Thread } from "./testing/projectGoat2Thread.ts";
import { findProjectedMatches, shouldThreadFindIgnoreEscape } from "./ThreadFind.tsx";

const time = "2026-11-28T01:00:00.000Z";
describe("thread find projection", () => {
  it("counts displayed markdown text in message order and ignores tool output", () => {
    const lines = [
      line(1, time, { type: "run.started", runId: "r", inputIds: [], generation: 1, engineRef: null }),
      line(2, time, { type: "item.completed", runId: "r", engineLocator: null, item: item("t", "r", "a", time, { type: "assistant_message", messageId: "m", text: "Needle **needle**", streaming: false }) }),
      line(3, time, { type: "item.completed", runId: "r", engineLocator: null, item: item("t", "r", "c", time, { type: "command_execution", input: "needle", exitCode: 0, output: "needle" }) }),
    ];
    const projection = projectGoat2Thread({ threadId: "t", lines, streaming: {} });
    expect(findProjectedMatches(projection.visibleTurnItems, "needle")).toEqual([
      { entryId: "m", runId: "r", occurrence: 0 }, { entryId: "m", runId: "r", occurrence: 1 },
    ]);
    expect(findProjectedMatches(projection.visibleTurnItems, "")).toEqual([]);
  });

  it("matches inline skill display names when skills are provided", () => {
    const lines = [
      line(1, time, { type: "run.started", runId: "r", inputIds: [], generation: 1, engineRef: null }),
      line(2, time, {
        type: "item.completed",
        runId: "r",
        engineLocator: null,
        item: item("t", "r", "u", time, {
          type: "user_message",
          createdBy: "user",
          creationSource: "web",
          messageId: "m-skill",
          inputIntent: "steer",
          text: "Please run $code-review on this PR",
          attachments: [],
        }),
      }),
    ];
    const projection = projectGoat2Thread({ threadId: "t", lines, streaming: {} });
    expect(findProjectedMatches(projection.visibleTurnItems, "Code Review")).toEqual([]);
    expect(
      findProjectedMatches(projection.visibleTurnItems, "Code Review", undefined, [
        { name: "code-review", displayName: "Code Review" },
      ]),
    ).toEqual([{ entryId: "m-skill", runId: "r", occurrence: 0 }]);
  });
});

describe("shouldThreadFindIgnoreEscape", () => {
  afterEach(() => { document.body.innerHTML = ""; });
  const escapeOn = (target: EventTarget) => {
    let ignored = false;
    const onKey = (event: KeyboardEvent) => { ignored = shouldThreadFindIgnoreEscape(event); };
    window.addEventListener("keydown", onKey, { capture: true, once: true });
    target.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true, composed: true }));
    return ignored;
  };

  it("exempts terminals, non-composer editors, Shadow DOM diffs-container, and diff comment annotations", () => {
    for (const [attr, val, cls] of [
      ["data-terminal-surface", "true", ""], ["data-ghostty-terminal", "true", ""],
      ["data-terminal-owner", "right-panel", ""], ["", "", "xterm"],
      ["data-diff-comment-annotation", "", ""], ["data-file-markdown-wysiwyg", "", ""],
      ["", "", "cm-editor"],
    ] as const) {
      const box = document.createElement("div");
      if (attr) box.setAttribute(attr, val);
      if (cls) box.className = cls;
      const inner = document.createElement("textarea");
      box.appendChild(inner);
      document.body.appendChild(box);
      expect(escapeOn(inner), attr || cls).toBe(true);
      box.remove();
    }
    const surface = document.createElement("div");
    surface.setAttribute("data-files-surface", "");
    const diffs = document.createElement("diffs-container");
    const content = document.createElement("div");
    content.setAttribute("data-content", "");
    diffs.attachShadow({ mode: "open" }).appendChild(content);
    surface.appendChild(diffs);
    document.body.appendChild(surface);
    expect(escapeOn(content)).toBe(true);
  });

  it("keeps closing ThreadFind from the find bar and main thread composer", () => {
    const findBar = document.createElement("div");
    findBar.setAttribute("data-thread-find-bar", "");
    const input = document.createElement("input");
    findBar.appendChild(input);
    document.body.appendChild(findBar);
    expect(escapeOn(input)).toBe(false);

    const composer = document.createElement("div");
    composer.className = "composer-tiptap ProseMirror";
    composer.setAttribute("data-goat2-composer-editor", "true");
    document.body.appendChild(composer);
    expect(escapeOn(composer)).toBe(false);
  });
});
