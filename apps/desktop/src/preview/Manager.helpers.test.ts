// Port of GOAT v1 apps/desktop/src/preview/Manager.helpers.test.ts @ 916b5ccc1b2 on node:test (its
// picture-in-picture case is left out with picture-in-picture), plus v1 previewRefresh.test.ts and
// WebviewPreferences.test.ts, whose helpers slice 1 lifts verbatim.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { previewWindowOpenAction } from "./PopupLifecycle.ts";
import { isPreviewEditingShortcut } from "./previewEditingShortcut.ts";
import { isPreviewRefreshShortcut } from "./previewRefresh.ts";
import { normalizePreviewUrl } from "./previewUrl.ts";
import { PREVIEW_WEBVIEW_PREFERENCES } from "./WebviewPreferences.ts";

describe("isPreviewEditingShortcut", () => {
  const input = (platform: NodeJS.Platform, key: string, overrides: Partial<Electron.Input> = {}) =>
    ({
      type: "keyDown",
      key,
      meta: platform === "darwin",
      control: platform !== "darwin",
      shift: false,
      alt: false,
      ...overrides,
    }) as Electron.Input;

  it("recognizes macOS Paste and Match Style when Option changes the key to a symbol", () => {
    const pasteAndMatchStyle = input("darwin", "◊", { code: "KeyV", alt: true, shift: true });
    assert.equal(isPreviewEditingShortcut(pasteAndMatchStyle, "darwin"), true);
    for (const modifiers of [{ code: "KeyC" }, { alt: false }, { shift: false }, { control: true }]) {
      assert.equal(isPreviewEditingShortcut({ ...pasteAndMatchStyle, ...modifiers }, "darwin"), false);
    }
  });
});

describe("previewWindowOpenAction", () => {
  const details = (overrides: {
    readonly url?: string;
    readonly disposition?: Electron.HandlerDetails["disposition"];
  }) => ({
    url: "https://accounts.google.com/o/oauth2/auth",
    disposition: "new-window" as Electron.HandlerDetails["disposition"],
    ...overrides,
  });

  it("opens a real window for scripted popups so the opener survives", () => {
    assert.equal(previewWindowOpenAction(details({})), "popup");
    assert.equal(previewWindowOpenAction(details({ url: "http://localhost:5173/auth" })), "popup");
  });

  it("keeps a form POST in the original native child", () => {
    // Reopening the URL as a GET would drop the body and destroy the opener.
    const postBody = { data: [], contentType: "application/x-www-form-urlencoded" };
    assert.equal(previewWindowOpenAction({ ...details({ disposition: "foreground-tab" }), postBody }), "popup");
  });

  it("does not hand a window to schemes that cannot be hardened", () => {
    for (const url of ["javascript:alert(1)", "file:///etc/passwd", "vscode://vscode-remote/ssh-remote+box/tmp", "not a url"]) {
      assert.equal(previewWindowOpenAction(details({ url })), "deny");
    }
  });

  it("keeps blank children alive for a later sign-in redirect", () => {
    for (const url of ["about:blank", ""]) {
      for (const disposition of ["new-window", "foreground-tab"] as const) {
        assert.equal(previewWindowOpenAction(details({ url, disposition })), "popup");
      }
    }
  });
});

describe("isPreviewRefreshShortcut", () => {
  for (const [platform, meta, control, expected] of [
    ["darwin", true, false, true],
    ["darwin", false, true, false],
    ["linux", false, true, true],
    ["win32", true, false, false],
  ] as const) {
    it(`uses the platform refresh chord: ${platform} meta=${meta} ctrl=${control}`, () => {
      assert.equal(
        isPreviewRefreshShortcut(
          { type: "keyDown", key: "r", meta, control, shift: false, alt: false } as Electron.Input,
          platform,
        ),
        expected,
      );
    });
  }
});

describe("PREVIEW_WEBVIEW_PREFERENCES", () => {
  const parsed = Object.fromEntries(PREVIEW_WEBVIEW_PREFERENCES.split(",").map((pair) => pair.split("=")));

  it("uses canonical JS-boolean string literals (not yes/no, on/off, 1/0)", () => {
    for (const value of Object.values(parsed)) assert.match(String(value), /^(true|false)$/u);
  });

  it("keeps the page out of the preload's JavaScript world and the renderer sandbox on", () => {
    assert.equal(parsed["contextIsolation"], "true");
    assert.equal(parsed["sandbox"], "true");
    assert.equal(parsed["nodeIntegration"], "false");
  });
});

// GOAT 2: v1 normalizePreviewUrl behaviour navigate relies on (loopback hosts get http, others https).
describe("normalizePreviewUrl", () => {
  it("adds the scheme v1 adds and refuses non-web schemes", () => {
    assert.equal(normalizePreviewUrl("localhost:3200"), "http://localhost:3200/");
    assert.equal(normalizePreviewUrl("app.localhost:3000/x"), "http://app.localhost:3000/x");
    assert.equal(normalizePreviewUrl("example.com"), "https://example.com/");
    assert.equal(normalizePreviewUrl(" https://example.com/a "), "https://example.com/a");
    for (const url of ["", "javascript:alert(1)", "file:///etc/passwd", "data:text/html,hi"]) {
      assert.throws(() => normalizePreviewUrl(url), { _tag: "PreviewUrlNormalizationError" });
    }
  });

  it("omits the underlying parse exception for an invalid address", () => {
    const input = new URL("https://example.com/");
    input.username = "fixture-user";
    input.password = "fixture-password";
    const invalid = input.href.replace(input.hostname, "example.com:bad");
    assert.throws(() => normalizePreviewUrl(invalid), (error: unknown) => {
      return error instanceof Error && error.cause === undefined && !error.message.includes(input.password);
    });
  });

  it("allows valid goat2-local-preview URLs and rejects malformed ones", () => {
    const token = "a1b2c3d4".repeat(6);
    assert.equal(
      normalizePreviewUrl(`goat2-local-preview://${token}/docs/index.html?v=1#top`),
      `goat2-local-preview://${token}/docs/index.html?v=1#top`,
    );
    assert.equal(
      normalizePreviewUrl(`  goat2-local-preview://${token}/report.pdf#page=2  `),
      `goat2-local-preview://${token}/report.pdf#page=2`,
    );
    for (const bad of [
      "goat2-local-preview://short-token/index.html",
      `goat2-local-preview://${"A".repeat(48)}/index.html`,
      `goat2-local-preview://user@${token}/index.html`,
      `goat2-local-preview://user:pass@${token}/index.html`,
      `goat2-local-preview://${token}:8080/index.html`,
      "goat2-local-preview:///etc/passwd",
    ]) {
      assert.throws(() => normalizePreviewUrl(bad), { _tag: "PreviewUrlNormalizationError" });
    }
  });
});
