// Sharing by link, and artifacts saved for offline reading, on the demo host in Light and Dark. GOAT2_ARTIFACT_SHOTS names
// a folder for the evidence captures (default e2e/.results/artifacts-share-offline).
import { expect, test, type Page } from "@playwright/test";

const SHOTS = process.env.GOAT2_ARTIFACT_SHOTS ?? "e2e/.results/artifacts-share-offline";

async function shot(page: Page, name: string) {
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${SHOTS}/${name}.png` });
}

/** Saves copies in this browser as the offline cache does (artifacts/offline/offlineStore.ts). */
async function save(page: Page, copies: readonly { artifactId: string; nodeId: string; machineName: string; title: string; kind: string; text: string }[]) {
  await page.evaluate(async (all) => {
    const db = await new Promise<IDBDatabase>((resolve, reject) => {
      const request = indexedDB.open("goat2-artifact-offline", 1);
      request.onupgradeneeded = () => { request.result.createObjectStore("entries", { keyPath: "key" }); request.result.createObjectStore("texts"); };
      request.onsuccess = () => resolve(request.result);
      request.onerror = () => reject(request.error);
    });
    for (const [index, { text, ...copy }] of all.entries()) {
      const bytes = new TextEncoder().encode(text);
      const contentSha256 = Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256", bytes)), (b) => b.toString(16).padStart(2, "0")).join("");
      const key = ["device", copy.nodeId, copy.artifactId].join("\u0000");
      const tx = db.transaction(["entries", "texts"], "readwrite");
      tx.objectStore("entries").put({ ...copy, key, owner: "device", version: 2, contentSha256, savedAtMs: Date.now() - index * 3_600_000, bytes: bytes.length, use: 100 - index, checkedAtMs: Date.now() });
      tx.objectStore("texts").put(bytes, key);
      await new Promise((resolve) => { tx.oncomplete = resolve; });
    }
    db.close();
  }, copies);
}

for (const scheme of ["light", "dark"] as const) {
  test(`shares a version by link and ends it (${scheme})`, async ({ page, context }) => {
    await context.grantPermissions(["clipboard-read", "clipboard-write"]);
    await page.emulateMedia({ colorScheme: scheme });
    await page.setViewportSize({ width: 1280, height: 860 });
    await page.goto("/?fake=artifacts-gallery");
    await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
    await page.locator("[data-artifact-row]").filter({ hasText: "Release notes" }).first().click();
    const share = page.locator("[data-artifact-share]");
    await expect(share).toHaveAttribute("data-artifact-share", "0");
    await share.click();
    const dialog = page.locator("[data-artifact-share-dialog]");
    await expect(dialog.locator("[data-artifact-share-review]")).toBeVisible();
    await expect(dialog.locator(".artifact-share-changes")).toContainText("~/work/api-server");
    await shot(page, `${scheme}-share-review`);
    await dialog.locator("[data-artifact-share-create]").click();
    await expect(dialog.locator("[data-artifact-share-link]")).toHaveCount(1);
    expect(await page.evaluate(() => navigator.clipboard.readText())).toContain("#g2s2.");
    await shot(page, `${scheme}-share-link`);
    await page.keyboard.press("Escape");
    await expect(dialog).toBeHidden();
    await expect(share).toHaveAttribute("data-artifact-share", "1");
    await shot(page, `${scheme}-shared-header`);
    await share.click();
    await dialog.locator("[data-artifact-share-end]").click();
    await expect(dialog.locator("[data-artifact-share-link]")).toHaveCount(0);
    await page.keyboard.press("Escape");
    await expect(share).toHaveAttribute("data-artifact-share", "0");
  });

  test(`lists and opens saved copies while every machine is offline (${scheme})`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme });
    await page.setViewportSize({ width: 1280, height: 860 });
    await page.goto("/?fake=hosted-all-offline");
    await expect(page.locator("[data-hosted-all-offline]")).toBeVisible();
    await expect(page.locator("[data-offline-artifacts]")).toHaveCount(0);
    await save(page, [
      { artifactId: "art_plan", nodeId: "studio", machineName: "Mac Studio", title: "Migration plan", kind: "markdown", text: "# Migration plan\n\n1. Copy the tables\n2. Switch reads\n3. Remove the old store\n" },
      { artifactId: "art_page", nodeId: "studio", machineName: "Mac Studio", title: "Latency report", kind: "html", text: "<!doctype html><style>body{font:16px system-ui;padding:32px}</style><h1>Latency</h1><p id=v>no script</p><script>goat.storage.set('k','ran').then(()=>goat.storage.get('k')).then(v=>goat.ai.complete('x').catch(e=>{document.getElementById('v').textContent=v+' '+e.message}))</script>" },
      { artifactId: "art_flow", nodeId: "laptop", machineName: "MacBook Pro", title: "Request flow", kind: "svg", text: '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 120 60"><circle cx="30" cy="30" r="18"/></svg>' },
    ]);
    await page.reload();
    await expect(page.locator("[data-offline-artifact]")).toHaveText([/Migration plan/, /Latency report/, /Request flow/]);
    await shot(page, `${scheme}-all-offline`);
    await page.locator("[data-offline-artifact=art_plan]").click();
    await expect(page.locator("[data-offline-copy] h1")).toHaveText("Migration plan");
    await shot(page, `${scheme}-offline-copy`);
    await page.locator("[data-offline-close]").click();
    // An HTML copy runs alone: storage for as long as it is open, and no model.
    await page.locator("[data-offline-artifact=art_page]").click();
    await expect(page.frameLocator("[data-offline-frame]").locator("#v")).toHaveText("ran no_live_channel");
    await page.keyboard.press("Escape");
    await expect(page.locator("[data-offline-copy]")).toHaveCount(0);
  });
}
