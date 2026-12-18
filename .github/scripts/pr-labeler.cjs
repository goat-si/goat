"use strict";

/**
 * Deterministic PR labels from metadata only: the title, the commit subjects and the changed file names.
 * No PR code is checked out or run. The type label is kept in sync with the title (one type label, bot-owned until
 * a person changes it); area and OS labels are only added. Called from .github/workflows/pr-labeler.yml.
 * Type rules adapted from lidge-jun/opencodex .github/scripts/pr-labeler.cjs.
 */

const t = require("./triage-labels.cjs");
const { ensureLabels } = require("./label-sync.cjs");

const DOCS_PATH = /^docs\/|\.mdx?$|^(?:LICENSE|NOTICE)$/;
const SUPPORTING = new Set(["chore", "documentation"]);

function detectTypeLabelFromTitle(title) {
  return t.typeFromTitle(title);
}

/**
 * Type from commit subjects for a title that does not classify. chore and documentation only support another type
 * (lanes add test, fmt and devlog commits to every fix); a real mix such as fix plus feat stays unlabeled.
 */
function detectTypeLabelFromCommits(messages) {
  const types = new Set();
  for (const message of Array.isArray(messages) ? messages : []) {
    const detected = t.typeFromTitle(String(message ?? "").split("\n")[0]);
    if (detected) types.add(detected);
  }
  const main = [...types].filter((type) => !SUPPORTING.has(type));
  if (main.length === 1) return main[0];
  if (main.length > 1) return null;
  if (types.size === 1) return [...types][0];
  return types.has("documentation") && types.has("chore") ? "chore" : null;
}

function areaLabelsFromPaths(paths) {
  const out = new Set();
  for (const raw of Array.isArray(paths) ? paths : []) {
    const path = String(raw ?? "");
    if (t.MANIFEST_PATH.test(path)) continue;
    const rule = t.AREA_PATH_RULES.find(([pattern]) => pattern.test(path));
    if (rule) for (const label of rule[1]) out.add(label);
  }
  return [...out];
}

function areaLabelsFromTitle(title) {
  return [...t.scopeAreas(title)];
}

function osLabelsFromPaths(paths) {
  const out = new Set();
  for (const raw of Array.isArray(paths) ? paths : []) {
    for (const [pattern, label] of t.OS_PATH_RULES) if (pattern.test(String(raw ?? ""))) out.add(label);
  }
  return [...out];
}

function planPrLabels({ title, files, currentLabels, events, commitMessages } = {}) {
  const paths = Array.isArray(files) ? files.map((f) => String(f ?? "")) : [];
  const current = new Set(t.labelsOf(currentLabels));
  const touched = t.humanTouchedGroups(events);
  const docsOnly = paths.length > 0 && paths.every((path) => DOCS_PATH.test(path));
  const type = detectTypeLabelFromTitle(title) ?? detectTypeLabelFromCommits(commitMessages) ?? (docsOnly ? "documentation" : null);

  const add = new Set();
  const remove = [];
  if (type && !touched.has("type")) {
    for (const label of t.TYPE_LABELS) if (label !== type && current.has(label)) remove.push(label);
    if (!current.has(type)) add.add(type);
  }
  if (!touched.has("area")) {
    for (const label of [...areaLabelsFromPaths(paths), ...areaLabelsFromTitle(title)]) if (!current.has(label)) add.add(label);
  }
  if (!touched.has("os")) {
    for (const label of osLabelsFromPaths(paths)) if (!current.has(label)) add.add(label);
  }
  return { type, add: [...add], remove, skippedGroups: [...touched].sort() };
}

async function runPrLabeler({ github, context, core }) {
  const { owner, repo } = context.repo;
  const pull_number = context.payload.pull_request.number;
  // Live reads: the title or the files can change while this job waits in its concurrency group.
  const { data: pr } = await github.rest.pulls.get({ owner, repo, pull_number });
  if (pr.state && pr.state !== "open") {
    core.info("PR #" + pull_number + " is not open; nothing to label.");
    return null;
  }
  const files = await github.paginate(github.rest.pulls.listFiles, { owner, repo, pull_number, per_page: 100 });
  const commits = await github.paginate(github.rest.pulls.listCommits, { owner, repo, pull_number, per_page: 100 });
  const events = await github.paginate(github.rest.issues.listEvents, { owner, repo, issue_number: pull_number, per_page: 100 });
  const plan = planPrLabels({
    title: pr.title,
    files: files.flatMap((f) => [f.filename, ...(f.previous_filename ? [f.previous_filename] : [])]),
    currentLabels: pr.labels,
    events,
    commitMessages: commits.map((c) => c.commit?.message || ""),
  });
  if (plan.skippedGroups.length) core.info("PR #" + pull_number + ": left to maintainers: " + plan.skippedGroups.join(", "));
  for (const name of plan.remove) {
    try {
      await github.rest.issues.removeLabel({ owner, repo, issue_number: pull_number, name });
      core.info("PR #" + pull_number + ": removed " + name);
    } catch (err) {
      if (err.status !== 404) throw err; // already removed
    }
  }
  if (plan.add.length) {
    await ensureLabels(github, { owner, repo }, plan.add);
    await github.rest.issues.addLabels({ owner, repo, issue_number: pull_number, labels: plan.add });
    core.info("PR #" + pull_number + ": added " + plan.add.join(", "));
  } else if (!plan.remove.length) {
    core.info("PR #" + pull_number + ": no label changes.");
  }
  return plan;
}

module.exports = {
  detectTypeLabelFromTitle,
  detectTypeLabelFromCommits,
  areaLabelsFromPaths,
  areaLabelsFromTitle,
  osLabelsFromPaths,
  planPrLabels,
  runPrLabeler,
};
