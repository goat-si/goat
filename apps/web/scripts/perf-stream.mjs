// Streaming budget check (PRD perf: a 5k-token answer streams at 60fps with no task over 50 ms).
// Runs the production build (vite preview) with the fake host, streams a markdown answer into an open thread in small
// deltas (text_append, as the host does), and reports long tasks (PerformanceObserver "longtask", > 50 ms) and frames.
// Usage: pnpm build && node scripts/perf-stream.mjs
import { chromium } from "@playwright/test";
import { preview } from "vite";

const TOKENS = 5000;
const CHARS_PER_TOKEN = 4;
const TOKENS_PER_DELTA = 3;
const DELTA_MS = 8;

const server = await preview({ preview: { port: 5799, strictPort: true }, logLevel: "error" });
const browser = await chromium.launch();
try {
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  await page.goto("http://localhost:5799/?fake=1NEM-1");
  await page.waitForSelector("[data-timeline=t-billing]");
  await page.waitForTimeout(1000);
  const stats = await page.evaluate(async ({ TOKENS, CHARS_PER_TOKEN, TOKENS_PER_DELTA, DELTA_MS }) => {
    const BT = String.fromCharCode(96);
    const NL = String.fromCharCode(10);
    const para = (i) => "Paragraph " + i + " explains **why** the list re-keyed rows and how " + BT + "thread.id" + BT + " keeps them stable across switches. ";
    let md = "";
    for (let i = 0; md.length < TOKENS * CHARS_PER_TOKEN; i++) {
      md += para(i).repeat(3) + NL + NL;
      if (i % 6 === 2) md += "- outer " + i + NL + "  - inner " + i + NL + "  - inner b" + NL + NL;
      if (i % 6 === 4) md += "| File | Change | Why |" + NL + "| --- | --- | --- |" + NL + "| a" + i + ".tsx | key by id | stable |" + NL + "| b" + i + ".tsx | memo | fewer renders |" + NL + NL;
      if (i % 6 === 5) md += BT + BT + BT + "ts" + NL + "const rows = threads.map((t) => t.id); // " + i + NL + BT + BT + BT + NL + NL;
    }
    md = md.slice(0, TOKENS * CHARS_PER_TOKEN);
    const fake = window.__goat2Fake;
    const subId = [...fake.threadSubs].find(([, id]) => id === "t-billing")[0];
    const longTasks = [];
    const obs = new PerformanceObserver((list) => { for (const e of list.getEntries()) longTasks.push(Math.round(e.duration)); });
    obs.observe({ type: "longtask", buffered: false });
    const frames = [];
    let last = performance.now();
    let running = true;
    const tick = (t) => { frames.push(t - last); last = t; if (running) requestAnimationFrame(tick); };
    requestAnimationFrame(tick);
    const step = TOKENS_PER_DELTA * CHARS_PER_TOKEN;
    const started = performance.now();
    let offset = 0;
    await new Promise((resolve) => {
      const timer = setInterval(() => {
        const text = md.slice(offset, offset + step);
        if (!text) { clearInterval(timer); resolve(); return; }
        fake.emit({ type: "text_append", subId, threadId: "t-billing", itemId: "it-perf", offset, text });
        offset += text.length;
      }, DELTA_MS);
    });
    await new Promise((r) => setTimeout(r, 500));
    running = false;
    obs.disconnect();
    const seconds = (performance.now() - started) / 1000;
    const sorted = [...frames].sort((a, b) => a - b);
    return {
      chars: md.length, seconds: +seconds.toFixed(1), frames: frames.length, fps: +(frames.length / seconds).toFixed(1),
      p95FrameMs: +sorted[Math.floor(sorted.length * 0.95)].toFixed(1), maxFrameMs: +sorted.at(-1).toFixed(1),
      framesOver33ms: frames.filter((f) => f > 33.4).length, longTasks: longTasks.length, longestTaskMs: Math.max(0, ...longTasks),
      rendered: document.querySelector("[data-timeline=t-billing]").textContent.includes("Paragraph 1 "),
    };
  }, { TOKENS, CHARS_PER_TOKEN, TOKENS_PER_DELTA, DELTA_MS });
  console.log(JSON.stringify(stats, null, 2));
  const pass = stats.longTasks === 0 && stats.fps >= 55 && stats.rendered;
  console.log(pass ? "BUDGET PASS" : "BUDGET FAIL");
  process.exitCode = pass ? 0 : 1;
} finally {
  await browser.close();
  await new Promise((r) => server.httpServer.close(r));
}
