import "../../../../app.css";
import { useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import type { PullRequestWatchPolicy } from "@goat2/contracts-rs";
import { DEFAULT_WATCH_POLICY, PullRequestWatchPolicyCard } from "../../../../settings/PullRequestWatchPolicyCard.tsx";

let root: Root | undefined;
let mount: HTMLElement | undefined;
afterEach(() => { root?.unmount(); mount?.remove(); root = undefined; mount = undefined; });

it("changes watch event modes, bot allowlist and idle limit", async () => {
  const save = vi.fn();
  function Harness() {
    const [value, setValue] = useState<PullRequestWatchPolicy>(DEFAULT_WATCH_POLICY);
    return <PullRequestWatchPolicyCard value={value} disabled={false} error={null} save={(next) => { save(next); setValue(next); }} />;
  }
  mount = document.createElement("div"); document.body.append(mount); root = createRoot(mount); root.render(<Harness />);
  await page.getByLabelText("Failed checks").selectOptions("keep_as_context");
  expect(save).toHaveBeenLastCalledWith(expect.objectContaining({ checksFailed: "keep_as_context" }));
  await page.getByLabelText("Bot comments").selectOptions("react");
  expect(save).toHaveBeenLastCalledWith(expect.objectContaining({ botRemarks: "react" }));
  await page.getByLabelText("Allowed bots").fill("review-bot, build[bot]");
  await page.getByLabelText("Conflict idle limit (days)").click();
  expect(save).toHaveBeenLastCalledWith(expect.objectContaining({ allowedBotLogins: ["review-bot", "build[bot]"] }));
  await page.getByLabelText("Conflict idle limit (days)").fill("7");
  await page.getByLabelText("Failed checks").click();
  expect(save).toHaveBeenLastCalledWith(expect.objectContaining({ conflictMaxIdleDays: 7 }));
});
