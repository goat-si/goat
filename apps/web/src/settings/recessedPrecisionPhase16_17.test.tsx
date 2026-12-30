// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { InboxDetail } from "../inbox/InboxDecisionDetail";
import { setGoat2InboxSource } from "../inbox/source";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

afterEach(() => {
  document.body.innerHTML = "";
  setGoat2InboxSource({ connected: true, waiting: [], unwatched: [], cards: {}, threads: {} });
});

describe("InboxDetail offline state", () => {
  it("renders a UX-STATE-01 offline state in InboxDetail when disconnected", () => {
    setGoat2InboxSource({ connected: false, waiting: [], unwatched: [], cards: {}, threads: {} });
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    act(() => {
      root.render(
        <InboxDetail
          selectedKey={null}
          onSelectKey={() => {}}
          query=""
          filter="all"
          onOpenThread={() => {}}
        />,
      );
    });
    const offline = host.querySelector('[data-inbox-offline]');
    expect(offline).not.toBeNull();
    expect(host.querySelector('[data-inbox-empty]')).toBeNull();
    act(() => root.unmount());
  });
});
