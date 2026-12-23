// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { item, line } from "../host/fakeHost.ts";
import type { LogLine } from "../host/wire.ts";
import {
  formatComposerContextReference,
  projectComposerContextForProvider,
} from "../../../../packages/shared/src/composerContextReferences.ts";
import { turnCapabilityContextRecord } from "../../../../packages/shared/src/turnCapabilities.ts";
import { UserMessageContextReferenceChip } from "../components/chat/UserMessageContextChips.tsx";
import { projectGoat2Thread } from "../timeline/testing/projectGoat2Thread.ts";
import {
  collapseCapabilityContextForDraft,
  expandCapabilityChipsForSend,
  extractCapabilityContextForDisplay,
} from "./composerCapabilityContext.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let hostEl: HTMLDivElement;
let root: Root;

beforeEach(() => {
  hostEl = document.createElement("div");
  document.body.appendChild(hostEl);
  root = createRoot(hostEl);
});

afterEach(() => {
  act(() => root.unmount());
  hostEl.remove();
});

const T = "2026-12-02T12:00:00.000Z";
const at = (s: number) => new Date(Date.parse(T) + s * 1000).toISOString();

describe("composerCapabilityContext — GOAT 1 <goat_context version=\"1\"> serialization, display extraction & round-trip", () => {
  it("preserves large fenced and inline code including surrogate code units", () => {
    const text = "😀\ud800" + "x".repeat(100_000) + " `[@Browser](capability:browser)`\n```\n[@Computer](capability:computer-use)\n```";
    expect(expandCapabilityChipsForSend("")).toBe("");
    expect(expandCapabilityChipsForSend(text)).toBe(text);
  });
  it("matches exact GOAT 1 projectComposerContextForProvider output for @Browser, @Computer, both, and deduplicated repeats", () => {
    const browserRec = turnCapabilityContextRecord("browser");
    const computerRec = turnCapabilityContextRecord("computer-use");

    // 1. Single @Browser
    const singleBrowser = expandCapabilityChipsForSend(
      "Open [@Browser](capability:browser) and check docs",
    );
    const expectedBrowser = projectComposerContextForProvider({
      text: `Open ${formatComposerContextReference(browserRec)} and check docs`,
      records: [browserRec],
    });
    expect(singleBrowser).toBe(expectedBrowser);
    expect(singleBrowser).toContain("[Capability: Browser; ref=capability_browser]");
    expect(singleBrowser).toContain(
      '<goat_context version="1">\n<context kind="capability" id="capability_browser">\ncapability: browser',
    );
    expect(singleBrowser).not.toContain("goat-context://");

    // 2. Single @Computer
    const singleComputer = expandCapabilityChipsForSend(
      "Use [@Computer](capability:computer-use) to open Finder",
    );
    const expectedComputer = projectComposerContextForProvider({
      text: `Use ${formatComposerContextReference(computerRec)} to open Finder`,
      records: [computerRec],
    });
    expect(singleComputer).toBe(expectedComputer);
    expect(singleComputer).toContain("[Capability: Computer; ref=capability_computer-use]");
    expect(singleComputer).toContain(
      '<goat_context version="1">\n<context kind="capability" id="capability_computer-use">\ncapability: computer-use',
    );

    // 3. Both @Browser and @Computer
    const both = expandCapabilityChipsForSend(
      "Combine [@Browser](capability:browser) with [@Computer](capability:computer-use)",
    );
    const expectedBoth = projectComposerContextForProvider({
      text: `Combine ${formatComposerContextReference(browserRec)} with ${formatComposerContextReference(computerRec)}`,
      records: [browserRec, computerRec],
    });
    expect(both).toBe(expectedBoth);

    // 4. Duplicate mentions emit only ONE <context> entry
    const duplicate = expandCapabilityChipsForSend(
      "First [@Browser](capability:browser) then [@Browser](capability:browser) again",
    );
    const expectedDuplicate = projectComposerContextForProvider({
      text: `First ${formatComposerContextReference(browserRec)} then ${formatComposerContextReference(browserRec)} again`,
      records: [browserRec],
    });
    expect(duplicate).toBe(expectedDuplicate);
    expect(duplicate.match(/<context kind="capability" id="capability_browser">/g)).toHaveLength(1);
  });

  it("leaves plain text, fenced code blocks (``` and ~~~), and inline code spans untouched", () => {
    const plain = "Just talk about browser and computer-use without chips";
    expect(expandCapabilityChipsForSend(plain)).toBe(plain);

    const codeOnly = [
      "Inline `[@Browser](capability:browser)` and ``[@Computer](capability:computer-use)``",
      "```md",
      "[@Browser](capability:browser)",
      "```",
      "~~~md",
      "[@Computer](capability:computer-use)",
      "~~~",
    ].join("\n");
    expect(expandCapabilityChipsForSend(codeOnly)).toBe(codeOnly);

    // Mixed: real chip outside code expands while fenced & inline code stays verbatim
    const mixed = [
      "Use [@Browser](capability:browser) to inspect `[@Computer](capability:computer-use)`",
      "```md",
      "[@Computer](capability:computer-use)",
      "```",
    ].join("\n");
    const expanded = expandCapabilityChipsForSend(mixed);
    expect(expanded).toContain("Use [Capability: Browser; ref=capability_browser] to inspect `[@Computer](capability:computer-use)`");
    expect(expanded).toContain("```md\n[@Computer](capability:computer-use)\n```");
    expect(expanded).not.toContain('id="capability_computer-use"');
  });

  it("extracts capability context for display, preserves non-capability entries, and never corrupts plain prose or literal XML", () => {
    const expandedBoth = expandCapabilityChipsForSend(
      "Inspect [@Browser](capability:browser) and [@Computer](capability:computer-use)",
    );
    const extracted = extractCapabilityContextForDisplay(expandedBoth);
    expect(extracted).toEqual({
      text: "Inspect [Browser](goat-context://v1/capability/capability_browser) and [Computer](goat-context://v1/capability/capability_computer-use)",
      records: [
        turnCapabilityContextRecord("browser"),
        turnCapabilityContextRecord("computer-use"),
      ],
    });

    // Preserves other <context> entries in the trailing <goat_context version="1"> envelope
    const mixedEnvelope = [
      "See [Capability: Browser; ref=capability_browser] and [Thread: Spec; ref=thread_1]",
      "",
      '<goat_context version="1">',
      '<context kind="capability" id="capability_browser">',
      "capability: browser",
      "</context>",
      '<context kind="thread" id="thread_1">',
      "title: Spec",
      "</context>",
      "</goat_context>",
    ].join("\n");
    const extractedMixed = extractCapabilityContextForDisplay(mixedEnvelope);
    expect(extractedMixed).not.toBeNull();
    expect(extractedMixed!.records).toEqual([turnCapabilityContextRecord("browser")]);
    expect(extractedMixed!.text).toBe(
      [
        "See [Browser](goat-context://v1/capability/capability_browser) and [Thread: Spec; ref=thread_1]",
        "",
        '<goat_context version="1">',
        '<context kind="thread" id="thread_1">',
        "title: Spec",
        "</context>",
        "</goat_context>",
      ].join("\n"),
    );

    // Never corrupts plain prose, marker without envelope, envelope without marker, or XML inside fenced code
    expect(extractCapabilityContextForDisplay("Hello world")).toBeNull();
    expect(
      extractCapabilityContextForDisplay("Check [Capability: Browser; ref=capability_browser]"),
    ).toBeNull();
    expect(
      extractCapabilityContextForDisplay(
        'Example:\n\n<goat_context version="1">\n<context kind="capability" id="capability_browser">\ncapability: browser\n</context>\n</goat_context>',
      ),
    ).toBeNull();
    expect(
      extractCapabilityContextForDisplay(
        '```xml\n[Capability: Browser; ref=capability_browser]\n\n<goat_context version="1">\n<context kind="capability" id="capability_browser">\ncapability: browser\n</context>\n</goat_context>\n```',
      ),
    ).toBeNull();
  });

  it("projects sent capability messages in projectGoat2Thread and renders clean Browser / Computer chips via UserMessageContextReferenceChip", () => {
    const sentPrompt = expandCapabilityChipsForSend(
      "Run [@Browser](capability:browser) and [@Computer](capability:computer-use) check",
    );

    // 1. Accepted input + run.started (`showInput` path)
    const linesAccepted: LogLine[] = [
      line(1, at(1), {
        type: "input.accepted",
        inputId: "in-1",
        from: { kind: "user" },
        mode: "followup",
        text: sentPrompt,
        clientRequestId: "c-1",
      }),
      line(2, at(2), {
        type: "run.started",
        runId: "r-1",
        inputIds: ["in-1"],
        generation: 1,
        engineRef: null,
      }),
    ];
    const projectedAccepted = projectGoat2Thread({
      threadId: "t-cap",
      lines: linesAccepted,
      streaming: {},
    });
    expect(projectedAccepted.undecodable).toEqual([]);
    const userItem1 = projectedAccepted.visibleTurnItems[0]?.item;
    expect(userItem1?.type).toBe("user_message");
    if (userItem1?.type === "user_message") {
      expect(userItem1.text).toBe(
        "Run [Browser](goat-context://v1/capability/capability_browser) and [Computer](goat-context://v1/capability/capability_computer-use) check",
      );
      expect(userItem1.text).not.toContain("<goat_context");
      expect(userItem1.context?.version).toBe(1);
      expect(userItem1.context?.records).toEqual([
        turnCapabilityContextRecord("browser"),
        turnCapabilityContextRecord("computer-use"),
      ]);
    }

    // 2. Engine-echoed `item.completed` (`fromTurnItem` path)
    const linesEchoed: LogLine[] = [
      line(1, at(1), {
        type: "item.completed",
        runId: "r-1",
        engineLocator: null,
        item: item("t-cap", "r-1", "u-1", at(1), {
          type: "user_message",
          messageId: "m-1",
          text: sentPrompt,
          attachments: [],
          createdBy: "user",
          creationSource: "web",
          inputIntent: "turn_start",
        } as never),
      }),
    ];
    const projectedEchoed = projectGoat2Thread({
      threadId: "t-cap",
      lines: linesEchoed,
      streaming: {},
    });
    expect(projectedEchoed.undecodable).toEqual([]);
    const userItem2 = projectedEchoed.visibleTurnItems[0]?.item;
    expect(userItem2?.type).toBe("user_message");
    if (userItem2?.type === "user_message") {
      expect(userItem2.text).not.toContain("<goat_context");
      expect(userItem2.context?.records).toHaveLength(2);
    }

    // 3. Render both capability records with UserMessageContextReferenceChip
    act(() => {
      root.render(
        createElement(
          "div",
          null,
          createElement(UserMessageContextReferenceChip, {
            record: turnCapabilityContextRecord("browser"),
            onExpandImage: () => {},
            onExpandVideo: () => {},
            onOpenFile: () => {},
          }),
          createElement(UserMessageContextReferenceChip, {
            record: turnCapabilityContextRecord("computer-use"),
            onExpandImage: () => {},
            onExpandVideo: () => {},
            onOpenFile: () => {},
          }),
        ),
      );
    });

    const browserChip = hostEl.querySelector<HTMLElement>(
      '[data-capability-reference="capability_browser"]',
    );
    const computerChip = hostEl.querySelector<HTMLElement>(
      '[data-capability-reference="capability_computer-use"]',
    );
    expect(browserChip).not.toBeNull();
    // A capability is not a person or file mention: icon + label, no '@' (v1 CapabilityContextChip.tsx:36-57).
    expect(browserChip?.textContent).toBe("Browser");
    expect(browserChip?.getAttribute("aria-label")).toContain("Browser");
    expect(computerChip).not.toBeNull();
    expect(computerChip?.textContent).toBe("Computer");
    expect(computerChip?.getAttribute("aria-label")).toContain("Computer");
    expect(hostEl.textContent).not.toContain("<goat_context");
    expect(hostEl.textContent).not.toContain("@");
    expect(hostEl.textContent).not.toContain("[Capability");
  });

  it("round-trips collapseCapabilityContextForDraft from both provider payload and extracted display text", () => {
    const draft = "Check [@Browser](capability:browser) and [@Computer](capability:computer-use) please";
    const expanded = expandCapabilityChipsForSend(draft);
    const extracted = extractCapabilityContextForDisplay(expanded)!;

    expect(collapseCapabilityContextForDraft(expanded)).toBe(draft);
    expect(collapseCapabilityContextForDraft(extracted.text)).toBe(draft);
    expect(collapseCapabilityContextForDraft("Plain text")).toBe("Plain text");
  });
});
