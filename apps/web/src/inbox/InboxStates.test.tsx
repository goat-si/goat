// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import { InboxDetailLoadingSkeleton, humanizeInboxReason } from "./InboxStates.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

afterEach(() => {
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
});

describe("InboxStates and localized workspace file-read errors", () => {
  it("humanizes snake_case slugs while leaving prose untouched", async () => {
    await loadWebLocale("ko");
    expect(humanizeInboxReason("policy_requires_approval")).toBe("Policy requires approval");
    expect(humanizeInboxReason("Running git push to origin/main")).toBe(
      "Running git push to origin/main",
    );
    setWebLocaleForTest("ko");
    expect(humanizeInboxReason("Not connected to the host.")).not.toBe("Not connected to the host.");
  });

  it("renders matched-geometry delayed loading skeleton for Inbox detail", async () => {
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    await act(async () => {
      root.render(<InboxDetailLoadingSkeleton />);
    });
    const el = host.querySelector("[data-inbox-detail-loading]");
    expect(el?.getAttribute("role")).toBe("status");
    expect(el?.getAttribute("aria-busy")).toBe("true");
    expect(el?.querySelector("[data-goat-skeleton-delay]")).not.toBeNull();
    await act(async () => root.unmount());
  });
});
