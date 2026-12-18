"use strict";

/**
 * Deterministic issue triage: type, area, OS and priority labels from the issue title (and a declared severity in
 * the body). Labels are only added: a type or priority already present stays, and any group a person has edited
 * is left alone. Called from .github/workflows/issue-triage.yml through actions/github-script.
 */

const t = require("./triage-labels.cjs");
const { ensureLabels } = require("./label-sync.cjs");

const MAX_BODY = 4000;

const BUG_WORDS = /\b(?:fails?|failing|failed|crash(?:es|ed)?|broken|errors?|bug|regression|never|wrong|doesn'?t|does not|can'?t|cannot|not working|stuck|hangs?|freez(?:e|es)|missing|silently|incorrect|leaks?|loses?)\b/i;
const ENHANCEMENT_WORDS = /\b(?:add|support for|allow|feature request|ability to|let (?:me|users)|option to|proposal|rfc)\b/i;
const DOC_WORDS = /\b(?:docs?|documentation|readme)\b/i;
const P0_TITLE = /\bdata loss\b|\bloses? (?:user |all )?data\b|\bauth(?:entication)? bypass\b|\bremote code execution\b|\b(?:security )?vulnerabilit(?:y|ies)\b|\b(?:leak\w*|expos\w*|print(?:s|ed|ing)?|dump\w*|logs|logged|disclos\w*)\b[^\n]{0,60}\b(?:credentials?|secrets?|tokens?|passwords?|api keys?)\b|\b(?:credentials?|secrets?|tokens?|passwords?|api keys?)\b[^\n]{0,60}\b(?:leak\w*|expos\w*|printed|dumped|logged|disclosed|in plain ?text)\b/i;
const P1_TITLE = /\b(?:crash(?:es|ed)?|data corruption|hangs?|freez(?:e|es)|cannot (?:start|launch|open|connect)|won'?t (?:start|launch|open)|fails? on all|regression|release[- ]blocker)\b|100%/i;
// "Severity: P2", or a heading with the value up to two blank lines below it. [ \t]* keeps the match linear.
const DECLARED = /\b(?:severity|priority)\b[^\n]{0,40}(?:[ \t]*\r?\n){0,3}[ \t]*[^\n]{0,20}?\bP([0-3])\b/i;

/** Leading [Tag] groups of an issue title and the rest of it. */
function splitTags(title) {
  let rest = t.cleanText(title);
  const tags = [];
  for (let i = 0; i < 4; i++) {
    const m = rest.match(/^\s*\[([^\]]{1,60})\]\s*:?\s*/);
    if (!m) break;
    tags.push(m[1].trim().toLowerCase().replace(/\s+/g, " "));
    rest = rest.slice(m[0].length);
  }
  return { tags, rest };
}

function typeFromTags(tags) {
  for (const tag of tags) {
    const whole = t.lookup(t.TAG_TO_TYPE, tag);
    if (whole) return whole;
    for (const token of tag.split(/[-_\s/]+/)) {
      const hit = t.lookup(t.TAG_TO_TYPE, token);
      if (hit) return hit;
    }
  }
  return null;
}

function classifyIssue({ title, body } = {}) {
  const { tags, rest } = splitTags(title);
  const plain = t.stripQuoted(rest);
  let type = typeFromTags(tags) || t.typeFromTitle(rest);
  if (!type && BUG_WORDS.test(plain)) type = "bug";
  if (!type && DOC_WORDS.test(plain)) type = "documentation";
  if (!type && ENHANCEMENT_WORDS.test(plain)) type = "enhancement";

  const tagText = tags.join(" ");
  const areas = new Set([...t.matchAll(t.AREA_TITLE_RULES, plain), ...t.scopeAreas(rest)]);
  for (const tag of tags) for (const token of tag.split(/[-_\s/]+/)) {
    const hit = t.lookup(t.SCOPE_AREAS, token);
    if (hit) areas.add(hit);
  }
  const os = t.matchAll(t.OS_TITLE_RULES, tagText + " " + plain);
  const priority = detectIssuePriority({ title: plain, body, type });
  return { type, areas: [...areas], os: [...os], priority };
}

/** Priority hint: P0 needs security or data-loss evidence in the title; a declared P0 alone becomes P1. */
function detectIssuePriority({ title, body, type } = {}) {
  const plain = t.stripQuoted(title);
  if (P0_TITLE.test(plain)) return "priority: P0";
  const declared = String(body ?? "").slice(0, MAX_BODY).match(DECLARED);
  if (declared) return "priority: P" + (declared[1] === "0" ? "1" : declared[1]);
  if (type === "bug" && P1_TITLE.test(plain)) return "priority: P1";
  return null;
}

function planIssueLabels({ title, body, currentLabels, events } = {}) {
  const current = new Set(t.labelsOf(currentLabels));
  const touched = t.humanTouchedGroups(events);
  const found = classifyIssue({ title, body });
  const add = new Set();
  const hasGroup = (names) => [...names].some((name) => current.has(name));
  if (found.type && !touched.has("type") && !hasGroup(t.TYPE_LABELS)) add.add(found.type);
  if (found.priority && !touched.has("priority") && !hasGroup(t.PRIORITY_LABELS)) add.add(found.priority);
  if (!touched.has("area")) for (const label of found.areas) if (!current.has(label)) add.add(label);
  if (!touched.has("os")) for (const label of found.os) if (!current.has(label)) add.add(label);
  return { add: [...add], found, skippedGroups: [...touched].sort() };
}

async function readIssue(github, owner, repo, issue_number) {
  const { data: issue } = await github.rest.issues.get({ owner, repo, issue_number });
  const events = await github.paginate(github.rest.issues.listEvents, { owner, repo, issue_number, per_page: 100 });
  return { issue, input: { title: issue.title, body: issue.body, currentLabels: issue.labels, events } };
}

async function runIssueTriage({ github, context, core }) {
  const { owner, repo } = context.repo;
  const issue_number = context.payload.issue.number;
  if (context.payload.issue.pull_request) return null;
  // Read the live issue: the event payload can be older than an edit made while this job queued.
  const first = await readIssue(github, owner, repo, issue_number);
  if (first.issue.pull_request || first.issue.state !== "open") {
    core.info("Issue #" + issue_number + " is not an open issue; nothing to label.");
    return null;
  }
  let plan = planIssueLabels(first.input);
  if (plan.add.length) {
    await ensureLabels(github, { owner, repo }, plan.add);
    // Re-read right before writing so a person's label change made meanwhile wins.
    plan = planIssueLabels((await readIssue(github, owner, repo, issue_number)).input);
  }
  if (plan.skippedGroups.length) core.info("Issue #" + issue_number + ": left to maintainers: " + plan.skippedGroups.join(", "));
  if (!plan.add.length) {
    core.info("Issue #" + issue_number + ": no new labels.");
    return plan;
  }
  await ensureLabels(github, { owner, repo }, plan.add);
  // One call for every label: one write, never a label-by-label series.
  await github.rest.issues.addLabels({ owner, repo, issue_number, labels: plan.add });
  core.info("Issue #" + issue_number + ": added " + plan.add.join(", "));
  return plan;
}

module.exports = { splitTags, classifyIssue, detectIssuePriority, planIssueLabels, runIssueTriage };
