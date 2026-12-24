#!/usr/bin/env node
// Composer autocomplete benchmark: what one keystroke costs in the "@", "$" and "/" menus with thousands of threads.
//
//   node apps/web/scripts/composer-autocomplete-bench.mjs              print the table (2,500 and 5,000 threads)
//   node apps/web/scripts/composer-autocomplete-bench.mjs --json <f>   also write the numbers as JSON
//
// Types each query one character at a time through the same item builders the menu calls. Besides the time it counts,
// per keystroke, the thread cards whose title was read and the strings Unicode-normalized: those do not depend on the
// machine. "card published" is one running thread's card changing while the menu stays open.
import { writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { createServer } from "vite";

const webRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const ROUNDS = 7;
const jsonAt = process.argv.indexOf("--json");

process.env.NODE_ENV = "production";
const server = await createServer({ root: webRoot, mode: "production", logLevel: "error", server: { middlewareMode: true, hmr: false, ws: false }, appType: "custom" });
try {
  const load = (file) => server.ssrLoadModule(file);
  const corpus = await load("/src/test/composerAutocompleteCorpus.ts");
  const { buildUnifiedAtMentionItems } = await load("/src/composer/composerUnifiedMentions.ts");
  const { buildSkillTriggerItems, buildSlashMenuItems } = await load("/src/composer/composerSkillSlashSources.ts");

  const counts = { titles: 0, normalized: 0 };
  const normalize = String.prototype.normalize;
  String.prototype.normalize = function countedNormalize(form) {
    counts.normalized += 1;
    return normalize.call(this, form);
  };
  const counted = (card) => {
    const { title } = card;
    return Object.defineProperty({ ...card }, "title", { enumerable: true, get: () => { counts.titles += 1; return title; } });
  };

  const skills = corpus.corpusSkills(300);
  const commands = corpus.corpusCommands(100);
  const paths = corpus.corpusPaths(50);
  const providers = corpus.corpusProviders();
  const percentile = (values, p) => [...values].sort((a, b) => a - b)[Math.min(values.length - 1, Math.floor(values.length * p))];
  const shared = { globalSkills: [], disabledGlobalSkills: [], disabledBuiltInSkills: [], providerDriver: "codex", catalogSkills: skills, now: corpus.CORPUS_NOW, getUsage: () => undefined };

  const runs = [];
  for (const threads of [2500, 5000]) {
    const plain = corpus.corpusCards(threads);
    const at = (query, cards) => buildUnifiedAtMentionItems({ ...shared, locale: "en", rawQuery: query, cwd: "/home/dev/goat", threadId: Object.keys(cards)[0], pathEntries: paths, browserTabs: null, cards, bots: [], searchedThreads: [], providers, computerUseTargets: null });
    const skill = (query) => buildSkillTriggerItems({ ...shared, query });
    const slash = (query) => buildSlashMenuItems({ ...shared, locale: "en", query, rangeStart: 0, sideChatAvailable: true, canFork: true, showSkillsInSlashMenu: true, providerSlashCommands: commands });
    const typed = (text) => Array.from({ length: text.length + 1 }, (_, i) => text.slice(0, i));
    const scenarios = [
      ["@ (typing composer)", typed("composer"), at],
      ["@ (typing 자동완성)", typed("자동완성"), at],
      ["@thread:rev", ["thread:", "thread:r", "thread:re", "thread:rev"], at],
      ["$ (typing review)", typed("review"), skill],
      ["/ (typing review)", typed("review"), slash],
    ];
    for (const [name, queries, build] of scenarios) {
      // A fresh copy of the cards per scenario: its first keystroke pays for whatever the menu keeps per card.
      const cards = Object.fromEntries(Object.entries(plain).map(([key, card]) => [key, counted(card)]));
      const first = [];
      const warm = [];
      let work = { titles: 0, normalized: 0 };
      let keys = 0;
      for (let round = 0; round < ROUNDS; round += 1) {
        for (const query of queries) {
          counts.titles = 0;
          counts.normalized = 0;
          const start = performance.now();
          build(query, cards);
          const took = performance.now() - start;
          if (round === 0) first.push(took);
          else {
            warm.push(took);
            keys += 1;
            work = { titles: work.titles + counts.titles, normalized: work.normalized + counts.normalized };
          }
        }
      }
      runs.push({ threads, scenario: name, firstPassMaxMs: Math.max(...first), p50Ms: percentile(warm, 0.5), p95Ms: percentile(warm, 0.95), maxMs: Math.max(...warm), titlesPerKey: Math.round(work.titles / keys), normalizedPerKey: Math.round(work.normalized / keys) });
      if (build !== at || name !== scenarios[0][0]) continue;
      const published = [];
      let live = cards;
      let titles = 0;
      let normalized = 0;
      const keysOfCards = Object.keys(cards);
      for (let i = 0; i < 40; i += 1) {
        const key = keysOfCards[(i * 37) % 200];
        live = { ...live, [key]: counted({ ...plain[key], cardSeq: 100_000 + i }) };
        counts.titles = 0;
        counts.normalized = 0;
        const start = performance.now();
        build("comp", live);
        published.push(performance.now() - start);
        titles += counts.titles;
        normalized += counts.normalized;
      }
      runs.push({ threads, scenario: "@comp open, card published", firstPassMaxMs: published[0], p50Ms: percentile(published, 0.5), p95Ms: percentile(published, 0.95), maxMs: Math.max(...published), titlesPerKey: Math.round(titles / 40), normalizedPerKey: Math.round(normalized / 40) });
    }
  }
  String.prototype.normalize = normalize;
  console.log("| Threads | Menu | First pass max | p50 | p95 | Max | Card titles read / key | Strings normalized / key |");
  console.log("|---|---|---|---|---|---|---|---|");
  for (const run of runs) {
    const ms = (value) => `${value.toFixed(value < 10 ? 2 : 1)} ms`;
    console.log(`| ${run.threads} | ${run.scenario} | ${ms(run.firstPassMaxMs)} | ${ms(run.p50Ms)} | ${ms(run.p95Ms)} | ${ms(run.maxMs)} | ${run.titlesPerKey} | ${run.normalizedPerKey} |`);
  }
  if (jsonAt !== -1) writeFileSync(process.argv[jsonAt + 1], `${JSON.stringify(runs, null, 2)}\n`);
} finally {
  await server.close();
}
