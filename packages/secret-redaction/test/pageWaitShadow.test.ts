import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { pageWaitExpression } from "../src/index.ts";

// The direct-CDP backend (external Chrome) runs its own copy of the wait; both must behave the same.
const DIRECT_CDP_PAGE_WAIT = readFileSync(new URL("../../../crates/goat2-host-screen/src/direct_cdp/js/page_wait.js", import.meta.url), "utf8").trim().replace(/;$/, "");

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
  /** On a SLOT inside a shadow tree: the light nodes assigned to it, in assignment order. */
  readonly assigned: FakeNode[] = [];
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
  // HTMLSlotElement.assignedNodes({ flatten: true }): assigned nodes with nested slots replaced by what they render
  // (their own assigned nodes, else their fallback children); [] for an empty slot, whose children then render.
  assignedNodes(options?: { flatten?: boolean }): FakeNode[] {
    if (this.tagName !== "SLOT") return [];
    if (!options?.flatten) return [...this.assigned];
    const out: FakeNode[] = [];
    for (const node of this.assigned) {
      if (node instanceof FakeElement && node.tagName === "SLOT") {
        const inner = node.assignedNodes({ flatten: true });
        out.push(...(inner.length > 0 ? inner : node.childNodes));
      } else out.push(node);
    }
    return out;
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
// Assigns a light child of a shadow host to a SLOT of its shadow tree, as the browser's slot assignment does.
const slotted = <T extends Child>(node: T, slot: FakeElement): T => {
  node.assignedSlot = slot;
  slot.assigned.push(node);
  return node;
};

type Copy = "desktop" | "direct_cdp";
function runWait(body: FakeElement, text: string, copy: Copy = "desktop") {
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
  const expression = copy === "desktop" ? pageWaitExpression({ text, timeoutMs: 0 }) : `(${DIRECT_CDP_PAGE_WAIT})(${JSON.stringify({ text, timeoutMs: 0 })})`;
  const run = new Function("document", "NodeFilter", "getComputedStyle", "MutationObserver", `return ${expression};`);
  return run(document, { SHOW_TEXT: 4 }, getComputedStyle, MutationObserver) as Promise<{ met: boolean; reason?: string }>;
}

describe.each(["desktop", "direct_cdp"] as const)("in-page text wait reads open shadow roots (%s)", (copy) => {
  const page = () => {
    const slot = el("SLOT", {}, []);
    return el("BODY", {}, [
      el("H1", {}, ["Top"]),
      el("OUTER-CARD", {}, [slotted(el("SPAN", {}, ["slotted light"]), slot), el("SPAN", {}, ["unslotted light"])], [
        el("DIV", {}, ["Outer shadow"]),
        slot,
        el("INNER-CARD", {}, [], [el("P", {}, ["Deep shadow text"]), el("BUTTON", { "aria-label": "Deep action" }, [])]),
      ]),
    ]);
  };

  it("finds text in nested open shadow roots and slotted light children", async () => {
    for (const text of ["Top", "Outer shadow", "Deep shadow text", "slotted light", "Deep action"]) {
      expect(await runWait(page(), text, copy), text).toMatchObject({ met: true });
    }
  });

  it("does not count unslotted light children of a shadow host or absent text", async () => {
    expect(await runWait(page(), "unslotted light", copy)).toMatchObject({ met: false, reason: "text_not_found" });
    expect(await runWait(page(), "Nope", copy)).toMatchObject({ met: false, reason: "text_not_found" });
  });

  it("still finds plain light-DOM text on a page without shadow roots", async () => {
    expect(await runWait(el("BODY", {}, [el("P", {}, ["Saved"])]), "Saved", copy)).toMatchObject({ met: true });
  });

  // Composed (visual) order: a slotted light child renders where its slot sits among the shadow siblings.
  it("reads slotted light text at its slot's place between shadow siblings", async () => {
    const slot = el("SLOT", {}, []);
    const body = el("BODY", {}, [
      el("PRICE-ROW", {}, [slotted(el("SPAN", {}, ["42 USD"]), slot)], [el("DIV", {}, ["Total:"]), slot, el("DIV", {}, ["incl. tax"])]),
    ]);
    expect(await runWait(body, "Total: 42 USD incl. tax", copy)).toMatchObject({ met: true });
    expect(await runWait(body, "Total: incl. tax 42 USD", copy)).toMatchObject({ met: false, reason: "text_not_found" });
  });

  it("orders named slots by their place in the shadow tree, not by light-DOM order", async () => {
    const first = el("SLOT", { name: "first" }, []);
    const second = el("SLOT", { name: "second" }, []);
    const body = el("BODY", {}, [
      el("NAME-CARD", {}, [slotted(el("SPAN", { slot: "second" }, ["Lovelace"]), second), slotted(el("SPAN", { slot: "first" }, ["Ada"]), first)], [
        el("DIV", {}, ["Name:"]),
        first,
        second,
      ]),
    ]);
    expect(await runWait(body, "Name: Ada Lovelace", copy)).toMatchObject({ met: true });
  });

  it("renders an empty slot's fallback and never a filled slot's fallback", async () => {
    const empty = el("SLOT", {}, ["No items"]);
    const filled = el("SLOT", { name: "who" }, ["Anonymous"]);
    const body = el("BODY", {}, [
      el("CART-BOX", {}, [], [el("DIV", {}, ["Cart:"]), empty]),
      el("USER-BOX", {}, [slotted(el("SPAN", { slot: "who" }, ["Grace"]), filled)], [el("DIV", {}, ["User:"]), filled]),
    ]);
    expect(await runWait(body, "Cart: No items", copy)).toMatchObject({ met: true });
    expect(await runWait(body, "User: Grace", copy)).toMatchObject({ met: true });
    expect(await runWait(body, "Anonymous", copy)).toMatchObject({ met: false, reason: "text_not_found" });
  });

  it("follows a slot forwarded into a nested shadow tree (flattened assignment)", async () => {
    const innerSlot = el("SLOT", {}, []);
    const outerSlot = el("SLOT", {}, []);
    const inner = el("INNER-FRAME", {}, [slotted(outerSlot, innerSlot)], [el("DIV", {}, ["Begin"]), innerSlot, el("DIV", {}, ["Finish"])]);
    const body = el("BODY", {}, [el("OUTER-FRAME", {}, [slotted(el("SPAN", {}, ["middle"]), outerSlot)], [inner])]);
    expect(await runWait(body, "Begin middle Finish", copy)).toMatchObject({ met: true });
  });
  it("never counts light text slotted into a credential region of a shadow tree", async () => {
    const slot = el("SLOT", {}, []);
    const body = el("BODY", {}, [
      el("SECRET-BOX", {}, [slotted(el("SPAN", {}, ["hunter2-light"]), slot), slotted(new FakeText("hunter2-direct"), slot)], [
        el("DIV", { role: "textbox", "aria-label": "password" }, [slot]),
      ]),
    ]);
    expect(await runWait(body, "hunter2-light", copy)).toMatchObject({ met: false, reason: "text_not_found" });
    expect(await runWait(body, "hunter2-direct", copy)).toMatchObject({ met: false, reason: "text_not_found" });
  });
});
