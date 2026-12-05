import "../../../index.css";
import { createRoot } from "react-dom/client";
import { flushSync } from "react-dom";
import { expect, it } from "vitest";
import { useThreadFindHighlights } from "../../../components/chat/threadFindHighlights";

it("paints find matches only during the active find lifetime", async () => {
  const boundary = document.createElement("div");
  boundary.setAttribute("data-v1", "");
  boundary.style.setProperty("--app-theme-search-match-foreground", "rgb(1, 2, 3)");
  boundary.style.setProperty("--app-theme-search-match-active-background", "rgb(4, 5, 6)");
  boundary.innerHTML = '<div data-timeline-row-id="row"><span data-thread-find-text>hello hello</span></div><div id="mount"></div>';
  document.body.append(boundary);
  const control = document.createElement("style");
  control.textContent = `:where([data-v1]) ::highlight(control-find) {
    color: var(--app-theme-search-match-foreground, oklch(0.216164 0.028283 77.423));
    &:is(.dark, .dark *) { color: var(--app-theme-search-match-foreground, oklch(0.970151 0 0)); }
  }`;
  document.head.append(control);
  const span = boundary.querySelector("span")!;
  const mount = boundary.querySelector("#mount")!;
  const root = createRoot(mount);
  const paint = (name: string, property: "color" | "backgroundColor") =>
    getComputedStyle(span, `::highlight(${name})`)[property];
  function Find({ query }: { query: string }) {
    useThreadFindHighlights({ container: boundary, query, activeRowId: "row", activeOccurrence: 0, onActiveRange: () => {} });
    return null;
  }
  try {
    expect(paint("goat-thread-find-active", "backgroundColor")).toBe("rgba(0, 0, 0, 0)");
    flushSync(() => root.render(<Find query="hello" />));
    await expect.poll(() => CSS.highlights.get("goat-thread-find")?.size).toBe(1);
    expect(CSS.highlights.get("goat-thread-find-active")?.size).toBe(1);
    expect(paint("goat-thread-find", "color")).toBe("rgb(1, 2, 3)");
    expect(paint("goat-thread-find-active", "backgroundColor")).toBe("rgb(4, 5, 6)");
    boundary.style.setProperty("--app-theme-search-match-active-background", "rgb(9, 8, 7)");
    expect(paint("goat-thread-find-active", "backgroundColor")).toBe("rgb(9, 8, 7)");
    boundary.style.removeProperty("--app-theme-search-match-foreground");
    expect(paint("goat-thread-find", "color")).toBe(paint("control-find", "color"));
    document.documentElement.classList.add("dark");
    expect(paint("goat-thread-find", "color")).toBe(paint("control-find", "color"));
    document.documentElement.classList.remove("dark");
    flushSync(() => root.render(<Find query="" />));
    await expect.poll(() => CSS.highlights.has("goat-thread-find")).toBe(false);
    expect(paint("goat-thread-find-active", "backgroundColor")).toBe("rgba(0, 0, 0, 0)");
  } finally {
    root.unmount();
    document.documentElement.classList.remove("dark");
    control.remove();
    boundary.remove();
  }
});

it("retains citation paint until the last comment range closes", async () => {
  const { observeAssistantCitationCommentSource } = await import("../../../components/chat/AssistantCitationSource");
  const boundary = document.createElement("div");
  boundary.setAttribute("data-v1", "");
  boundary.setAttribute("data-v1-portal", "");
  boundary.style.setProperty("--primary", "rgb(20, 40, 60)");
  boundary.innerHTML = '<div><span>hello world</span></div>';
  document.body.append(boundary);
  const source = boundary.querySelector("span")!;
  const makeRange = () => { const r = document.createRange(); r.setStart(source.firstChild!, 0); r.setEnd(source.firstChild!, 5); return r; };
  const citation = { version: 1, environmentId: "e", threadId: "t", messageId: "m", text: "hello", start: 0, end: 5, prefix: "", suffix: " world", comment: "" } as never;
  const paint = () => getComputedStyle(source, "::highlight(goat-assistant-citation-comment)").backgroundColor;
  const stops: (() => void)[] = [];
  try {
    expect(paint()).toBe("rgba(0, 0, 0, 0)");
    stops.push(observeAssistantCitationCommentSource({ anchor: { source, viewport: boundary, range: makeRange() }, citation, onUnavailable: () => {} }));
    stops.push(observeAssistantCitationCommentSource({ anchor: { source, viewport: boundary, range: makeRange() }, citation, onUnavailable: () => {} }));
    expect(CSS.highlights.get("goat-assistant-citation-comment")?.size).toBe(2);
    expect(paint()).not.toBe("rgba(0, 0, 0, 0)");
    stops.shift()!();
    expect(CSS.highlights.get("goat-assistant-citation-comment")?.size).toBe(1);
    expect(paint()).not.toBe("rgba(0, 0, 0, 0)");
    stops.shift()!();
    expect(CSS.highlights.has("goat-assistant-citation-comment")).toBe(false);
    expect(paint()).toBe("rgba(0, 0, 0, 0)");
  } finally {
    stops.forEach((stop) => stop());
    boundary.remove();
  }
});

it("activates and clears the actual citation pulse without closing a comment", async () => {
  const { observeAssistantCitationSource, observeAssistantCitationCommentSource } = await import("../../../components/chat/AssistantCitationSource");
  const boundary = document.createElement("div");
  boundary.setAttribute("data-v1", "");
  boundary.style.setProperty("--primary", "rgb(20, 40, 60)");
  boundary.innerHTML = '<div style="height:200px; overflow:auto"><div tabindex="-1"><span>hello world</span></div></div>';
  document.body.append(boundary);
  const scroll = boundary.firstElementChild as HTMLElement;
  const source = scroll.firstElementChild as HTMLElement;
  const span = source.firstElementChild as HTMLElement;
  const range = document.createRange(); range.setStart(span.firstChild!, 0); range.setEnd(span.firstChild!, 5);
  const citation = { version: 1, environmentId: "e", threadId: "t", messageId: "m", text: "hello", start: 0, end: 5, prefix: "", suffix: " world", comment: "" } as never;
  const commentStop = observeAssistantCitationCommentSource({ anchor: { source, viewport: scroll, range }, citation, onUnavailable: () => {} });
  const state = { indexByKey: () => 0, sizeAtIndex: () => 20, scroll: 0, listenToPosition: () => () => {}, listen: () => () => {} };
  const list = { getScrollableNode: () => scroll, getState: () => state } as never;
  const request = { citation, key: "k", activationRef: { current: { scrolled: true, dismissed: false } }, onComplete: () => {} };
  const stop = observeAssistantCitationSource({ root: source, itemKey: "k", request, list });
  try {
    await expect.poll(() => CSS.highlights.has("goat-assistant-citation")).toBe(true);
    expect(CSS.highlights.get("goat-assistant-citation")?.size).toBe(1);
    source.style.setProperty("--assistant-citation-highlight-opacity", "0.45");
    expect(getComputedStyle(span, "::highlight(goat-assistant-citation)").backgroundColor).not.toBe("rgba(0, 0, 0, 0)");
    stop?.();
    expect(CSS.highlights.has("goat-assistant-citation")).toBe(false);
    expect(CSS.highlights.has("goat-assistant-citation-comment")).toBe(true);
    expect(getComputedStyle(span, "::highlight(goat-assistant-citation-comment)").backgroundColor).not.toBe("rgba(0, 0, 0, 0)");
    commentStop();
    expect(getComputedStyle(span, "::highlight(goat-assistant-citation)").backgroundColor).toBe("rgba(0, 0, 0, 0)");
  } finally { stop?.(); commentStop(); boundary.remove(); }
});

it("does not activate highlight styles in a neighboring v1 boundary", async () => {
  const { observeAssistantCitationCommentSource } = await import("../../../components/chat/AssistantCitationSource");
  const a = document.createElement("div"); const b = document.createElement("div");
  for (const el of [a, b]) { el.setAttribute("data-v1", ""); el.style.setProperty("--primary", "red"); el.innerHTML = "<span>hello</span>"; document.body.append(el); }
  const source = a.querySelector("span")!; const other = b.querySelector("span")!;
  const range = document.createRange(); range.selectNodeContents(source);
  const citation = { version: 1, environmentId: "e", threadId: "t", messageId: "m", text: "hello", start: 0, end: 5, prefix: "", suffix: "", comment: "" } as never;
  const stop = observeAssistantCitationCommentSource({ anchor: { source, viewport: a, range }, citation, onUnavailable: () => {} });
  try {
    expect(getComputedStyle(source, "::highlight(goat-assistant-citation-comment)").backgroundColor).not.toBe("rgba(0, 0, 0, 0)");
    expect(getComputedStyle(other, "::highlight(goat-assistant-citation-comment)").backgroundColor).toBe("rgba(0, 0, 0, 0)");
  } finally { stop(); a.remove(); b.remove(); }
});

it("registers a comment in its owning document and cleans it on disposal", async () => {
  const { observeAssistantCitationCommentSource } = await import("../../../components/chat/AssistantCitationSource");
  const frame = document.createElement("iframe"); document.body.append(frame);
  const doc = frame.contentDocument!; const view = frame.contentWindow!;
  doc.body.innerHTML = '<div data-v1><span>hello</span></div>';
  const boundary = doc.querySelector("div")!; const source = doc.querySelector("span")!;
  const range = doc.createRange(); range.selectNodeContents(source);
  const citation = { version: 1, environmentId: "e", threadId: "t", messageId: "m", text: "hello", start: 0, end: 5, prefix: "", suffix: "", comment: "" } as never;
  const stop = observeAssistantCitationCommentSource({ anchor: { source, viewport: boundary, range }, citation, onUnavailable: () => {} });
  try {
    expect(view.CSS.highlights.get("goat-assistant-citation-comment")?.size).toBe(1);
    expect(CSS.highlights.has("goat-assistant-citation-comment")).toBe(false);
    expect(boundary.hasAttribute("data-goat-citation-highlight-active")).toBe(true);
    stop();
    expect(view.CSS.highlights.has("goat-assistant-citation-comment")).toBe(false);
    expect(boundary.hasAttribute("data-goat-citation-highlight-active")).toBe(false);
  } finally { stop(); frame.remove(); }
});

it.each([true, false])("restores a detached citation with custom highlight support %s", async (supported) => {
  const { observeAssistantCitationSource } = await import("../../../components/chat/AssistantCitationSource");
  const frame = document.createElement("iframe");
  document.body.append(frame);
  const doc = frame.contentDocument!;
  const view = doc.defaultView!;
  if (!supported) Object.defineProperty(view.CSS, "highlights", { configurable: true, value: undefined });
  doc.body.innerHTML = '<input aria-label="typing"><div data-v1><div style="height:100px;overflow:auto"><div tabindex="-1">hello world</div></div></div>';
  const input = doc.querySelector("input")!;
  const boundary = doc.querySelector<HTMLElement>("[data-v1]")!;
  const scroll = boundary.firstElementChild as HTMLElement;
  const source = scroll.firstElementChild as HTMLElement;
  input.focus();
  const citation = { version: 1, environmentId: "e", threadId: "t", messageId: "m", text: "hello", start: 0, end: 5, prefix: "", suffix: " world", comment: "" } as never;
  const state = { indexByKey: () => 0, sizeAtIndex: () => 20, scroll: 0, listenToPosition: () => () => {}, listen: () => () => {} };
  const list = { getScrollableNode: () => scroll, getState: () => state } as never;
  const request = { citation, key: "m", activationRef: { current: { scrolled: false, dismissed: false } }, onComplete: () => {} };
  const stop = observeAssistantCitationSource({ root: source, itemKey: "m", request, list });
  try {
    if (supported) {
      await expect.poll(() => view.CSS.highlights.get("goat-assistant-citation")?.size).toBe(1);
      expect(doc.activeElement).toBe(input);
      expect(boundary.hasAttribute("data-goat-citation-highlight-active")).toBe(true);
    } else {
      await expect.poll(() => doc.getSelection()?.toString()).toBe("hello");
      expect(boundary.hasAttribute("data-goat-citation-highlight-active")).toBe(false);
    }
    stop?.();
    expect(boundary.hasAttribute("data-goat-citation-highlight-active")).toBe(false);
    if (supported) expect(view.CSS.highlights.has("goat-assistant-citation")).toBe(false);
    else expect(doc.getSelection()?.rangeCount).toBe(0);
  } finally {
    stop?.();
    frame.remove();
  }
});
