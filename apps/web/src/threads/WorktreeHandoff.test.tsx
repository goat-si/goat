// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { WorktreeHandoff } from "./WorktreeHandoff";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

it("hands a thread to a managed worktree and shows an owner refusal", async () => {
  const handoff = { worktreePath: "/repo/topic", branch: "feature", baseRef: "main", startedFromOrigin: false, setupScript: { status: "no-script" }, continuation: { status: "not-requested" }, note: null };
  const command = vi.fn().mockResolvedValueOnce({ ok: false, error: { message: "Update GOAT 2 on Studio" } }).mockResolvedValueOnce({ ok: true, value: { worktreeHandoff: handoff } });
  const onComplete = vi.fn();
  const node = document.createElement("div"); document.body.append(node);
  const root = createRoot(node);
  try {
    await act(async () => root.render(<WorktreeHandoff threadId="remote-key" command={command} onComplete={onComplete} />));
    const input = node.querySelector("input")!;
    await act(async () => { const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!; setter.call(input, "feature"); input.dispatchEvent(new Event("input", { bubbles: true })); });
    const form = node.querySelector("form")!;
    await act(async () => form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })));
    expect(node.textContent).toContain("Update GOAT 2 on Studio");
    expect(command).toHaveBeenCalledWith({ type: "handoff_worktree", threadId: "remote-key", branch: "feature" });
    await act(async () => form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })));
    expect(onComplete).toHaveBeenCalledWith(handoff);
  } finally { await act(async () => root.unmount()); node.remove(); }
});

it("renders the handoff controls in the selected language", async () => {
  await loadWebLocale("ko"); setWebLocaleForTest("ko");
  const node = document.createElement("div"); document.body.append(node); const root = createRoot(node);
  try {
    await act(async () => root.render(<WorktreeHandoff threadId="t" command={async () => ({ ok: true })} onComplete={() => {}} />));
    expect(node.textContent).toContain("이 스레드의 워크트리 만들기");
    expect(node.textContent).toContain("새 브랜치");
  } finally { await act(async () => root.unmount()); node.remove(); setWebLocaleForTest(null); }
});
