#!/usr/bin/env node
// Composer autocomplete in a real browser: how long the page is busy after each key with thousands of threads.
//
//   node scripts/vite-prototype.mjs build --outDir <dist> --emptyOutDir          (from apps/web, once per version)
//   node scripts/composer-autocomplete-browser-bench.mjs <dist> [<other dist>]   (--json <file> also writes the numbers)
//
// Opens the fake host's many-threads scene with 2,500 and 5,000 threads and 300 skills, types in the composer and reports,
// per key, the time from the key event until the next frame has been painted, plus the long tasks (over 50 ms). Two builds
// take turns round by round, so another program on the machine slows both; plain typing is the control.
// GOAT2_PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH picks an installed Chromium.
import { writeFileSync } from "node:fs";
import path from "node:path";
import { chromium } from "@playwright/test";
import { preview } from "vite";

const args = process.argv.slice(2);
const jsonAt = args.indexOf("--json");
const jsonFile = jsonAt === -1 ? null : args.splice(jsonAt, 2)[1];
if (args.length === 0) throw new Error("Usage: composer-autocomplete-browser-bench.mjs <dist> [<other dist>] [--json <file>]");
const KEY_GAP_MS = 350;
const ROUNDS = 5;
const TEXTS = ["hello wor", "@investig", "@thread:inv", "$review", "/review"];

const webRoot = path.resolve(import.meta.dirname, "..");
const servers = [];
for (const dist of args) servers.push(await preview({ root: webRoot, build: { outDir: path.resolve(dist) }, preview: { port: 0 }, logLevel: "error" }));
const browser = await chromium.launch({ executablePath: process.env.GOAT2_PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH });

async function openComposer(server, threads) {
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  await page.goto(`http://localhost:${server.httpServer.address().port}/?fake=many-threads&threads=${threads}`);
  await page.getByRole("button", { name: "Threads", exact: true }).first().click();
  await page.locator('[data-sidebar-row="goat2-local:many-thread-21"][data-testid="sidebar-row-card"]').click();
  await page.locator('[data-goat2-composer-editor="true"]').first().click();
  await page.evaluate(() => {
    const nouns = ["review", "release", "browser", "design", "search", "deploy", "notes", "sheets", "triage", "profile"];
    window.__goat2FakeHost.globalSkills = Array.from({ length: 300 }, (_, i) => ({
      name: `${nouns[i % 10]}-${nouns[Math.floor(i / 10) % 10]}-${i}`, path: `/demo/.goat/skills/s${i}/SKILL.md`, scope: "goat", enabled: true, source: "goat",
      description: `Use when the task needs ${nouns[i % 10]} work in a repository: reads the project rules, runs the focused checks, records exact commands and results, and reports what was not run.`,
    }));
    const state = { keys: [], tasks: [] };
    window.__composerBench = state;
    new PerformanceObserver((list) => { for (const entry of list.getEntries()) state.tasks.push(entry.duration); }).observe({ type: "longtask" });
    window.addEventListener("keydown", (event) => {
      const { timeStamp } = event;
      requestAnimationFrame(() => {
        const { port1, port2 } = new MessageChannel();
        port1.onmessage = () => state.keys.push(performance.now() - timeStamp);
        port2.postMessage(null);
      });
    }, true);
  });
  return page;
}

async function typeOnce(page, text) {
  await page.bringToFront();
  await page.evaluate(() => { window.__composerBench.keys = []; window.__composerBench.tasks = []; });
  let rows = 0;
  for (const key of text) {
    await page.keyboard.type(key);
    await page.waitForTimeout(KEY_GAP_MS);
    rows = Math.max(rows, await page.locator('[data-composer-trigger-menu="true"] [role="option"]').count());
  }
  const run = await page.evaluate(() => window.__composerBench);
  await page.keyboard.press("Escape");
  await page.keyboard.press("ControlOrMeta+a");
  await page.keyboard.press("Backspace");
  await page.waitForTimeout(KEY_GAP_MS);
  return { ...run, rows };
}

const results = [];
try {
  for (const threads of [2500, 5000]) {
    const pages = [];
    for (const server of servers) pages.push(await openComposer(server, threads));
    await pages[0].waitForTimeout(3000);
    for (const text of TEXTS) {
      const runs = pages.map(() => ({ keys: [], tasks: [], firstMax: 0, rows: 0 }));
      for (let round = 0; round < ROUNDS; round += 1) {
        for (const [i, page] of pages.entries()) {
          const run = await typeOnce(page, text);
          runs[i].rows = Math.max(runs[i].rows, run.rows);
          // The first round opens the lazily loaded menu and catalogs, and prepares the threads' text.
          if (round === 0) runs[i].firstMax = Math.max(...run.keys);
          else {
            runs[i].keys.push(...run.keys);
            runs[i].tasks.push(...run.tasks);
          }
        }
      }
      for (const [i, { keys, tasks, firstMax, rows }] of runs.entries()) {
        keys.sort((a, b) => a - b);
        results.push({ threads, text, build: path.basename(args[i]), keys: keys.length, firstRoundMax: firstMax, p50: keys[Math.floor(keys.length / 2)], p95: keys[Math.floor(keys.length * 0.95)], max: keys.at(-1), longTasks: tasks.length, rows });
      }
    }
    for (const page of pages) await page.close();
  }
} finally {
  await browser.close();
  for (const server of servers) await new Promise((resolve) => server.httpServer.close(resolve));
}
console.log("| Threads | Typed | Build | First round max | p50 | p95 | Max | Long tasks / keys | Rows drawn |");
console.log("|---|---|---|---|---|---|---|---|---|");
const ms = (value) => `${value.toFixed(1)} ms`;
for (const r of results) console.log(`| ${r.threads} | \`${r.text}\` | ${r.build} | ${ms(r.firstRoundMax)} | ${ms(r.p50)} | ${ms(r.p95)} | ${ms(r.max)} | ${r.longTasks} / ${r.keys} | ${r.rows} |`);
if (jsonFile) writeFileSync(jsonFile, `${JSON.stringify(results, null, 2)}\n`);
process.exit(0);
