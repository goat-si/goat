import { describe, expect, it } from "vitest";
import { Schema } from "effect";
import { OrchestrationMessageContext } from "@goat2/contracts";
import { buildUnifiedAtMentionItems } from "./composerUnifiedMentions.ts";
import {
  collapseCapabilityContextForDraft,
  expandCapabilityChipsForSend,
  extractCapabilityContextForDisplay,
} from "./composerCapabilityContext.ts";
import { createCapabilityChipAttrs } from "./composerChipNodes.tsx";
import { parseMarkdownToTiptapContent } from "./composerMarkdown.ts";

const EMPTY_INPUT = {
  cwd: "/workspace",
  threadId: null,
  pathEntries: [],
  browserTabs: null,
  cards: null,
  providers: null,
  catalogSkills: null,
  globalSkills: [],
  disabledGlobalSkills: [],
  disabledBuiltInSkills: [],
  computerUseTargets: null,
};

describe("@phone & @computer unified capability mentions", () => {
  it("lists Browser, Computer, and Phone capabilities on bare @ and matches @phone aliases", () => {
    const bare = buildUnifiedAtMentionItems({ ...EMPTY_INPUT, rawQuery: "" });
    const capIds = bare
      .filter((item) => item.kind === "capability")
      .map((item) => item.id);
    expect(new Set(capIds)).toEqual(
      new Set([
        "capability_browser",
        "capability_computer-use",
        "capability_phone",
      ]),
    );

    for (const query of ["phone", "ios", "simulator", "android"]) {
      const items = buildUnifiedAtMentionItems({ ...EMPTY_INPUT, rawQuery: query });
      expect(items.some((item) => item.id === "capability_phone")).toBe(true);
    }
  });

  it("finds a bot by a name with a Korean particle, and nobody by a particle alone", () => {
    const bot = (botId: string, name: string) => ({ botId, name, purpose: "", role: "member", sessionThreadId: "t-" + botId, face: null });
    const bots = [bot("main", "GOAT"), bot("ops", "Ops Night")] as never;
    const found = (rawQuery: string) =>
      buildUnifiedAtMentionItems({ ...EMPTY_INPUT, bots, rawQuery }).flatMap((item) => (item.kind === "bot" ? [item.botId] : []));
    for (const query of ["GOAT", "goat에게", "GOAT한테만", "GOAT께"]) expect(found(query)).toEqual(["main"]);
    expect(found("Ops-Night에게")).toEqual(["ops"]);
    expect(found("에게")).toEqual([]);
    expect(found("GOAT에게서")).toEqual([]);
  });

  it("parses [@Phone](capability:phone) into a composer-capability TipTap atom chip", () => {
    const attrs = createCapabilityChipAttrs("phone");
    expect(attrs).toEqual({
      capability: "phone",
      contextId: "capability_phone",
      label: "Phone",
      source: "[@Phone](capability:phone)",
    });

    const doc = parseMarkdownToTiptapContent("Check [@Phone](capability:phone) now", true, {
      parseChips: true,
    });
    const paragraph = doc.content?.[0];
    const chipNode = paragraph?.content?.find((node) => node.type === "composer-capability");
    expect(chipNode?.attrs).toEqual(attrs);
  });

  it("expands [@Phone](capability:phone) into schema-valid context and collapses cleanly", () => {
    const expanded = expandCapabilityChipsForSend(
      "Run [@Phone](capability:phone) and [@Computer](capability:computer-use) `[@Phone](capability:phone)`",
    );
    expect(expanded).toContain("[Capability: Phone; ref=capability_phone]");
    expect(expanded).toContain('<context kind="capability" id="capability_phone">');
    expect(expanded).toContain('<context kind="capability" id="capability_computer-use">');
    // Inline code span stays untouched.
    expect(expanded).toContain("`[@Phone](capability:phone)`");

    const extracted = extractCapabilityContextForDisplay(expanded);
    expect(extracted).not.toBeNull();
    expect(extracted?.records).toHaveLength(2);
    expect(
      Schema.is(OrchestrationMessageContext)({
        version: 1,
        records: extracted?.records ?? [],
      }),
    ).toBe(true);
    expect(extracted?.text).toContain("goat-context://v1/phone-capability/capability_phone");

    expect(collapseCapabilityContextForDraft(expanded)).toBe(
      "Run [@Phone](capability:phone) and [@Computer](capability:computer-use) `[@Phone](capability:phone)`",
    );
  });
});
