import { expect, test, type Page } from "@playwright/test";

async function openThread(page: Page) {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await page.locator('[data-sidebar-row="goat2-local:t-copy"][data-testid=sidebar-row-card]').click();
  await expect(page.locator('[data-timeline="t-copy"]')).toBeVisible();
}

async function dropFolder(page: Page, path: string | null) {
  await page.evaluate((nativePath) => {
    const bridge = window.goat2Desktop ?? {};
    window.goat2Desktop = { ...bridge, getPathForFile: () => nativePath ?? "" } as typeof window.goat2Desktop;
    const folder = new File([], "My folder");
    const transfer = {
      types: ["Files"], files: [folder],
      items: [{ kind: "file", getAsFile: () => folder, webkitGetAsEntry: () => ({ isDirectory: true }) }],
      dropEffect: "none",
    };
    const target = document.querySelector('[data-chat-column] [data-chat-composer-surface]');
    if (!target) throw new Error("Composer surface missing");
    const event = new Event("drop", { bubbles: true, cancelable: true });
    Object.defineProperty(event, "dataTransfer", { value: transfer });
    target.dispatchEvent(event);
  }, path);
}

async function pasteFolder(page: Page) {
  await page.evaluate(() => {
    window.goat2Desktop = { ...window.goat2Desktop, getPathForFile: () => "/home/user/projects/My folder" } as typeof window.goat2Desktop;
    const folder = new File([], "My folder");
    const clipboardData = { files: [folder], items: [{ kind: "file", getAsFile: () => folder, webkitGetAsEntry: () => ({ isDirectory: true }) }], getData: (type: string) => type === "text/plain" ? "My folder" : "", types: ["Files", "text/plain"] };
    const target = document.querySelector('[data-chat-column] [role="textbox"][aria-label="Message"]');
    if (!target) throw new Error("Composer missing");
    const event = new Event("paste", { bubbles: true, cancelable: true });
    Object.defineProperty(event, "clipboardData", { value: clipboardData });
    target.dispatchEvent(event);
  });
}

async function transferFile(page: Page, action: "paste" | "drop") {
  await page.evaluate((kind) => {
    const file = new File(["contents"], "test.txt", { type: "text/plain" });
    const data = { files: [file], items: [{ kind: "file", getAsFile: () => file, webkitGetAsEntry: () => ({ isDirectory: false }) }], getData: () => "", types: ["Files"], dropEffect: "none" };
    const target = document.querySelector(kind === "paste" ? '[data-chat-column] [role="textbox"][aria-label="Message"]' : '[data-chat-column] [data-chat-composer-surface]');
    if (!target) throw new Error("Composer missing");
    const event = new Event(kind, { bubbles: true, cancelable: true });
    Object.defineProperty(event, kind === "paste" ? "clipboardData" : "dataTransfer", { value: data });
    target.dispatchEvent(event);
  }, action);
}

test("pasting a folder inserts its native path", async ({ page }) => {
  await openThread(page);
  await pasteFolder(page);
  await expect(page.locator('[data-chat-column] [data-composer-chip="mention"]')).toHaveAttribute("data-composer-chip-source", "[My folder](/home/user/projects/My%20folder)");
});

test("pasting a folder on a remote thread is refused", async ({ page }) => {
  await openThread(page);
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { cardSubs: Set<string>; world: { threads: Record<string, { card: Record<string, unknown> }> }; emit: (f: unknown) => void } }).__goat2Fake;
    const card = { ...fake.world.threads["t-copy"]!.card, machine: { nodeId: "m2", name: "Studio" }, cardSeq: 5000 };
    for (const subId of fake.cardSubs) fake.emit({ type: "card_changed", subId, card });
  });
  await expect(page.getByText(/Studio/).first()).toBeVisible();
  await pasteFolder(page);
  await expect(page.getByText("Folders can only be referenced on a server running on this computer")).toBeVisible();
});

for (const action of ["drop", "paste"] as const) {
  test(`${action} of a file reports unavailable attachments`, async ({ page }) => {
    await openThread(page);
    await transferFile(page, action);
    await expect(page.getByText("This server does not support file attachments.")).toBeVisible();
  });
}

test("dropping a folder inserts its native path as a workspace mention", async ({ page }, testInfo) => {
  await openThread(page);
  await dropFolder(page, "/home/user/projects/My folder");
  const chip = page.locator('[data-chat-column] [data-composer-chip="mention"]');
  await expect(chip).toContainText("My folder");
  await expect(chip).toHaveAttribute("data-composer-chip-source", "[My folder](/home/user/projects/My%20folder)");
  await page.screenshot({ path: testInfo.outputPath("folder-chip.png") });
  await page.locator('[data-chat-column] [role="textbox"][aria-label="Message"]').press("Enter");
  await expect(page.locator('[data-timeline="t-copy"]')).toContainText("My folder");
  await expect.poll(() => page.evaluate(() => {
    const fake = (window as Window & { __goat2Fake: { world: { threads: Record<string, { lines: Array<{ type: string; text?: string }> }> } } }).__goat2Fake;
    return fake.world.threads["t-copy"]!.lines.some((line) => line.type === "input.accepted" && line.text?.includes("[My folder](/home/user/projects/My%20folder)"));
  })).toBe(true);
});

test("dropping a folder without a native path reports an error", async ({ page }) => {
  await openThread(page);
  await dropFolder(page, null);
  await expect(page.getByText('Couldn\'t get the path of "My folder"')).toBeVisible();
  await expect(page.locator('[data-chat-column] [data-composer-chip="mention"]')).toHaveCount(0);
});

test("dropping a folder on a thread that runs on another machine is refused (GOAT 1 useComposerFolderDrop.ts:55-61)", async ({ page }) => {
  await openThread(page);
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { cardSubs: Set<string>; world: { threads: Record<string, { card: Record<string, unknown> }> }; emit: (f: unknown) => void } }).__goat2Fake;
    const card = { ...fake.world.threads["t-copy"]!.card, machine: { nodeId: "m2", name: "Studio" }, cardSeq: 5000 };
    for (const subId of fake.cardSubs) fake.emit({ type: "card_changed", subId, card });
  });
  await expect(page.getByText(/Studio/).first()).toBeVisible();
  await dropFolder(page, "/home/user/projects/My folder");
  await expect(page.getByText("Folders can only be referenced on a server running on this computer")).toBeVisible();
  await expect(page.locator('[data-chat-column] [data-composer-chip="mention"]')).toHaveCount(0);
});
