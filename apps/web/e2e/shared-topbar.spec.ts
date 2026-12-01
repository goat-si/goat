// Shared TopBar parity across all GOAT 2 screens + P3-B / P3-W Full-View collapsed-sidebar left-edge contract.
import { expect, test, type Page } from "@playwright/test";

async function measureLeftControls(page: Page) {
  const bar = page.locator("[data-thread-titlebar]");
  await expect(bar).toBeVisible();
  const labels = await bar.locator("button, a").evaluateAll((els) =>
    els.map((el) => el.getAttribute("aria-label") ?? ""),
  );
  const toggleBox = (await bar.getByRole("button", { name: "Toggle main sidebar" }).boundingBox())!;
  const backBox = (await bar.getByRole("button", { name: "Go back" }).boundingBox())!;
  const forwardBox = (await bar.getByRole("button", { name: "Go forward" }).boundingBox())!;
  const brandLink = bar.getByRole("link", { name: "Open GOAT Bot" });
  const brandBox = (await brandLink.boundingBox())!;
  const brandText = (await brandLink.textContent())?.trim() ?? "";
  const bellCount = await bar.locator("[data-thread-sidebar-bell]").count();
  const bellBox = bellCount > 0 ? await bar.locator("[data-thread-sidebar-bell]").boundingBox() : null;
  const barBox = (await bar.boundingBox())!;
  const topbarBox = (await page.locator("[data-topbar]").first().boundingBox())!;
  return { labels, toggleBox, backBox, forwardBox, brandBox, brandText, bellCount, bellBox, barBox, topbarBox };
}

function assertLeftControlsOrdered(m: Awaited<ReturnType<typeof measureLeftControls>>, viewportWidth: number) {
  expect(m.topbarBox.height).toBe(40);
  expect(m.labels.slice(0, 4)).toEqual(["Toggle main sidebar", "Go back", "Go forward", "Open GOAT Bot"]);
  expect(m.toggleBox.x).toBe(91);
  expect(m.toggleBox.width).toBe(28);
  expect(m.toggleBox.height).toBe(28);
  expect(m.backBox.x).toBeGreaterThanOrEqual(m.toggleBox.x + m.toggleBox.width);
  expect(m.forwardBox.x).toBeGreaterThanOrEqual(m.backBox.x + m.backBox.width);
  expect(m.brandBox.x).toBeGreaterThanOrEqual(m.forwardBox.x + m.forwardBox.width);
  expect(m.brandBox.x + m.brandBox.width).toBeLessThanOrEqual(viewportWidth);
  if (m.bellBox) {
    expect(m.bellBox.x).toBeGreaterThanOrEqual(m.brandBox.x + m.brandBox.width);
    expect(m.bellBox.x + m.bellBox.width).toBeLessThanOrEqual(viewportWidth);
  }
}

test("shared TopBar renders identical left controls (40px height, zero overlap) across all screens at 1440px and 700px", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=2R-1");
  await expect(page.getByLabel("Message Reviewer")).toBeVisible();

  const screens: Array<{
    name: string;
    open: () => Promise<void>;
    hasSidebar: boolean;
    hasBellOnWide: boolean;
    hasBellOnNarrow: boolean;
    expectedTitle: string;
    forbidBotActions?: boolean;
  }> = [
    {
      name: "BotHome",
      open: async () => {
        await page.locator("[data-thread-titlebar]").getByRole("link", { name: "Open GOAT Bot" }).click();
        await expect(page.getByLabel("Message GOAT")).toBeVisible();
      },
      hasSidebar: true,
      hasBellOnWide: true,
      hasBellOnNarrow: false,
      expectedTitle: "GOAT",
    },
    {
      name: "Threads",
      open: async () => {
        await page.getByRole("button", { name: "Threads", exact: true }).click();
        await expect(page.locator("[data-thread-frame]")).toBeVisible();
      },
      hasSidebar: true,
      hasBellOnWide: true,
      hasBellOnNarrow: false,
      expectedTitle: "",
    },
    {
      name: "Inbox",
      open: async () => {
        await page.locator("[data-rail-inbox]").getByRole("button").click();
        await expect(page.locator("[data-goat2-inbox]")).toBeVisible();
      },
      hasSidebar: false,
      hasBellOnWide: true,
      hasBellOnNarrow: true,
      expectedTitle: "Inbox",
      forbidBotActions: true,
    },
    {
      name: "Usage",
      open: async () => {
        await page.getByTitle("Usage (⌘U)").click();
        await expect(page.locator("[data-goat2-usage]")).toBeVisible();
      },
      hasSidebar: false,
      hasBellOnWide: false,
      hasBellOnNarrow: false,
      expectedTitle: "Usage",
      forbidBotActions: true,
    },
    {
      name: "Fleet",
      open: async () => {
        await page.getByTitle("Fleet").click();
        await expect(page.locator("[data-fleet-screen]")).toBeVisible();
      },
      hasSidebar: true,
      hasBellOnWide: true,
      hasBellOnNarrow: false,
      expectedTitle: "Fleet",
      forbidBotActions: true,
    },
    {
      name: "Settings",
      open: async () => {
        await page.goto("/?fake=1PBB-2");
        await expect(page.locator('[data-settings-page="providers"]')).toBeVisible();
      },
      hasSidebar: true,
      hasBellOnWide: true,
      hasBellOnNarrow: false,
      expectedTitle: "Settings › Providers",
      forbidBotActions: true,
    },
  ];

  const sidebarWidths: number[] = [];

  for (const screen of screens) {
    await page.setViewportSize({ width: 1440, height: 900 });
    await screen.open();
    const wide = await measureLeftControls(page);
    assertLeftControlsOrdered(wide, 1440);
    if (screen.hasSidebar) {
      expect(wide.brandText, `${screen.name} wide wordmark`).toBe("GOAT");
      expect(wide.bellCount, `${screen.name} wide bell`).toBe(1);
      const sw = await page
        .locator("[data-resizable-sidebar], [data-sidebar-col]")
        .first()
        .evaluate((el) => el.getBoundingClientRect().width);
      sidebarWidths.push(sw);
    } else {
      expect(wide.brandText, `${screen.name} no-sidebar horns-only`).toBe("");
      expect(wide.bellCount, `${screen.name} wide bell`).toBe(screen.hasBellOnWide ? 1 : 0);
    }
    if (screen.expectedTitle) {
      const titleEl = page.locator("[data-top-title]");
      await expect(titleEl).toContainText(screen.expectedTitle);
      const titleBox = (await titleEl.boundingBox())!;
      const leftEdge = wide.bellBox ? wide.bellBox.x + wide.bellBox.width : wide.brandBox.x + wide.brandBox.width;
      expect(titleBox.x, `${screen.name} wide title clears controls`).toBeGreaterThanOrEqual(leftEdge);
    }
    if (screen.forbidBotActions) {
      await expect(page.locator("[data-top-actions]").getByLabel("Toggle right panel")).toHaveCount(0);
    }
    if (screen.name === "Inbox") {
      await expect(page.locator("[data-goat2-inbox] [data-workspace-page-header]")).toHaveCount(0);
      await expect(page.locator("[data-goat2-inbox]").getByRole("heading", { level: 1, name: "Inbox" })).toBeAttached();
    }
    const toggleBtn = page.locator("[data-thread-titlebar]").getByRole("button", { name: "Toggle main sidebar" });
    if (screen.hasSidebar) {
      await expect(toggleBtn).toBeEnabled();
    } else {
      await expect(toggleBtn).toBeDisabled();
      await expect(toggleBtn).toHaveAttribute("aria-pressed", "false");
    }

    // Narrow 700x700 check on every screen.
    await page.setViewportSize({ width: 700, height: 700 });
    const narrow = await measureLeftControls(page);
    assertLeftControlsOrdered(narrow, 700);
    expect(narrow.brandText, `${screen.name} 700px horns-only`).toBe("");
    expect(narrow.bellCount, `${screen.name} 700px bell`).toBe(screen.hasBellOnNarrow ? 1 : 0);
    if (screen.expectedTitle) {
      const titleBox = (await page.locator("[data-top-title]").boundingBox())!;
      const leftEdge = narrow.bellBox ? narrow.bellBox.x + narrow.bellBox.width : narrow.brandBox.x + narrow.brandBox.width;
      expect(titleBox.x, `${screen.name} 700px title clears controls`).toBeGreaterThanOrEqual(leftEdge);
      expect(titleBox.x + titleBox.width).toBeLessThanOrEqual(700);
    }
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(700);
  }

  // Every screen with a sidebar shares the exact same sidebar width (zero width jump between modes).
  expect(new Set(sidebarWidths).size).toBe(1);
});

test("maximized Browser right-panel (Full View) with collapsed sidebar clears titlebar controls via left-edge contract", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await expect(page.locator("[data-thread-frame]")).toBeVisible();

  // Open right panel -> open Browser tab -> Maximize panel -> collapse sidebar.
  await page.locator("[data-window-controls]").getByRole("button", { name: "Toggle right panel" }).click();
  const tabbar = page.locator("[data-right-panel-tabbar]");
  await expect(tabbar).toBeVisible();
  await page.getByRole("button", { name: /^Browser/ }).first().click();
  await expect(tabbar.getByRole("tab").first()).toBeVisible();
  await tabbar.getByRole("button", { name: "Maximize panel" }).click();
  await expect(page.locator('[data-chat-column-maximized-away="true"]')).toHaveCount(1);

  await page.locator("[data-thread-titlebar]").getByRole("button", { name: "Toggle main sidebar" }).click();
  await expect(page.locator('[data-thread-frame][data-sidebar-state="collapsed"]')).toHaveCount(1);

  const controlsBox = (await page.locator("[data-thread-titlebar]").boundingBox())!;
  const firstTabBox = (await tabbar.getByRole("tab").first().boundingBox())!;
  expect(firstTabBox.x).toBeGreaterThan(controlsBox.x + controlsBox.width);

  // Narrow 700x700: right panel sheet opens without overlapping collapsed titlebar controls.
  await page.setViewportSize({ width: 700, height: 700 });
  const narrowControlsBox = (await page.locator("[data-thread-titlebar]").boundingBox())!;
  const narrowFirstTabBox = (await tabbar.getByRole("tab").first().boundingBox())!;
  expect(narrowFirstTabBox.x).toBeGreaterThan(narrowControlsBox.x + narrowControlsBox.width);
});

test("Toggle main sidebar and Cmd/Ctrl+B are guarded on Inbox and Usage (wide and 700px) and never latch an overlay", async ({ page }) => {
  const mod = process.platform === "darwin" ? "Meta" : "Control";
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=2R-1");
  await expect(page.locator('[data-sidebar=""]')).toHaveCount(1);

  // Wide desktop: Inbox and Usage disable Toggle main sidebar and ignore Cmd/Ctrl+B without flipping sidebarOpen.
  for (const mode of ["inbox", "usage"] as const) {
    if (mode === "inbox") {
      await page.locator("[data-rail-inbox]").getByRole("button").click();
      await expect(page.locator("[data-goat2-inbox]")).toBeVisible();
    } else {
      await page.getByTitle("Usage (⌘U)").click();
      await expect(page.locator("[data-goat2-usage]")).toBeVisible();
    }
    const toggle = page.locator("[data-thread-titlebar]").getByRole("button", { name: "Toggle main sidebar" });
    await expect(toggle).toBeDisabled();
    await expect(toggle).toHaveAttribute("aria-pressed", "false");
    await page.keyboard.press(`${mod}+b`);
    await page.getByRole("button", { name: "Threads", exact: true }).click();
    await expect(page.locator('[data-thread-frame][data-sidebar-open="true"]')).toHaveCount(1);
    await page.locator("[data-thread-titlebar]").getByRole("link", { name: "Open GOAT Bot" }).click();
    await expect(page.locator('[data-sidebar=""]')).toHaveCount(1);
  }

  // Narrow 700px: Cmd/Ctrl+B on Inbox/Usage never latches a sidebar overlay, and entering Inbox/Usage clears any open overlay.
  await page.setViewportSize({ width: 700, height: 700 });
  await expect(page.locator('[data-sidebar-overlay="true"]')).toHaveCount(0);

  for (const mode of ["inbox", "usage"] as const) {
    // First open overlay on BotHome so we also prove navigating into Inbox/Usage clears it.
    await page.locator("[data-thread-titlebar]").getByRole("link", { name: "Open GOAT Bot" }).click();
    await page.locator("[data-thread-titlebar]").getByRole("button", { name: "Toggle main sidebar" }).click();
    await expect(page.locator('[data-sidebar-overlay="true"]')).toHaveCount(1);

    if (mode === "inbox") {
      await page.locator("[data-rail-inbox]").getByRole("button").click();
      await expect(page.locator("[data-goat2-inbox]")).toBeVisible();
    } else {
      await page.getByTitle("Usage (⌘U)").click();
      await expect(page.locator("[data-goat2-usage]")).toBeVisible();
    }

    const toggle = page.locator("[data-thread-titlebar]").getByRole("button", { name: "Toggle main sidebar" });
    await expect(toggle).toBeDisabled();
    await expect(toggle).toHaveAttribute("aria-pressed", "false");
    await page.keyboard.press(`${mod}+b`);

    await page.getByRole("button", { name: "Threads", exact: true }).click();
    await expect(page.locator("[data-thread-frame]")).toBeVisible();
    await expect(page.locator('[data-sidebar-overlay="true"]')).toHaveCount(0);

    await page.locator("[data-thread-titlebar]").getByRole("link", { name: "Open GOAT Bot" }).click();
    await expect(page.getByLabel("Message GOAT")).toBeVisible();
    await expect(page.locator('[data-sidebar-overlay="true"]')).toHaveCount(0);
  }
});
