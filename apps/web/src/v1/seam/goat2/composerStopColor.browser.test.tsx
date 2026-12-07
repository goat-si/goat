import "../../../app.css";
import "../../index.css";
import "../v1-entry.css";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { V1Boundary } from "../V1Boundary";
import { V1I18n } from "./i18n";
import { ComposerPrimaryActions } from "../../components/chat/ComposerPrimaryActions";

for (const theme of ["light", "dark"] as const) it(`renders the lifted stop action in primary ink with its icon in ${theme}`, async () => {
  document.documentElement.classList.toggle("dark", theme === "dark");
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  try {
    root.render(<V1I18n><V1Boundary><ComposerPrimaryActions compact={false} canOperateThread pendingAction={null} isRunning canInterrupt showPlanFollowUpPrompt={false} promptHasText={false} isSendBusy={false} sendDisabledReason={null} isConnecting={false} isEnvironmentUnavailable={false} isPreparingWorktree={false} hasSendableContent={false} onPreviousPendingQuestion={() => {}} onInterrupt={() => {}} onImplementPlanInNewThread={() => {}} /></V1Boundary></V1I18n>);
    await vi.waitFor(() => expect(host.querySelector('button[aria-label="Stop generation"]')).not.toBeNull());
    const button = host.querySelector<HTMLButtonElement>('button[aria-label="Stop generation"]')!;
    const sample = document.createElement("span"); sample.style.color = "var(--fg-primary)"; button.append(sample);
    expect(getComputedStyle(button).backgroundColor).toBe(getComputedStyle(sample).color);
    expect(button.querySelector("svg")).not.toBeNull();
  } finally { root.unmount(); host.remove(); document.documentElement.classList.remove("dark"); }
});
