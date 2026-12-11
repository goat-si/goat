import { describe, expect, it } from "vitest";
import { pageWaitExpression } from "../src/index.ts";

// A small composed-tree DOM, enough for the in-page wait: light-DOM traversal (TreeWalker, querySelectorAll, innerText)
// stops at shadow roots as in Chromium; an open root is reachable through its host's shadowRoot.
type FakeNode = FakeElement | FakeText | FakeShadow;
class FakeText {
  readonly nodeType = 3;
  parentNode: FakeElement | FakeShadow | null = null;
  assignedSlot: object | null = null;
  readonly nodeValue: string;
  constructor(nodeValue: string) {
    this.nodeValue = nodeValue;
  }
  get parentElement() {
    return this.parentNode instanceof FakeElement ? this.parentNode : null;
  }
}
class FakeShadow {
  readonly nodeType = 11;
  readonly childNodes: FakeNode[] = [];
  readonly host: FakeElement;
  constructor(host: FakeElement) {
    this.host = host;
  }
  querySelectorAll(selector: string) {
    return lightDescendants(this).filter((el) => matches(el, selector));
  }
}
class FakeElement {
  readonly nodeType = 1;
  readonly childNodes: FakeNode[] = [];
  parentNode: FakeElement | FakeShadow | null = null;
  shadowRoot: FakeShadow | null = null;
  assignedSlot: object | null = null;
  readonly isConnected = true;
  readonly isContentEditable = false;
  readonly value = "";
  readonly tagName: string;
  readonly attrs: Record<string, string>;
  constructor(tagName: string, attrs: Record<string, string> = {}) {
    this.tagName = tagName;
    this.attrs = attrs;
  }
  get parentElement() {
    return this.parentNode instanceof FakeElement ? this.parentNode : null;
  }
  getAttribute(name: string) {
    return this.attrs[name] ?? null;
  }
  checkVisibility() {
    return true;
  }
  getBoundingClientRect() {
    return { width: 10, height: 10 };
  }
  querySelectorAll(selector: string) {
    return lightDescendants(this).filter((el) => matches(el, selector));
  }
  get innerText(): string {
    return lightTexts(this).join(" ");
  }
}
const matches = (el: FakeElement, selector: string) => selector === "*" || el.attrs["aria-label"] !== undefined;
function lightDescendants(root: FakeElement | FakeShadow): FakeElement[] {
  const out: FakeElement[] = [];
  for (const child of root.childNodes) if (child instanceof FakeElement) out.push(child, ...lightDescendants(child));
  return out;
}
function lightTexts(root: FakeElement | FakeShadow): string[] {
  const out: string[] = [];
  for (const child of root.childNodes) {
    if (child instanceof FakeText) out.push(child.nodeValue);
    else if (child instanceof FakeElement) out.push(...lightTexts(child));
  }
  return out;
}
type Child = FakeElement | FakeText;
function el(tag: string, attrs: Record<string, string>, children: Array<Child | string>, shadow?: Array<Child | string>) {
  const node = new FakeElement(tag, attrs);
  const adopt = (parent: FakeElement | FakeShadow, items: Array<Child | string>) => {
    for (const item of items) {
      const child = typeof item === "string" ? new FakeText(item) : item;
      child.parentNode = parent;
      parent.childNodes.push(child);
    }
  };
  adopt(node, children);
  if (shadow) {
    node.shadowRoot = new FakeShadow(node);
    adopt(node.shadowRoot, shadow);
  }
  return node;
}
const slotted = <T extends Child>(node: T): T => {
  node.assignedSlot = {};
  return node;
};

function runWait(body: FakeElement, text: string) {
  const document = {
    body,
    documentElement: body,
    visibilityState: "hidden",
    querySelectorAll: (selector: string) => body.querySelectorAll(selector),
    createTreeWalker: (root: FakeElement) => {
      const texts: FakeText[] = [];
      const walk = (node: FakeElement | FakeShadow) => {
        for (const child of node.childNodes) {
          if (child instanceof FakeText) texts.push(child);
          else if (child instanceof FakeElement) walk(child);
        }
      };
      walk(root);
      let i = 0;
      return { nextNode: () => texts[i++] ?? null };
    },
  };
  const getComputedStyle = () => ({ display: "block", visibility: "visible", getPropertyValue: () => "" });
  class MutationObserver {
    observe() {}
    disconnect() {}
  }
  const run = new Function("document", "NodeFilter", "getComputedStyle", "MutationObserver", `return ${pageWaitExpression({ text, timeoutMs: 0 })};`);
  return run(document, { SHOW_TEXT: 4 }, getComputedStyle, MutationObserver) as Promise<{ met: boolean; reason?: string }>;
}

describe("in-page text wait reads open shadow roots", () => {
  const page = () =>
    el("BODY", {}, [
      el("H1", {}, ["Top"]),
      el("OUTER-CARD", {}, [slotted(el("SPAN", {}, ["slotted light"])), el("SPAN", {}, ["unslotted light"])], [
        el("DIV", {}, ["Outer shadow"]),
        el("INNER-CARD", {}, [], [el("P", {}, ["Deep shadow text"]), el("BUTTON", { "aria-label": "Deep action" }, [])]),
      ]),
    ]);

  it("finds text in nested open shadow roots and slotted light children", async () => {
    for (const text of ["Top", "Outer shadow", "Deep shadow text", "slotted light", "Deep action"]) {
      expect(await runWait(page(), text), text).toMatchObject({ met: true });
    }
  });

  it("does not count unslotted light children of a shadow host or absent text", async () => {
    expect(await runWait(page(), "unslotted light")).toMatchObject({ met: false, reason: "text_not_found" });
    expect(await runWait(page(), "Nope")).toMatchObject({ met: false, reason: "text_not_found" });
  });

  it("still finds plain light-DOM text on a page without shadow roots", async () => {
    expect(await runWait(el("BODY", {}, [el("P", {}, ["Saved"])]), "Saved")).toMatchObject({ met: true });
  });
});
