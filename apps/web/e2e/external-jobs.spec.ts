import { expect, test, type Browser, type Page } from "@playwright/test";
import path from "node:path";
import { lowContrastText } from "./testing/contrast.ts";

// Jobs that an outside agent started, in the real page against the demo host's external-jobs preset (src/host/fakeExternalJobs.ts),
// which keeps every job and card request it answered. GOAT2_SHOT_DIR keeps the screenshots.
const shotDir = process.env.GOAT2_SHOT_DIR;
interface Seen { readonly type: string; readonly jobId?: string; readonly completedCursor?: string; readonly projectPage?: { readonly threadIds?: readonly string[] } }
interface Fake { readonly received: ReadonlyArray<{ readonly type: string }>; readonly externalJobs: { readonly seen: Seen[]; readonly unreachable: Set<string>; readonly away: Map<string, object[]> } }

const seen = (page: Page) => page.evaluate(() => (window as unknown as { __goat2Fake: Fake }).__goat2Fake.externalJobs.seen);
const requests = async (page: Page) => (await seen(page)).map((frame) => frame.type).filter((type) => type !== "subscribe_external_jobs" && type !== "subscribe_cards");
const row = (page: Page, jobId: string) => page.locator('[data-external-job="' + jobId + '"]');
const view = (page: Page, jobId: string) => page.locator('[data-job-mission-control="' + jobId + '"]');
/** What the row adds to the list: the child rows under it are the threads' own. */
const ROW_PARTS = "[data-external-job] > [data-sidebar-row], [data-past-external-jobs]";
const keep = async (page: Page, name: string) => { if (shotDir) await page.screenshot({ path: path.join(shotDir, name + ".png"), animations: "disabled" }); };
const children = (page: Page) => page.locator('[data-thread-item*=":xj-"]');

async function open(browser: Browser, scheme: "light" | "dark" = "light", query = "fake=machine-picker&demo=external-jobs") {
  const context = await browser.newContext({ locale: "en-US", colorScheme: scheme, viewport: { width: 1360, height: 900 }, deviceScaleFactor: 2 });
  const page = await context.newPage();
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await page.goto("/?" + query);
  await page.waitForFunction(() => Boolean((window as unknown as { __goat2Fake?: unknown }).__goat2Fake));
  if (query.includes("many-threads")) await page.getByRole("button", { name: /^Threads/ }).first().click();
  await expect(page.locator("[data-goat2-thread-list]").first()).toBeVisible({ timeout: 40_000 });
  return { page, done: async () => { expect(errors).toEqual([]); await context.close(); } };
}

for (const scheme of ["light", "dark"] as const) {
  const shoot = async (page: Page, name: string, part: string) => {
    await page.mouse.move(0, 0);
    if (shotDir) await page.screenshot({ path: path.join(shotDir, name + "-" + scheme + ".png"), animations: "disabled" });
    expect(await lowContrastText(page, part, part), name).toEqual([]);
  };

  test("the sidebar row and its fold bar " + scheme, async ({ browser }) => {
    const { page, done } = await open(browser, scheme);
    const job = row(page, "job-billing");
    await expect(job).toContainText("Move billing to the new API");
    await expect(job.locator("[data-job-badge]")).toHaveText("Job");
    await expect(job.locator("[data-job-origin]")).toHaveText("goat · Claude Code");
    // The host's counts, before any of the finished threads is here.
    await expect(job).toContainText("33 threads · 2 running");
    expect(await requests(page)).toEqual([]);
    await expect(children(page)).toHaveCount(0);
    await shoot(page, "1-sidebar-row", ROW_PARTS);

    await job.locator("button[aria-expanded]").click();
    await expect(children(page)).toHaveCount(25);
    expect(await requests(page)).toEqual(["external_job_detail"]);
    await shoot(page, "2-sidebar-expanded", ROW_PARTS);
    await page.locator("[data-launch-more]").click();
    await expect(children(page)).toHaveCount(33);
    await expect(page.locator("[data-launch-more]")).toHaveCount(0);
    expect((await seen(page)).filter((frame) => frame.type === "external_job_detail").map((frame) => frame.completedCursor)).toEqual([undefined, "25"]);
    // A child opens like any thread.
    await children(page).filter({ hasText: "Move the search filters" }).locator('[data-sidebar-row]').first().click();
    await expect(page.locator("[data-job-mission-control]")).toHaveCount(0);
    await expect(page.locator('[data-chat-composer-form], [data-goat2-composer]').first()).toBeVisible();
    await done();
  });

  test("Job Mission Control " + scheme, async ({ browser }) => {
    const { page, done } = await open(browser, scheme);
    await row(page, "job-billing").locator("[data-sidebar-row]").first().click();
    const job = view(page, "job-billing");
    await expect(job.locator("[data-job-status]")).toHaveText("2 running · 1 needs you · 30 done");
    await expect(job.locator("[data-job-running]")).toHaveCount(2);
    await expect(job.locator('[data-job-running*="xj-export"]')).toContainText("Mac Studio");
    await expect(job.locator("[data-job-completed]")).toHaveCount(25);
    await expect(job.locator('[data-job-needs-you*="xj-currency"]')).toContainText("Which currency should old invoices use?");
    await expect(job.getByText("US dollars")).toBeVisible();
    await shoot(page, "3-mission-control", "[data-job-mission-control]");

    // A pull request opens beside the job, in the folder of the thread that made it.
    await job.locator('[data-job-pull-request="7712"]').click();
    const panel = page.locator("[data-right-panel-column]");
    await expect(panel).toContainText("#7712");
    await expect(panel).not.toContainText("workspace folder is required");
    await expect(job).toBeVisible();
    await job.locator('[data-job-artifact="xj-plan"]').click();
    await expect(panel).toContainText("Billing move plan");
    await shoot(page, "4-mission-control-artifact", "[data-job-mission-control]");
    await done();
  });
}

test("a job has no thread composer, and no frame names it as a thread", async ({ browser }) => {
  const { page, done } = await open(browser);
  await row(page, "job-docs").locator("[data-sidebar-row]").first().click();
  await expect(view(page, "job-docs")).toBeVisible();
  await expect(page.locator("[data-chat-composer-form], [data-goat2-composer]")).toHaveCount(0);
  await expect(page.locator('[contenteditable="true"], textarea')).toHaveCount(0);
  await page.keyboard.press("ControlOrMeta+Alt+KeyB");
  await page.keyboard.press("ControlOrMeta+KeyJ");
  const sent = await page.evaluate(() => JSON.stringify((window as unknown as { __goat2Fake: Fake }).__goat2Fake.received));
  expect(sent).not.toContain("external-job:");
  await done();
});

test("Enter on a job in the search opens the job", async ({ browser }) => {
  const { page, done } = await open(browser);
  const search = page.locator('input[aria-label="Search threads"]');
  await search.fill("Check the docs for dead links");
  await expect(page.getByRole("option", { name: /^Check the docs for dead links/ })).toBeVisible();
  await search.press("Enter");
  await expect(view(page, "job-docs")).toBeVisible();
  await expect(page.locator("[data-chat-composer-form], [data-goat2-composer]")).toHaveCount(0);
  expect(await page.evaluate(() => JSON.stringify((window as unknown as { __goat2Fake: Fake }).__goat2Fake.received))).not.toContain("external-job:");
  await done();
});

test("a stop can be tried again while a thread on a machine that is away was left out", async ({ browser }) => {
  const { page, done } = await open(browser);
  await page.evaluate(() => { (window as unknown as { __goat2Fake: Fake }).__goat2Fake.externalJobs.away.set("job-docs", [{ threadId: "far", machine: { nodeId: "node-far", name: "Mac mini" } }]); });
  await row(page, "job-docs").locator("[data-sidebar-row]").first().click();
  const job = view(page, "job-docs");
  await job.locator("[data-job-stop]").click();
  await page.getByRole("alertdialog").getByRole("button").last().click();
  await expect(job.locator("[data-job-failed-thread]")).toHaveText("Thread on Mac miniNot connected now, so it was not stopped.");
  await expect(row(page, "job-docs")).toHaveCount(0);
  await expect(job.locator("[data-job-archive]")).toHaveCount(0);
  await expect(job.locator("[data-job-stop]")).toBeEnabled();
  await page.evaluate(() => { (window as unknown as { __goat2Fake: Fake }).__goat2Fake.externalJobs.away.clear(); });
  await job.locator("[data-job-stop]").click();
  await expect(job.locator("[data-job-problem]")).toHaveCount(0);
  await expect(job.locator("[data-job-archive]")).toBeVisible();
  await done();
});

for (const list of ["fake=machine-picker&demo=external-jobs", "fake=many-threads&demo=external-jobs"]) {
  test("threads that a job's thread launched stay held until its own bar opens " + list.split("&")[0], async ({ browser }) => {
    const { page, done } = await open(browser, "light", list);
    const initial = await page.evaluate(() => (window as unknown as { __goat2Fake: { received: ReadonlyArray<{ type: string; projectPage?: { kind: string } }> } }).__goat2Fake.received.filter((frame) => frame.projectPage?.kind === "initial").at(-1)?.projectPage);
    expect(initial).toMatchObject({ foldDescendants: true, foldExternalJobs: true });
    await row(page, "job-billing").locator("button[aria-expanded]").first().click();
    const lead = page.locator('[data-thread-item$=":xj-search"]');
    await expect(lead).toBeVisible();
    // The job counts its own threads. The held ones are counted under the thread that launched them, and not in "+N more".
    await expect(row(page, "job-billing")).toContainText("33 threads · 2 running");
    const bar = page.getByRole("button", { name: /^Launched threads: 2 threads/ }).first();
    await expect(bar).toBeVisible();
    await expect(page.locator('[data-thread-item*=":held-"]')).toHaveCount(0);
    await bar.click();
    await expect(page.locator('[data-thread-item*=":held-"]')).toHaveCount(2);
    await done();
  });
}

test("answering, paging and reading from the job", async ({ browser }) => {
  const { page, done } = await open(browser);
  await row(page, "job-billing").locator("[data-sidebar-row]").first().click();
  const job = view(page, "job-billing");
  await job.locator("[data-job-more]").click();
  await expect(job.locator("[data-job-completed]")).toHaveCount(30);
  await expect(job.locator("[data-job-more]")).toHaveCount(0);
  await job.locator("[data-job-mark-read]").click();
  await expect(job.locator("[data-job-mark-read]")).toBeDisabled();
  expect((await requests(page)).filter((type) => type === "external_job_mark_read")).toHaveLength(1);
  await job.getByText("US dollars").click();
  const send = job.getByRole("button", { name: /submit|send|answer$/i }).last();
  if (await send.isVisible()) await send.click();
  await expect(job.locator("[data-job-needs-you]")).toHaveCount(0);
  await job.locator('[data-job-completed*="xj-done-0"]').click();
  await expect(page.locator("[data-job-mission-control]")).toHaveCount(0);
  await done();
});

test("a stopped job leaves Priority, says what it could not stop, and lands in Past external jobs", async ({ browser }) => {
  const { page, done } = await open(browser);
  await row(page, "job-docs").locator("[data-sidebar-row]").first().click();
  const job = view(page, "job-docs");
  // An open list of past jobs takes the finished one in by itself.
  const openList = page.locator("[data-past-external-job]");
  await page.locator('[data-external-jobs-toggle="past"]').click();
  await expect(openList).toHaveCount(2);
  await page.evaluate(() => { (window as unknown as { __goat2Fake: Fake }).__goat2Fake.externalJobs.unreachable.add("xj-docs"); });
  const stop = async () => { await job.locator("[data-job-stop]").click(); await page.getByRole("alertdialog").getByRole("button").last().click(); };
  await stop();
  await expect(job.locator("[data-job-problem]")).toHaveText("Threads that did not stop: 1. Try again.");
  await expect(job.locator('[data-job-failed-thread*="xj-docs"]')).toHaveText("Check every link in the docsThe computer did not answer.");
  await keep(page, "5-stop-not-reached-light");
  await page.evaluate(() => { (window as unknown as { __goat2Fake: Fake }).__goat2Fake.externalJobs.unreachable.clear(); });
  await stop();
  await expect(row(page, "job-docs")).toHaveCount(0);
  await expect(openList).toHaveCount(3);
  await page.locator('[data-external-jobs-toggle="past"]').click();
  // The open view stays and now lists the thread as completed.
  await expect(job.locator("[data-job-completed]")).toHaveCount(1);
  const past = page.locator('[data-external-jobs-toggle="past"]');
  await expect(past).toHaveText("Past external jobs · 3");
  await expect(page.locator("[data-past-external-job]")).toHaveCount(0);
  await past.click();
  await expect(page.locator("[data-past-external-job]")).toHaveCount(3);
  await page.locator('[data-past-external-job="job-parser"]').click();
  await expect(view(page, "job-parser").locator("[data-job-completed]")).toHaveCount(2);
  await done();
});

test("a finished job can be archived and brought back, and stays within reach", async ({ browser }) => {
  const { page, done } = await open(browser, "dark");
  const past = page.locator('[data-external-jobs-toggle="past"]');
  const archived = page.locator('[data-external-jobs-toggle="archived"]');
  await past.click();
  await page.locator('[data-past-external-job="job-parser"]').click();
  const job = view(page, "job-parser");
  await expect(job.locator("[data-job-stop]")).toHaveCount(0);
  await job.locator("[data-job-archive]").click();
  await expect(job.locator("[data-job-archive]")).toHaveText("Unarchive");
  await expect(past).toHaveText("Past external jobs · 1");
  await expect(page.locator("[data-past-external-job]")).toHaveCount(1);
  await expect(archived).toHaveText("Archived · 1");
  await archived.click();
  await expect(page.locator("[data-past-external-job]")).toHaveCount(2);
  await keep(page, "6-archived-job-dark");
  await archived.click();
  // The last one goes too: then the archived line stands by itself.
  await page.locator('[data-past-external-job="job-flags"]').click({ button: "right" });
  await page.getByText("Archive", { exact: true }).click();
  await expect(past).toHaveCount(0);
  await expect(archived).toHaveText("Archived · 2");
  await archived.click();
  await expect(page.locator("[data-past-external-job]")).toHaveCount(2);
  await job.locator("[data-job-archive]").click();
  await expect(job.locator("[data-job-archive]")).toHaveText("Archive");
  await expect(past).toHaveText("Past external jobs · 1");
  await done();
});

test("a host without external jobs is asked nothing and shows today's list", async ({ browser }) => {
  const { page, done } = await open(browser, "light", "fake=machine-picker");
  await expect(page.locator("[data-external-job], [data-past-external-jobs]")).toHaveCount(0);
  const types = await page.evaluate(() => (window as unknown as { __goat2Fake: Fake }).__goat2Fake.received.map((frame) => frame.type));
  expect(types.filter((type) => type.includes("external_job"))).toEqual([]);
  await done();
});

test("the long list opens a job whose threads are not here yet", async ({ browser }) => {
  const { page, done } = await open(browser, "light", "fake=many-threads&demo=external-jobs");
  const job = row(page, "job-billing");
  await job.scrollIntoViewIfNeeded();
  await expect(job).toContainText("33 threads · 2 running");
  expect(await requests(page)).toEqual([]);
  await job.locator("button[aria-expanded]").click();
  await expect(children(page).filter({ hasText: "Convert old invoices" })).toBeVisible();
  await expect(children(page).filter({ hasText: "Map old invoice fields" }).first()).toBeAttached();
  expect(await requests(page)).toEqual(["external_job_detail"]);
  await done();
});

test("search finds a finished job's thread that the host holds back, and opens it", async ({ browser }) => {
  const { page, done } = await open(browser);
  await page.locator('input[aria-label="Search threads"]').fill("old feature flags");
  const found = page.locator("[data-thread-sidebar-list]").getByText("Remove the old feature flags").first();
  await expect(found).toBeVisible();
  await found.click();
  await expect(page.getByRole("heading", { name: "Remove the old feature flags" }).or(page.getByLabel("Remove the old feature flags", { exact: true })).first()).toBeVisible();
  await done();
});

test("a second question does not close the one being answered, and a changed job is current when opened again", async ({ browser }) => {
  const { page, done } = await open(browser);
  await row(page, "job-billing").locator("[data-sidebar-row]").first().click();
  const job = view(page, "job-billing");
  await expect(job.getByText("US dollars")).toBeVisible();
  const ask = (id: string) => page.evaluate((thread) => {
    const fake = (window as unknown as { __goat2Fake: { touch: (t: object, patch: object) => void; world: { threads: Record<string, object> } } }).__goat2Fake;
    fake.touch(fake.world.threads[thread]!, { status: "needs_you", needsYou: { kind: "question", summary: "Keep both filters?" } });
  }, id);
  await ask("xj-search");
  await expect(job.locator("[data-job-needs-you]")).toHaveCount(2);
  await expect(job.getByText("US dollars")).toBeVisible();
  await row(page, "job-docs").locator("[data-sidebar-row]").first().click();
  await expect(view(page, "job-docs")).toBeVisible();
  await ask("xj-export");
  await row(page, "job-billing").locator("[data-sidebar-row]").first().click();
  await expect(job.locator("[data-job-needs-you]")).toHaveCount(3);
  await done();
});
