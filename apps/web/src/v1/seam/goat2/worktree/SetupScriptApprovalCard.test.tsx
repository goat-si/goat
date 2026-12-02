// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../../../../i18n/index.ts";
import {
  isValidSha256Digest,
  SetupScriptApprovalCard,
  type SetupScriptApprovalCardProps,
} from "./SetupScriptApprovalCard.tsx";

const DIGEST_A = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
const DIGEST_B = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

function mountCard(overrides: Partial<SetupScriptApprovalCardProps> = {}) {
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  const onApprove = overrides.onApprove ?? vi.fn();
  const onDeny = overrides.onDeny ?? vi.fn();

  const props: SetupScriptApprovalCardProps = {
    scriptPath: ".goat/setup.sh",
    projectName: "goat-repo",
    worktreeName: "feat/fleet-controls",
    digest: DIGEST_A,
    onApprove,
    onDeny,
    ...overrides,
  };

  act(() => {
    root.render(<SetupScriptApprovalCard {...props} />);
  });

  const unmount = () => {
    act(() => {
      root.unmount();
    });
    container.remove();
  };
  cleanups.push(unmount);

  return { container, onApprove, onDeny, unmount };
}

describe("SetupScriptApprovalCard", () => {
  it("renders first-time approval with script path, target, full SHA-256 digest, preview, and Approve/Deny callbacks", () => {
    const onApprove = vi.fn();
    const onDeny = vi.fn();
    const { container } = mountCard({
      scriptPreview: "#!/usr/bin/env bash\npnpm install --frozen-lockfile\n",
      onApprove,
      onDeny,
    });

    const card = container.querySelector<HTMLElement>("[data-setup-script-approval-card]");
    expect(card).not.toBeNull();
    expect(card?.getAttribute("data-approval-mode")).toBe("first-time");
    expect(card?.textContent).toContain("Approve worktree setup script");
    expect(container.querySelector("[data-setup-script-mismatch-badge]")).toBeNull();
    expect(container.querySelector("[data-setup-script-path]")?.textContent).toBe(".goat/setup.sh");
    expect(container.querySelector("[data-setup-script-target]")?.textContent).toBe("goat-repo · feat/fleet-controls");

    const digestEl = container.querySelector<HTMLElement>("[data-setup-script-digest]");
    expect(digestEl?.textContent).toBe(DIGEST_A);
    expect(digestEl?.style.fontVariantNumeric).toBe("tabular-nums");

    expect(container.querySelector("[data-setup-script-preview]")?.textContent).toContain("pnpm install --frozen-lockfile");

    const approveBtn = container.querySelector<HTMLButtonElement>("[data-setup-script-approve]");
    const denyBtn = container.querySelector<HTMLButtonElement>("[data-setup-script-deny]");
    expect(approveBtn?.type).toBe("button");
    expect(denyBtn?.type).toBe("button");
    expect(approveBtn?.disabled).toBe(false);
    expect(denyBtn?.disabled).toBe(false);

    act(() => {
      approveBtn?.click();
    });
    expect(onApprove).toHaveBeenCalledWith(DIGEST_A);

    act(() => {
      denyBtn?.click();
    });
    expect(onDeny).toHaveBeenCalledTimes(1);
  });

  it("distinguishes digest mismatch clearly when previousApprovedDigest differs from current digest", () => {
    const { container } = mountCard({
      digest: DIGEST_B,
      previousApprovedDigest: DIGEST_A,
    });

    const card = container.querySelector<HTMLElement>("[data-setup-script-approval-card]");
    expect(card?.getAttribute("data-approval-mode")).toBe("mismatch");
    expect(card?.textContent).toContain("Setup script changed");
    expect(container.querySelector("[data-setup-script-mismatch-badge]")?.textContent).toBe("Digest mismatch");
    expect(container.querySelector("[data-setup-script-digest]")?.textContent).toBe(DIGEST_B);
    expect(container.querySelector("[data-setup-script-previous-digest]")?.textContent).toBe(DIGEST_A);
    expect(container.querySelector("[data-setup-script-approve]")?.textContent).toBe("Approve updated script");
  });

  it("disables buttons while busy and exposes error banner with retry enabled", () => {
    const { container: busyContainer } = mountCard({ busy: true });
    const busyCard = busyContainer.querySelector<HTMLElement>("[data-setup-script-approval-card]");
    expect(busyCard?.getAttribute("aria-busy")).toBe("true");
    expect(busyContainer.querySelector<HTMLButtonElement>("[data-setup-script-approve]")?.disabled).toBe(true);
    expect(busyContainer.querySelector<HTMLButtonElement>("[data-setup-script-deny]")?.disabled).toBe(true);
    expect(busyContainer.querySelector<HTMLButtonElement>("[data-setup-script-approve]")?.textContent).toBe("Approving…");

    const onApprove = vi.fn();
    const { container: errContainer } = mountCard({
      error: "Host refused approval: digest mismatch on disk",
      onApprove,
    });
    const alert = errContainer.querySelector<HTMLElement>('[role="alert"][data-setup-script-error]');
    expect(alert?.textContent).toContain("Host refused approval: digest mismatch on disk");

    const retryBtn = errContainer.querySelector<HTMLButtonElement>("[data-setup-script-approve]");
    expect(retryBtn?.disabled).toBe(false);
    act(() => {
      retryBtn?.click();
    });
    expect(onApprove).toHaveBeenCalledWith(DIGEST_A);
  });

  it("copies digest to clipboard and renders localized Korean copy via webT()", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });

    const { container } = mountCard({
      digest: DIGEST_B,
      previousApprovedDigest: DIGEST_A,
    });

    const copyBtn = container.querySelector<HTMLButtonElement>("[data-setup-script-copy-digest]");
    expect(copyBtn?.getAttribute("aria-label")).toBe("Copy SHA-256 digest");

    await act(async () => {
      copyBtn?.click();
      await Promise.resolve();
    });
    expect(writeText).toHaveBeenCalledWith(DIGEST_B);
    expect(copyBtn?.textContent).toBe("Copied");

    act(() => {
      setWebLocaleForTest("ko");
    });
    expect(container.textContent).toContain("설정 스크립트가 바뀌어 다시 승인이 필요해요");
    expect(container.textContent).toContain("해시 불일치");
    expect(container.querySelector("[data-setup-script-approve]")?.textContent).toBe("변경된 스크립트 승인");
    expect(container.querySelector("[data-setup-script-deny]")?.textContent).toBe("거부");
    // No one-sided border-left accent bar.
    expect(container.innerHTML).not.toContain("border-left:");
  });

  it("fails closed on empty or malformed SHA-256 digests and never invokes onApprove", () => {
    const malformed = [
      "",
      "   ",
      "abc123",
      "not-a-sha256",
      "a".repeat(63),
      "a".repeat(65),
      "g".repeat(64),
    ];

    for (const badDigest of malformed) {
      expect(isValidSha256Digest(badDigest)).toBe(false);
      const onApprove = vi.fn();
      const { container, unmount } = mountCard({ digest: badDigest, onApprove });

      const approveBtn = container.querySelector<HTMLButtonElement>("[data-setup-script-approve]");
      expect(approveBtn?.disabled).toBe(true);
      expect(container.querySelector<HTMLButtonElement>("[data-setup-script-copy-digest]")?.disabled).toBe(true);

      const alert = container.querySelector<HTMLElement>('[role="alert"][data-setup-script-invalid-digest]');
      expect(alert).not.toBeNull();
      expect(alert?.textContent).toContain("Invalid SHA-256 digest");

      act(() => {
        approveBtn?.click();
      });
      expect(onApprove).not.toHaveBeenCalled();
      unmount();
    }

    // Valid uppercase hex matches lowercase previousApprovedDigest without false mismatch.
    expect(isValidSha256Digest(DIGEST_A.toUpperCase())).toBe(true);
    const { container } = mountCard({
      digest: DIGEST_A.toUpperCase(),
      previousApprovedDigest: DIGEST_A,
    });
    expect(container.querySelector("[data-setup-script-approval-card]")?.getAttribute("data-approval-mode")).toBe("first-time");
    expect(container.querySelector("[data-setup-script-invalid-digest]")).toBeNull();
  });
});
