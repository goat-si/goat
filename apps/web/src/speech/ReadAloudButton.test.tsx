// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ReadAloudButton } from "./ReadAloudButton.tsx";
import { createReadAloudManager, type ReadAloudUtterance } from "./readAloudManager.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

class FakeUtterance implements ReadAloudUtterance {
  text: string;
  lang = "";
  voice: SpeechSynthesisVoice | null = null;
  rate = 1;
  onstart: (() => void) | null = null;
  onend: (() => void) | null = null;
  onerror: ((event: { readonly error?: string }) => void) | null = null;
  constructor(text: string) {
    this.text = text;
  }
}

let cleanup = () => {};
afterEach(() => {
  cleanup();
  cleanup = () => {};
});

describe("ReadAloudButton", () => {
  it("renders idle -> speaking (with wave indicator & aria-pressed) -> stopped cleanly", () => {
    const spoken: FakeUtterance[] = [];
    const manager = createReadAloudManager({
      getSpeechSynthesis: () => ({
        speak: (u) => {
          spoken.push(u as FakeUtterance);
          u.onstart?.();
        },
        cancel: () => {},
        getVoices: () => [],
      }),
      createUtterance: (text) => new FakeUtterance(text),
    });

    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    cleanup = () => {
      act(() => root.unmount());
      host.remove();
    };

    act(() => {
      root.render(
        <ReadAloudButton
          messageId="msg-1"
          scopeKey="thread-1"
          text={"Hello **world**.\n```ts\nconst x = 1;\n```"}
          streaming={false}
          manager={manager}
        />,
      );
    });

    const btn = host.querySelector("button");
    expect(btn).not.toBeNull();
    expect(btn?.getAttribute("aria-pressed")).toBe("false");
    expect(btn?.getAttribute("data-read-aloud-state")).toBe("idle");
    expect(host.querySelector(".read-aloud-wave")).toBeNull();

    // Click to start speaking
    act(() => {
      btn?.click();
    });
    expect(btn?.getAttribute("aria-pressed")).toBe("true");
    expect(btn?.getAttribute("data-read-aloud-state")).toBe("speaking");
    expect(host.querySelector(".read-aloud-wave")).not.toBeNull();
    expect(spoken[0]?.text).toContain("Hello world.");
    expect(spoken[0]?.text).toContain("Code block in ts omitted.");

    // Click again to stop
    act(() => {
      btn?.click();
    });
    expect(btn?.getAttribute("aria-pressed")).toBe("false");
    expect(btn?.getAttribute("data-read-aloud-state")).toBe("idle");
  });

  it("renders aria-disabled unavailable fallback when speechSynthesis is unsupported", () => {
    const manager = createReadAloudManager({
      getSpeechSynthesis: () => null,
      createUtterance: null,
    });

    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    cleanup = () => {
      act(() => root.unmount());
      host.remove();
    };

    act(() => {
      root.render(
        <ReadAloudButton
          messageId="msg-2"
          scopeKey="thread-1"
          text="Fallback message"
          streaming={false}
          manager={manager}
        />,
      );
    });

    const btn = host.querySelector("button");
    expect(btn).not.toBeNull();
    expect(btn?.getAttribute("aria-disabled")).toBe("true");
    expect(btn?.getAttribute("data-read-aloud-state")).toBe("unavailable");
  });

  it("returns null while streaming or when text has no speakable content", () => {
    const manager = createReadAloudManager({
      getSpeechSynthesis: () => ({ speak: vi.fn(), cancel: vi.fn(), getVoices: () => [] }),
      createUtterance: (text) => new FakeUtterance(text),
    });

    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    cleanup = () => {
      act(() => root.unmount());
      host.remove();
    };

    act(() => {
      root.render(
        <ReadAloudButton
          messageId="msg-3"
          scopeKey="thread-1"
          text="Streaming..."
          streaming
          manager={manager}
        />,
      );
    });
    expect(host.querySelector("button")).toBeNull();

    act(() => {
      root.render(
        <ReadAloudButton
          messageId="msg-4"
          scopeKey="thread-1"
          text="   <!-- empty -->   "
          streaming={false}
          manager={manager}
        />,
      );
    });
    expect(host.querySelector("button")).toBeNull();
  });

  it("renders a distinct error icon and live alert on synthesis failure, and recovers on retry", () => {
    const spoken: FakeUtterance[] = [];
    const manager = createReadAloudManager({
      getSpeechSynthesis: () => ({
        speak: (u) => {
          spoken.push(u as FakeUtterance);
          u.onstart?.();
        },
        cancel: () => {},
        getVoices: () => [],
      }),
      createUtterance: (text) => new FakeUtterance(text),
    });

    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    cleanup = () => {
      act(() => root.unmount());
      host.remove();
    };

    act(() => {
      root.render(
        <ReadAloudButton
          messageId="msg-err"
          scopeKey="thread-1"
          text="Failure recovery test"
          streaming={false}
          manager={manager}
        />,
      );
    });

    const btn = host.querySelector("button")!;
    act(() => btn.click());
    act(() => spoken.at(-1)?.onerror?.({ error: "synthesis-failed" }));

    expect(btn.getAttribute("data-read-aloud-state")).toBe("error");
    expect(host.querySelector('[role="alert"]')?.textContent).toBe("Could not read this response aloud");

    // Clicking again retries cleanly and clears the alert
    act(() => btn.click());
    expect(btn.getAttribute("data-read-aloud-state")).toBe("speaking");
    expect(host.querySelector('[role="alert"]')).toBeNull();
  });
});
