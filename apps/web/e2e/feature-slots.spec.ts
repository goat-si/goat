// P15-10 evidence: the bot inspector (thread.sidePanel) and Media Studio (thread.stage) render through their feature
// slots in the app on the fake host, light and dark. The page fetched the slot host and each feature's own module, so
// the panel and the page came through FeatureSlot, the generated index and the feature's load().
import { deflateSync } from "node:zlib";
import { expect, test, type Page } from "@playwright/test";

const HOST = "http://127.0.0.1:41234";

/** A small solid PNG (one IDAT, no filter) for the fake media library. */
function png(width: number, height: number, [r, g, b]: readonly [number, number, number]): Buffer {
  const crcTable = Array.from({ length: 256 }, (_, n) => {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    return c >>> 0;
  });
  const crc = (bytes: Buffer) => {
    let c = 0xffffffff;
    for (const byte of bytes) c = (crcTable[(c ^ byte) & 0xff] ?? 0) ^ (c >>> 8);
    return (c ^ 0xffffffff) >>> 0;
  };
  const chunk = (type: string, data: Buffer) => {
    const head = Buffer.alloc(4);
    head.writeUInt32BE(data.length);
    const body = Buffer.concat([Buffer.from(type, "ascii"), data]);
    const tail = Buffer.alloc(4);
    tail.writeUInt32BE(crc(body));
    return Buffer.concat([head, body, tail]);
  };
  const header = Buffer.alloc(13);
  header.writeUInt32BE(width, 0);
  header.writeUInt32BE(height, 4);
  header.set([8, 2, 0, 0, 0], 8);
  const row = Buffer.concat([Buffer.from([0]), Buffer.from(Array.from({ length: width }, () => [r, g, b]).flat())]);
  const pixels = Buffer.concat(Array.from({ length: height }, () => row));
  return Buffer.concat([Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), chunk("IHDR", header), chunk("IDAT", deflateSync(pixels)), chunk("IEND", Buffer.alloc(0))]);
}

const COLORS: ReadonlyArray<readonly [number, number, number]> = [[96, 112, 140], [140, 104, 92], [92, 128, 108], [128, 116, 88], [112, 96, 132], [84, 120, 132]];
const SHAPES: ReadonlyArray<readonly [number, number, string]> = [[1536, 1024, "3:2"], [1024, 1536, "2:3"], [1024, 1024, "1:1"], [1600, 900, "16:9"], [1200, 1500, "4:5"], [1500, 1000, "3:2"]];
const ITEMS = SHAPES.map(([width, height, aspectRatio], i) => ({
  id: "ml_" + String(i).padStart(32, "0"), kind: "image", operation: "generate_image", origin: "studio", provider: "openai", model: "img-1",
  prompt: "Sample " + i, aspectRatio, width, height, mimeType: "image/png", sizeBytes: 1, sha256: "x", createdAtMs: 1_700_000_000_000 - i,
  saved: i === 1, inputPath: "/x/" + i + ".png", fileName: "goat-image-" + i + ".png",
  url: HOST + "/api/media-gen/file/" + i + ".png", thumbUrl: HOST + "/api/media-gen/file/" + i + ".png", urlsExpireAtMs: Date.now() + 3_600_000,
}));
const MODEL = { kind: "image", operations: ["generate_image", "edit_image"], configured: true, maxReferenceImages: 4, supportsTransparentBackground: true, supportsMask: false, supportsSvg: false, supportsFirstFrame: false, supportsLastFrame: false, maxKeyframes: 0, supportsAudio: false, supportsVideoEdit: false, supportsVideoExtend: false, aspectRatios: ["1:1", "16:9", "9:16", "4:5", "3:2"], resolutions: [], durationsSeconds: [] };
const CAPABILITIES = {
  models: [
    { ...MODEL, provider: "codex_cli", modelId: "codex-cli-image", displayName: "Codex CLI Image", routeKind: "byos_cli", routeDetail: "codex CLI" },
    { ...MODEL, provider: "openai", modelId: "gpt-image-2.6-sunburst", displayName: "GPT Image 2.6", routeKind: "byok", routeDetail: "OPENAI_API_KEY", requiredSecretName: "OPENAI_API_KEY" },
  ],
  providers: [
    { provider: "codex_cli", displayName: "Codex (ChatGPT)", routeKind: "byos_cli", detected: true, enabled: true, ready: true, hasStoredKey: false, routeDetail: "codex CLI" },
    { provider: "openai", displayName: "OpenAI", routeKind: "byok", detected: true, enabled: true, ready: true, secretName: "OPENAI_API_KEY", hasStoredKey: true, routeDetail: "OPENAI_API_KEY" },
  ],
};

async function serveMediaApi(page: Page) {
  await page.route(HOST + "/api/media-gen/**", async (route) => {
    const url = new URL(route.request().url());
    const file = /\/api\/media-gen\/file\/(\d+)\.png$/.exec(url.pathname);
    if (file) {
      const i = Number(file[1]);
      const [w, h] = SHAPES[i] ?? [64, 64];
      return route.fulfill({ status: 200, contentType: "image/png", body: png(Math.round(w / 16), Math.round(h / 16), COLORS[i] ?? [100, 100, 100]) });
    }
    if (url.pathname.endsWith("/capabilities")) return route.fulfill({ status: 200, json: CAPABILITIES });
    if (url.pathname.endsWith("/library")) return route.fulfill({ status: 200, json: { items: ITEMS, total: ITEMS.length } });
    return route.fulfill({ status: 200, json: {} });
  });
}

/** Records the module paths the page asks the dev server for (each source module is its own request in dev). */
function recordModules(page: Page): Set<string> {
  const paths = new Set<string>();
  page.on("request", (request) => paths.add(new URL(request.url()).pathname));
  return paths;
}

for (const scheme of ["light", "dark"] as const) {
  test(`${scheme}: the bot inspector renders through the thread.sidePanel slot`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme });
    await page.setViewportSize({ width: 1280, height: 860 });
    const modules = recordModules(page);
    await page.goto("/?fake=2R-1");
    await expect(page.locator('[data-bot-inspector="reviewer"]')).toBeVisible();
    expect(modules.has("/src/feature-slots/FeatureSlotHost.tsx")).toBe(true);
    expect(modules.has("/src/slot-features/bot-inspector/feature.tsx")).toBe(true);
    await page.screenshot({ path: test.info().outputPath(`feature-slot-bot-inspector-${scheme}.png`) });
  });

  test(`${scheme}: Media Studio renders through the thread.stage slot`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme });
    await page.setViewportSize({ width: 1280, height: 860 });
    await serveMediaApi(page);
    const modules = recordModules(page);
    await page.goto("/?fake=2R-1&host=" + encodeURIComponent("ws://127.0.0.1:41234/ws"));
    await page.getByRole("button", { name: "Media", exact: true }).click();
    await expect(page.locator("[data-media-tile]")).toHaveCount(ITEMS.length);
    await expect(page.locator("[data-media-prompt-bar]")).toBeVisible();
    expect(modules.has("/src/slot-features/media-studio/feature.tsx")).toBe(true);
    // Off the rail button, so its tooltip does not cover the studio's sidebar.
    await page.mouse.move(700, 600);
    await expect(page.getByText("Ctrl+Alt+6")).toBeHidden();
    await page.screenshot({ path: test.info().outputPath(`feature-slot-media-studio-${scheme}.png`) });
  });
}
