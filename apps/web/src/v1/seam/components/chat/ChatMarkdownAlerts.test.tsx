// @vitest-environment jsdom
// P0-03.1 (GOAT 1 #3302): a raw-HTML blockquote whose data-alert names an Object.prototype key ("constructor",
// "__proto__", "toString") must render as a plain blockquote. Before the fix the sanitizer passed any data-alert value
// and ChatMarkdown looked it up on a plain object, so "constructor" resolved to Object and the renderer threw.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { EnvironmentId } from "@goat2/contracts";
import ChatMarkdown from "../../../components/ChatMarkdown.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const ENV_ID = EnvironmentId.make("goat2-local");
let cleanup: (() => void) | null = null;

afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
});

type MdastNode = { type?: string; data?: { hProperties?: Record<string, unknown> }; children?: MdastNode[] };

/** A remark plugin that tags every blockquote; with parseRawHtml off, ChatMarkdown runs no sanitizer after it. */
function tagBlockquotes(kind: string) {
  return () => (tree: MdastNode) => {
    const visit = (node: MdastNode) => {
      if (node.type === "blockquote") node.data = { ...node.data, hProperties: { dataAlert: kind } };
      node.children?.forEach(visit);
    };
    visit(tree);
  };
}

async function renderMarkdown(
  text: string,
  extra: Partial<Parameters<typeof ChatMarkdown>[0]> = {},
): Promise<HTMLElement> {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  await act(async () => {
    root.render(createElement(ChatMarkdown, { text, cwd: undefined, environmentId: ENV_ID, ...extra }));
  });
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

describe("ChatMarkdown GitHub alerts", () => {
  it.each(["constructor", "__proto__", "toString", "hasOwnProperty", "valueOf"])(
    "renders data-alert=%s as a plain blockquote",
    async (kind) => {
      const host = await renderMarkdown(`before\n\n<blockquote data-alert="${kind}">quoted text</blockquote>\n\nafter`);
      expect(host.textContent).toContain("before");
      expect(host.textContent).toContain("quoted text");
      expect(host.textContent).toContain("after");
      expect(host.querySelector("[role=note]")).toBeNull();
      expect(host.querySelector("blockquote")?.getAttribute("data-alert")).toBeNull();
    },
  );

  it("still renders a markdown [!NOTE] alert", async () => {
    const host = await renderMarkdown("> [!NOTE]\n> Read this first.");
    const note = host.querySelector("[role=note]");
    expect(note?.getAttribute("data-markdown-alert")).toBe("note");
    expect(note?.textContent).toContain("Note");
    expect(note?.textContent).toContain("Read this first.");
  });

  it("still renders a raw-HTML alert with a known kind", async () => {
    const host = await renderMarkdown('<blockquote data-alert="warning">Careful.</blockquote>');
    expect(host.querySelector("[role=note]")?.getAttribute("data-markdown-alert")).toBe("warning");
  });

  it.each(["constructor", "__proto__", "toString"])(
    "renders an unsanitized data-alert=%s from a remark plugin as a plain blockquote",
    async (kind) => {
      const host = await renderMarkdown("> quoted text", {
        parseRawHtml: false,
        extraRemarkPlugins: [tagBlockquotes(kind)],
      });
      expect(host.textContent).toContain("quoted text");
      expect(host.querySelector("[role=note]")).toBeNull();
    },
  );

  it("renders a known kind from a remark plugin without the sanitizer", async () => {
    const host = await renderMarkdown("> quoted text", {
      parseRawHtml: false,
      extraRemarkPlugins: [tagBlockquotes("tip")],
    });
    expect(host.querySelector("[role=note]")?.getAttribute("data-markdown-alert")).toBe("tip");
  });
});
