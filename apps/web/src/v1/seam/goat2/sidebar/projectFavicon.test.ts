import { afterEach, describe, expect, it } from "vitest";
import { findProjectFavicon, PROJECT_FAVICON_CANDIDATES, resetProjectFavicons } from "./projectFavicon.ts";
import { projectMonogram } from "./ThreadListV2Card.tsx";

// A host that serves the listed workspace files and refuses everything else, like workspace_asset_url.
function hostServing(files: readonly string[], projectFile: string | null = null) {
  const asked: string[] = [];
  return {
    asked,
    command: async (frame: { type: string; relativePath?: string }) => {
      if (frame.type === "workspace_read_file") {
        const exists = frame.relativePath === "goat.json" && projectFile !== null;
        return { ok: true as const, value: { workspaceFile: { exists, contents: exists ? projectFile : "" } } };
      }
      asked.push(frame.relativePath ?? "");
      return frame.relativePath && files.includes(frame.relativePath)
        ? { ok: true as const, value: { assetUrl: { relativeUrl: "/api/assets/" + frame.relativePath, expiresAt: Date.now() + 3_600_000 } } }
        : { ok: false as const, error: { code: "not_found", reason: "path_not_file", message: "missing", retryable: false } };
    },
  };
}

describe("project favicon lookup (v1 ProjectFaviconResolver order through the host's asset service)", () => {
  afterEach(() => resetProjectFavicons());

  it("takes the project's own faviconPath first, then v1's well-known files in order", async () => {
    const host = hostServing(["public/favicon.svg", "brand/mark.png"]);
    const found = await findProjectFavicon(host as never, "/repo", "brand/mark.png");
    expect(found?.url).toMatch(/brand\/mark\.png$/);
    expect(host.asked).toEqual(["brand/mark.png"]);
    const second = hostServing(["public/favicon.svg", "assets/logo.png"]);
    expect((await findProjectFavicon(second as never, "/repo", null))?.url).toMatch(/public\/favicon\.svg$/);
    expect(second.asked).toEqual(PROJECT_FAVICON_CANDIDATES.slice(0, PROJECT_FAVICON_CANDIDATES.indexOf("public/favicon.svg") + 1));
  });

  it("tries goat.json's iconPath right after the faviconPath (v1 GoatProjectFileLoader), as GOAT's own repo sets it", async () => {
    const host = hostServing(["assets/dev/blueprint-web-apple-touch-180.png", "favicon.ico"], JSON.stringify({ iconPath: "assets/dev/blueprint-web-apple-touch-180.png" }));
    expect((await findProjectFavicon(host as never, "/repo", null))?.url).toMatch(/blueprint-web-apple-touch-180\.png$/);
    expect(host.asked).toEqual(["assets/dev/blueprint-web-apple-touch-180.png"]);
  });

  it("answers null when the project has no favicon, and never asks for .icns (Chromium cannot draw it)", async () => {
    const host = hostServing([]);
    expect(await findProjectFavicon(host as never, "/repo", null)).toBeNull();
    expect(host.asked).toEqual([...PROJECT_FAVICON_CANDIDATES]);
    expect(host.asked.some((path) => path.endsWith(".icns"))).toBe(false);
  });

  it("falls back to v1 mobile's monogram (lib/projectIcon.ts projectMonogram)", () => {
    expect(projectMonogram("goat")).toBe("GT");
    expect(projectMonogram("ima2")).toBe("I2");
    expect(projectMonogram("Design Board")).toBe("DB");
    expect(projectMonogram("고양이")).toBe("고");
  });
});
