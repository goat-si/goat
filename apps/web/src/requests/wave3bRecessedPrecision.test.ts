// Wave 3B Recessed Precision invariants guard across the 7 secondary web surface groups.
import fs from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";

const SRC_ROOT = path.resolve(import.meta.dirname, "..");

function readSrc(relPath: string): string {
  return fs.readFileSync(path.join(SRC_ROOT, relPath), "utf8");
}

describe("Recessed Precision Wave 3B secondary surface invariants", () => {
  it("removes default backdrop-blur and surface-glass across browser, preview-sessions, files, and usage overlays", () => {
    const files = [
      "browser/BrowserPermissionDock.tsx",
      "browser/BrowserPromptDock.tsx",
      "browser/BrowserFindBar.tsx",
      "browser/BrowserDeviceToolbar.tsx",
      "browser/BrowserEnginePill.tsx",
      "browser/ZoomIndicator.tsx",
      "browser/HostedBrowserWebview.tsx",
      "preview-sessions/PreviewSessionStack.tsx",
      "preview-sessions/PreviewSessionPicture.tsx",
      "preview-sessions/DevicePreviewCard.tsx",
      "components/files/VirtualTablePreview.tsx",
      "usage/UsageDailyChart.tsx",
      "components/usage/UsageProviderChart.tsx",
    ];
    for (const file of files) {
      const source = readSrc(file);
      expect(source, `${file} must not use backdrop-blur`).not.toMatch(/backdrop-blur/);
      expect(source, `${file} must not use surface-glass`).not.toMatch(/\bsurface-glass\b/);
    }
  });

  it("enforces the >= 12px typography floor across touched CSS and TSX surfaces", () => {
    const tsxFiles = [
      "browser/BrowserPermissionDock.tsx",
      "browser/BrowserPromptDock.tsx",
      "browser/BrowserFindBar.tsx",
      "browser/BrowserDeviceToolbar.tsx",
      "browser/BrowserDownloadPill.tsx",
      "browser/HostedBrowserWebview.tsx",
      "preview-sessions/PreviewSessionPicture.tsx",
      "components/files/AudioPreview.tsx",
      "components/files/InlineAudioPreview.tsx",
      "components/files/FilePreviewPanel.tsx",
      "components/files/fileSurfaceChrome.tsx",
      "components/usage/UsageProviderChart.tsx",
      "forge/V1PullRequestsSurface.tsx",
      "forge/V1PullRequestsRow.tsx",
      "forge/V1PullRequestDetailHeader.tsx",
      "forge/V1PullRequestDetailSurface.tsx",
      "forge/pullRequestPresentation.tsx",
      "forge/PrAssignees.tsx",
      "forge/GitActionButtonContent.tsx",
      "forge/V1GitActionsControl.tsx",
      "hosted/MobileLiteWorkspace.tsx",
      "onboarding/OnboardingJoinPeer.tsx",
      "components/chat/guestMessageStyle.tsx",
      "requests/CodeCellApprovalContext.tsx",
    ];
    for (const file of tsxFiles) {
      const source = readSrc(file);
      expect(source, `${file} must not use text-2xs/3xs/4xs/5xs`).not.toMatch(/\btext-[2345]xs\b/);
      expect(source, `${file} must not use text-[<12px]`).not.toMatch(/text-\[(?:8|9|10|11|11\.5)px\]/);
      expect(source, `${file} must not use inline fontSize < 12`).not.toMatch(/fontSize:\s*(?:8|9|10|11|11\.5)\b/);
    }

    const cssFiles = ["artifacts/artifacts.css", "files/fileMarkdownWysiwyg.css", "pulls/pulls.css"];
    for (const file of cssFiles) {
      const source = readSrc(file);
      expect(source, `${file} must not use font-size < 12px`).not.toMatch(
        /font-size:\s*(?:8|9|10|11|11\.5)px/,
      );
      expect(source, `${file} must not use 0.6875rem`).not.toMatch(/font-size:\s*0\.6875rem/);
    }
  });

  it("removes side accent stripes in CodeCellApprovalContext and box-shadow transitions in pulls.css / ZoomIndicator", () => {
    const approval = readSrc("requests/CodeCellApprovalContext.tsx");
    expect(approval).not.toMatch(/borderLeft/);
    expect(approval).toContain("--surface-code-well");
    expect(approval).toContain("data-code-cell-warning-badge");

    const pullsCss = readSrc("pulls/pulls.css");
    expect(pullsCss).not.toMatch(/transition:[^;]*box-shadow/);

    const zoom = readSrc("browser/ZoomIndicator.tsx");
    expect(zoom).not.toContain("transition-all");
    expect(zoom).toContain("transition-[opacity,translate,visibility]");

    const picture = readSrc("preview-sessions/PreviewSessionPicture.tsx");
    expect(picture).not.toContain("bg-background/85");

    const stack = readSrc("preview-sessions/PreviewSessionStack.tsx");
    expect(stack).toContain("hover:bg-(--danger-fill) hover:text-(--fg-on-danger)");
    expect(stack).not.toContain("hover:text-destructive-foreground");
  });

  it("gates AudioPreview and PreviewSessionStack animations with observeVisibleAnimation", () => {
    const audio = readSrc("components/files/AudioPreview.tsx");
    expect(audio).toContain("observeVisibleAnimation");
    expect(audio).toContain("motion-safe:visible-animate-spin");

    const stack = readSrc("preview-sessions/PreviewSessionStack.tsx");
    expect(stack).toContain("observeVisibleAnimation");
    expect(stack).toContain("motion-safe:animate-status-pulse");
    expect(stack).not.toContain("bg-emerald-500");
  });
});
