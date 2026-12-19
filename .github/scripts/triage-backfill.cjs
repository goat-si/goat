#!/usr/bin/env node
"use strict";

/**
 * Backfill triage labels on open issues and PRs with the same code the workflows run.
 *
 *   node .github/scripts/triage-backfill.cjs --repo goat-si/goat            # dry run: print the plan
 *   node .github/scripts/triage-backfill.cjs --repo goat-si/goat --apply    # create missing labels, add/remove
 *   ... --number 6312 --number 6333                                         # only these numbers
 *
 * Uses the gh CLI (argument arrays, never a shell). Labels applied this way come from the maintainer's account,
 * so the workflows treat those groups as set by a person afterwards, and each label event on an open PR restarts
 * that PR's CI run (ci.yml listens to labeled). Apply to PRs when their CI is idle, or pass --number.
 */

const { execFileSync } = require("node:child_process");
const { runIssueTriage } = require("./issue-triage.cjs");
const { runPrLabeler } = require("./pr-labeler.cjs");

const MAX_PAGES = 200;

function httpStatus(error) {
  const text = String(error?.stderr ?? "") + String(error?.message ?? "");
  const m = text.match(/HTTP (\d{3})/);
  return m ? Number(m[1]) : undefined;
}

/** The subset of the Octokit client the triage scripts use, backed by gh api. Writes are recorded on a dry run. */
function ghClient({ repo, apply, exec = execFileSync, log = () => {} }) {
  const api = (route, { method = "GET", body } = {}) => {
    const args = ["api", "-X", method, "-H", "Accept: application/vnd.github+json", route];
    if (body !== undefined) args.push("--input", "-");
    try {
      const out = exec("gh", args, { encoding: "utf8", input: body === undefined ? undefined : JSON.stringify(body), stdio: ["pipe", "pipe", "pipe"], maxBuffer: 64 * 1024 * 1024 });
      return { data: out.trim() ? JSON.parse(out) : null };
    } catch (error) {
      const err = new Error("gh api " + method + " " + route + " failed");
      err.status = httpStatus(error);
      throw err;
    }
  };
  const write = (route, opts, describe) => {
    log(describe);
    return apply ? api(route, opts) : { data: null };
  };
  const base = "repos/" + repo;
  const q = (params) => {
    const keep = Object.entries(params).filter(([k]) => ["per_page", "page"].includes(k));
    return keep.length ? "?" + keep.map(([k, v]) => k + "=" + encodeURIComponent(v)).join("&") : "";
  };
  return {
    paginate: async (fn, params) => {
      const all = [];
      for (let page = 1; ; page++) {
        // Stop loudly instead of planning from a silently truncated list or event history.
        if (page > MAX_PAGES) throw new Error("pagination exceeded " + MAX_PAGES + " pages; refusing to plan from a partial list");
        const { data } = await fn({ ...params, page });
        all.push(...data);
        if (data.length < (params.per_page || 30)) return all;
      }
    },
    rest: {
      issues: {
        get: async ({ issue_number }) => api(base + "/issues/" + issue_number),
        listEvents: async (p) => api(base + "/issues/" + p.issue_number + "/events" + q(p)),
        getLabel: async ({ name }) => api(base + "/labels/" + encodeURIComponent(name)),
        createLabel: async ({ name, color, description }) =>
          write(base + "/labels", { method: "POST", body: { name, color, description } }, "create label " + name),
        addLabels: async ({ issue_number, labels }) =>
          write(base + "/issues/" + issue_number + "/labels", { method: "POST", body: { labels } }, "#" + issue_number + " + " + labels.join(", ")),
        removeLabel: async ({ issue_number, name }) =>
          write(base + "/issues/" + issue_number + "/labels/" + encodeURIComponent(name), { method: "DELETE" }, "#" + issue_number + " - " + name),
      },
      pulls: {
        get: async ({ pull_number }) => api(base + "/pulls/" + pull_number),
        listFiles: async (p) => api(base + "/pulls/" + p.pull_number + "/files" + q(p)),
        listCommits: async (p) => api(base + "/pulls/" + p.pull_number + "/commits" + q(p)),
      },
    },
  };
}

function parseArgs(argv) {
  const opts = { repo: "", apply: false, numbers: [] };
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === "--apply") opts.apply = true;
    else if (arg === "--repo") opts.repo = argv[++i] || "";
    else if (arg === "--number") opts.numbers.push(Number(argv[++i]));
    else throw new Error("unknown argument: " + arg);
  }
  if (!/^[\w.-]+\/[\w.-]+$/.test(opts.repo)) throw new Error("--repo owner/name is required");
  if (opts.numbers.some((n) => !Number.isInteger(n) || n <= 0)) throw new Error("--number takes a positive integer");
  return opts;
}

async function backfill({ repo, apply, numbers, exec = execFileSync, print = console.log }) {
  const github = ghClient({ repo, apply, exec, log: (line) => print("  " + (apply ? "" : "[dry run] ") + line) });
  const [owner, name] = repo.split("/");
  const items = numbers.length
    ? await Promise.all(numbers.map(async (number) => (await github.rest.issues.get({ issue_number: number })).data))
    : await github.paginate(
      (p) => ({ data: JSON.parse(exec("gh", ["api", "repos/" + repo + "/issues?state=open&per_page=" + p.per_page + "&page=" + p.page], { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 })) }),
      { per_page: 100 },
    );
  const results = [];
  for (const item of items) {
    const isPr = Boolean(item.pull_request);
    print((isPr ? "PR" : "Issue") + " #" + item.number);
    const core = { info: () => {} };
    const context = { repo: { owner, repo: name }, payload: isPr ? { pull_request: { number: item.number } } : { issue: { number: item.number } } };
    const plan = isPr ? await runPrLabeler({ github, context, core }) : await runIssueTriage({ github, context, core });
    results.push({ number: item.number, kind: isPr ? "pr" : "issue", add: plan?.add ?? [], remove: plan?.remove ?? [] });
  }
  return results;
}

if (require.main === module) {
  backfill(parseArgs(process.argv.slice(2))).catch((error) => {
    console.error(error.message);
    process.exitCode = 1;
  });
}

module.exports = { ghClient, parseArgs, backfill, httpStatus, MAX_PAGES };
