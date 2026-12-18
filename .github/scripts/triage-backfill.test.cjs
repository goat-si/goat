"use strict";
const { test } = require("node:test");
const assert = require("node:assert/strict");
const { ghClient, parseArgs, httpStatus, backfill, MAX_PAGES } = require("./triage-backfill.cjs");

test("parseArgs requires a repo and positive numbers", () => {
  assert.deepEqual(parseArgs(["--repo", "goat-si/goat", "--apply", "--number", "7"]), { repo: "goat-si/goat", apply: true, numbers: [7] });
  assert.throws(() => parseArgs([]), /--repo/);
  assert.throws(() => parseArgs(["--repo", "goat-si/goat;rm"]), /--repo/);
  assert.throws(() => parseArgs(["--repo", "a/b", "--number", "x"]), /positive/);
  assert.throws(() => parseArgs(["--repo", "a/b", "--force"]), /unknown/);
});

test("the gh client passes argument arrays, maps HTTP errors and records writes on a dry run", async () => {
  const calls = [];
  const exec = (cmd, args, opts) => {
    calls.push({ cmd, args, input: opts.input });
    if (args.includes("repos/o/r/labels/os%3Aios")) {
      const err = new Error("Command failed");
      err.stderr = "gh: Not Found (HTTP 404)";
      throw err;
    }
    return "{\"name\":\"bug\"}";
  };
  const log = [];
  const dry = ghClient({ repo: "o/r", apply: false, exec, log: (l) => log.push(l) });
  assert.deepEqual((await dry.rest.issues.getLabel({ name: "bug" })).data, { name: "bug" });
  await assert.rejects(dry.rest.issues.getLabel({ name: "os:ios" }), (err) => err.status === 404);
  await dry.rest.issues.addLabels({ issue_number: 5, labels: ["bug"] });
  assert.equal(calls.length, 2, "a dry run never writes");
  assert.deepEqual(log, ["#5 + bug"]);
  for (const call of calls) assert.equal(call.cmd, "gh");

  const live = ghClient({ repo: "o/r", apply: true, exec, log: () => {} });
  await live.rest.issues.addLabels({ issue_number: 5, labels: ["bug", "area:web"] });
  const last = calls.at(-1);
  assert.deepEqual(last.args.slice(0, 5), ["api", "-X", "POST", "-H", "Accept: application/vnd.github+json"]);
  assert.equal(last.args[5], "repos/o/r/issues/5/labels");
  assert.deepEqual(JSON.parse(last.input), { labels: ["bug", "area:web"] });
});

test("paginate stops at a short page", async () => {
  const client = ghClient({ repo: "o/r", apply: false, exec: () => "[]" });
  const pages = [];
  const all = await client.paginate(async ({ page }) => { pages.push(page); return { data: page === 1 ? [1, 2] : [3] }; }, { per_page: 2 });
  assert.deepEqual(all, [1, 2, 3]);
  assert.deepEqual(pages, [1, 2]);
  assert.equal(httpStatus({ stderr: "HTTP 422" }), 422);
  assert.equal(httpStatus({}), undefined);
});

test("paginate refuses to plan from a list longer than its page limit", async () => {
  const client = ghClient({ repo: "o/r", apply: false, exec: () => "[]" });
  await assert.rejects(client.paginate(async () => ({ data: [1, 2] }), { per_page: 2 }), new RegExp("exceeded " + MAX_PAGES));
});

test("--number reads those items directly and never lists the repository", async () => {
  const routes = [];
  const exec = (cmd, args) => {
    const route = args.find((a) => a.startsWith("repos/"));
    routes.push(route);
    if (route === "repos/o/r/issues/4100") return JSON.stringify({ number: 4100, state: "open", title: "dev merge record", body: "", labels: [] });
    if (route.startsWith("repos/o/r/issues/4100/events")) return "[]";
    throw new Error("unexpected route " + route);
  };
  const results = await backfill({ repo: "o/r", apply: false, numbers: [4100], exec, print: () => {} });
  assert.deepEqual(results, [{ number: 4100, kind: "issue", add: [], remove: [] }]);
  assert.ok(!routes.some((r) => r.includes("state=open")), "listed the repository");
});
