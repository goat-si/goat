import { createHash } from "node:crypto";
import { readdirSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

import {
  DOM_SETTLE_FUNCTION,
  FIXED_PASSWORD_MASK,
  PASSWORD_VALUE_MASK,
  isBlockedBrowserHost,
  maskPasswordBullets,
  redactAxTreePasswords,
  redactCookieValues,
  scrubCdpPayload,
} from "../index.ts";

const here = dirname(fileURLToPath(import.meta.url));
const srcRoot = resolve(here, "..");
const repoRoot = resolve(srcRoot, "../../..");
const pageScriptsDir = join(srcRoot, "page-scripts");
const rustJsDir = join(repoRoot, "crates", "goat2-host-screen", "src", "direct_cdp", "js");

function sha256(buf: Buffer): string {
  return createHash("sha256").update(buf).digest("hex");
}

function collectTsFiles(dir: string): string[] {
  const out: string[] = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    if (entry.name === "__tests__") {
      continue;
    }
    const full = join(dir, entry.name);
    if (entry.isDirectory()) {
      out.push(...collectTsFiles(full));
    } else if (entry.name.endsWith(".ts")) {
      out.push(full);
    }
  }
  return out;
}

describe("@goat2/browser-core", () => {
  it("keeps 100% SHA-256 byte parity across all 15 direct_cdp/js page scripts", () => {
    const srcFiles = readdirSync(pageScriptsDir)
      .filter((f) => f.endsWith(".js"))
      .sort();
    const rustFiles = readdirSync(rustJsDir)
      .filter((f) => f.endsWith(".js"))
      .sort();
    expect(srcFiles).toHaveLength(15);
    expect(srcFiles).toEqual(rustFiles);
    for (const file of srcFiles) {
      expect(sha256(readFileSync(join(pageScriptsDir, file)))).toBe(
        sha256(readFileSync(join(rustJsDir, file))),
      );
    }
  });

  it("gives the desktop and the direct engine the same dom_settle script", () => {
    expect(DOM_SETTLE_FUNCTION).toBe(readFileSync(join(pageScriptsDir, "dom_settle.js"), "utf8"));
    expect(DOM_SETTLE_FUNCTION).toBe(readFileSync(join(rustJsDir, "dom_settle.js"), "utf8"));
  });

  it("settles a hidden page from its quiet time alone, because it draws no frames", async () => {
    let frames = 0;
    let watching = false;
    class Observer {
      observe() { watching = true; }
      disconnect() { watching = false; }
      takeRecords() { return []; }
    }
    const settle = (visibilityState: string) => {
      const page = { readyState: "complete", visibilityState, nodeType: 9, createTreeWalker: () => ({ nextNode: () => null }) };
      const build = new Function("document", "MutationObserver", "requestAnimationFrame", "cancelAnimationFrame", `return ${DOM_SETTLE_FUNCTION};`);
      return build(page, Observer, () => (frames += 1), () => undefined)({ quietMs: 20, noisyCeilingMs: 600, timeoutMs: 1_500 }) as Promise<unknown>;
    };
    expect(await settle("hidden")).toEqual({ status: "settled", mutations: 0 });
    expect(frames).toBe(0);
    // A visible page asks for a frame, and one that never comes does not hold the answer back.
    expect(await settle("visible")).toEqual({ status: "settled", mutations: 0 });
    expect(frames).toBe(1);
    expect(watching).toBe(false);
  });

  it("contains zero electron or node:fs runtime imports in src/", () => {
    const files = collectTsFiles(srcRoot);
    expect(files.length).toBeGreaterThanOrEqual(10);
    for (const file of files) {
      const text = readFileSync(file, "utf8");
      expect(text).not.toMatch(/from\s+["']electron["']/);
      expect(text).not.toMatch(/from\s+["']node:fs["']/);
    }
  });

  it("applies fixed 8-character password bullet masking across AX trees", () => {
    expect(FIXED_PASSWORD_MASK.length).toBe(8);
    expect(maskPasswordBullets("••")).toBe(FIXED_PASSWORD_MASK);
    expect(maskPasswordBullets("•••")).toBe(FIXED_PASSWORD_MASK);
    expect(maskPasswordBullets("\u25CF".repeat(20))).toBe(FIXED_PASSWORD_MASK);
    // Single bullets in ordinary page text must not be corrupted.
    expect(maskPasswordBullets("Home • Docs")).toBe("Home • Docs");
    expect(maskPasswordBullets("3 min read • Dec 11")).toBe("3 min read • Dec 11");
    expect(maskPasswordBullets("● Live")).toBe("● Live");
    // Part 4-2 2.7: every run, mixed glyphs included, becomes the same eight bullets wherever it sits.
    expect(PASSWORD_VALUE_MASK).toBe("\u2022".repeat(8));
    expect(FIXED_PASSWORD_MASK).toBe(PASSWORD_VALUE_MASK);
    expect(maskPasswordBullets("\u2022\u25CF\u25E6\u25A0\u2219")).toBe(PASSWORD_VALUE_MASK);
    expect(maskPasswordBullets(`a${"\u2022".repeat(3)}b${"\u25CF".repeat(30)}c • d`)).toBe(
      `a${PASSWORD_VALUE_MASK}b${PASSWORD_VALUE_MASK}c • d`,
    );
    expect(maskPasswordBullets("\u2022".repeat(100_000))).toBe(PASSWORD_VALUE_MASK);

    const ax = {
      nodes: [
        {
          nodeId: "1",
          value: { type: "string", value: "\u25CF".repeat(14) },
          properties: [{ name: "protected", value: { value: true } }],
        },
        {
          nodeId: "2",
          value: { type: "string", value: "top-secret-pw" },
          properties: [{ name: "protected", value: { value: true } }],
        },
        {
          nodeId: "3",
          value: { type: "string", value: "•" },
          properties: [{ name: "protected", value: { value: true } }],
        },
        {
          nodeId: "4",
          name: { type: "string", value: "Home • Docs" },
          properties: [],
        },
      ],
    };
    redactAxTreePasswords(ax);
    expect(ax.nodes[0]?.value?.value).toBe(FIXED_PASSWORD_MASK);
    expect(ax.nodes[1]?.value?.value).toBe(FIXED_PASSWORD_MASK);
    expect(ax.nodes[2]?.value?.value).toBe(FIXED_PASSWORD_MASK);
    expect(ax.nodes[3]?.name?.value).toBe("Home • Docs");
  });

  it("masks every glyph Chromium uses for hidden passwords, in every AX payload shape", () => {
    // U+2219 matches the desktop observation (ObservationDraftBuilder MASK_GLYPH_RUN).
    for (const glyph of ["\u2022", "\u2219", "\u25A0", "\u25CF", "\u25E6"]) {
      for (const length of [2, 7, 9, 31]) {
        expect(maskPasswordBullets(glyph.repeat(length)), `${glyph} x${length}`).toBe(FIXED_PASSWORD_MASK);
      }
    }
    expect(maskPasswordBullets("a \u2219 b")).toBe("a \u2219 b");
    // Accessibility.getRootAXNode answers { node }, not { nodes }.
    const root = {
      node: {
        nodeId: "1",
        name: { type: "computedString", value: "\u2219".repeat(11) },
        value: { type: "string", value: "hunter2" },
        properties: [{ name: "protected", value: { value: true } }],
      },
    };
    redactAxTreePasswords(root);
    expect(root.node.value.value).toBe(FIXED_PASSWORD_MASK);
    expect(root.node.name.value).toBe(FIXED_PASSWORD_MASK);
    // A protected field holding a one-character password: every glyph run on it becomes the mask.
    const one = {
      nodes: [
        {
          nodeId: "7",
          name: { type: "computedString", value: "\u2022" },
          description: { type: "computedString", value: "Password \u25CF" },
          value: { type: "string", value: "\u2022" },
          properties: [
            { name: "protected", value: { value: true } },
            { name: "valuetext", value: { value: "\u2022" } },
          ],
        },
        { nodeId: "8", name: { type: "computedString", value: "Home \u2022 Docs" }, properties: [] },
      ],
    };
    redactAxTreePasswords(one);
    expect(one.nodes[0]?.name?.value).toBe(FIXED_PASSWORD_MASK);
    expect(one.nodes[0]?.description?.value).toBe(`Password ${FIXED_PASSWORD_MASK}`);
    expect(one.nodes[0]?.properties?.[1]?.value?.value).toBe(FIXED_PASSWORD_MASK);
    expect(one.nodes[1]?.name?.value).toBe("Home \u2022 Docs");
  });

  it("returns a redacted copy of a frozen AX payload without throwing or touching the original", () => {
    const deepFreeze = <T>(value: T): T => {
      if (value && typeof value === "object") {
        for (const child of Object.values(value)) deepFreeze(child);
        Object.freeze(value);
      }
      return value;
    };
    const ax = deepFreeze({
      nodes: [
        {
          nodeId: "1",
          value: { type: "string", value: "\u25CF".repeat(5) },
          properties: [
            { name: "roleDescription", value: { value: "Password field" } },
            { name: "valuetext", value: { value: "\u2022" } },
          ],
        },
        { nodeId: "2", name: { type: "computedString", value: "Home \u2022 Docs" }, properties: [] },
      ],
      node: { nodeId: "3", name: { type: "computedString", value: "\u2022\u2022\u2022" } },
    });
    const out = redactAxTreePasswords(ax);
    expect(out).not.toBe(ax);
    expect(out.nodes[0]?.value?.value).toBe(FIXED_PASSWORD_MASK);
    expect(out.nodes[0]?.properties?.[1]?.value?.value).toBe(FIXED_PASSWORD_MASK);
    // Untouched nodes are shared, never cloned.
    expect(out.nodes[1]).toBe(ax.nodes[1]);
    expect(out.node.name?.value).toBe(FIXED_PASSWORD_MASK);
    expect(ax.nodes[0]?.value?.value).toBe("\u25CF".repeat(5));
    expect(ax.node.name?.value).toBe("\u2022\u2022\u2022");

    // A mutable payload is still masked in place and returned as the same object.
    const mutable = { nodes: [{ value: { value: "\u2022\u2022" }, properties: [] }] };
    expect(redactAxTreePasswords(mutable)).toBe(mutable);
    expect(mutable.nodes[0]?.value?.value).toBe(FIXED_PASSWORD_MASK);
  });

  it("re-exports pure browser policy, CDP scrubbing, and cookie redaction helpers", () => {
    expect(isBlockedBrowserHost("internal.corp.test", ["corp.test"])).toBe(true);
    expect(isBlockedBrowserHost("example.com", ["corp.test"])).toBe(false);
    expect(scrubCdpPayload({ headers: { Authorization: "Bearer super-secret-token" } })).toEqual({
      headers: { Authorization: "[redacted]" },
    });
    expect(
      redactCookieValues("session=secret_cookie_12345", [
        { name: "session", value: "secret_cookie_12345" },
      ]),
    ).toContain("[redacted]");
  });
});
