// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import { formatWorkspaceFileReadError } from "../files/fileReadError.ts";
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

  it("localizes workspace file read errors across locales while keeping English exact", async () => {
    await Promise.all([loadWebLocale("ko"), loadWebLocale("ja")]);
    setWebLocaleForTest("en");
    expect(formatWorkspaceFileReadError({ reason: "not_found" })).toBe(
      "This file does not exist on this computer.",
    );
    expect(formatWorkspaceFileReadError({ reason: "binary_file" })).toBe(
      "This file is binary and cannot be shown as text.",
    );
    expect(formatWorkspaceFileReadError({ reason: "sensitive_path_blocked" })).toBe(
      "Access to credential and secret files is restricted.",
    );

    setWebLocaleForTest("ko");
    expect(formatWorkspaceFileReadError({ reason: "not_found" })).toBe(
      "이 컴퓨터에 해당 파일이 없습니다.",
    );
    expect(formatWorkspaceFileReadError({ reason: "permission_denied" })).toBe(
      "이 파일을 읽을 권한이 없습니다.",
    );

    setWebLocaleForTest("ja");
    expect(formatWorkspaceFileReadError({ reason: "changed_on_disk" })).toBe(
      "このファイルはディスク上で変更されました。更新して再読み込みしてください。",
    );
  });
});
