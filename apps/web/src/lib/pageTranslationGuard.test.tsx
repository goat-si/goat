// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";

import { guardDomAgainstPageTranslation } from "./pageTranslationGuard.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

// What Chrome's page translator does: swap each text node for <font><font>translation</font></font>.
function translatePage(root: Element): void {
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  const textNodes: Text[] = [];
  while (walker.nextNode()) textNodes.push(walker.currentNode as Text);
  for (const text of textNodes) {
    if (!text.nodeValue?.trim()) continue;
    const outer = document.createElement("font");
    const inner = document.createElement("font");
    inner.textContent = `译:${text.nodeValue}`;
    outer.append(inner);
    text.replaceWith(outer);
  }
}

function Status({ running }: { running: boolean }) {
  return (
    <div>
      {running ? "Working" : <i data-testid="done" />}
      {"for 2s"}
    </div>
  );
}

describe("guardDomAgainstPageTranslation", () => {
  afterEach(() => {
    document.body.innerHTML = "";
  });

  it("keeps React committing after page translation replaced its text nodes", () => {
    guardDomAgainstPageTranslation();
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);

    act(() => {
      root.render(<Status running />);
    });
    translatePage(container);

    // Removing "Working" hits removeChild; placing the icon before "for 2s" hits insertBefore.
    act(() => {
      root.render(<Status running={false} />);
    });
    expect(container.querySelector('[data-testid="done"]')).not.toBeNull();

    act(() => {
      root.render(<Status running />);
    });
    expect(container.querySelector('[data-testid="done"]')).toBeNull();

    act(() => {
      root.unmount();
    });
  });

  it("preserves DOM errors for unrelated invalid element operations", () => {
    guardDomAgainstPageTranslation();
    const parent = document.createElement("div");
    const unrelated = document.createElement("span");
    expect(() => parent.removeChild(unrelated)).toThrow();
    expect(() => parent.insertBefore(document.createElement("b"), unrelated)).toThrow();
  });

  it("is idempotent across repeated invocations", () => {
    guardDomAgainstPageTranslation();
    const removeAfterFirst = Node.prototype.removeChild;
    const insertAfterFirst = Node.prototype.insertBefore;
    guardDomAgainstPageTranslation();
    expect(Node.prototype.removeChild).toBe(removeAfterFirst);
    expect(Node.prototype.insertBefore).toBe(insertAfterFirst);
  });
});
