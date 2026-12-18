"use strict";

// Adapted from lidge-jun/opencodex .github/scripts/pr-quality.cjs at
// 981765cbae5195a7ac7dc8bdc3b2d194a964ea9b.
const UI_ROOTS = ["apps/web/", "apps/desktop/", "apps/mobile/", "packages/bot-face/", "packages/provider-icons/", "packages/agent-cursor/"];
const FENCE = /(?:^|\n)[ \t]*(`{3,}|~{3,})[^\n]*\n[\s\S]*?^[ \t]*\1[ \t]*(?=\n|$)/gm;
const COMMENT = /<!--[\s\S]*?(?:-->|$)/g;
const OVERRIDE = /\b(?:no|not|doesn'?t|does not|never|without)\b[^.!?\n]{0,40}?\b(?:gui|ui)\b/i;
const WAIVER_LABEL = "ui-screenshot-waived";

// Tests, fixtures, docs and Go sources (a module's go/ bridge) never change what the app renders or boots.
function isProductionUiPath(path) {
  return UI_ROOTS.some(root => path.startsWith(root)) &&
    !/(?:^|\/)(?:e2e|__snapshots__|snapshots|__tests__)\//.test(path) &&
    !/\.go$/.test(path) && !/^apps\/mobile\/modules\/[^/]+\/go\//.test(path) &&
    !/\.test\.[cm]?[jt]sx?$/.test(path) && !/\.snap$/.test(path) && !/\.mdx?$/i.test(path);
}
function uiPathsChanged(paths) {
  return paths.some(path => path.startsWith("apps/mobile/") ? isMobileProductionPath(path) : isProductionUiPath(path));
}
// Narrow mobile exemptions: only the root e2e/ and snapshots/ folders, Jest folders, tests, Markdown
// and a module's Go bridge (modules/*/go). Everything else under apps/mobile can ship in the app.
function isMobileProductionPath(path) {
  return path.startsWith("apps/mobile/") &&
    !/^apps\/mobile\/(?:e2e|snapshots)\//.test(path) &&
    !/(?:^|\/)(?:__snapshots__|__tests__)\//.test(path) &&
    !/^apps\/mobile\/modules\/[^/]+\/go\//.test(path) &&
    !/\.test\.[cm]?[jt]sx?$/.test(path) && !/\.snap$/.test(path) && !/\.mdx?$/i.test(path);
}
// Every production file under apps/mobile (src, modules, plugins, app.config, index, assets,
// package and build config), not only JSX and CSS: #4433 shipped a splash-screen crash from
// apps/mobile/src/i18n/safeGT.ts, a non-TSX i18n runtime file.
function mobileProductionPathsChanged(paths) {
  return paths.some(isMobileProductionPath);
}
function isChangedFileListTruncated(count, length, headMatches = true) {
  return !headMatches || !Number.isInteger(count) || count < 0 || count > length;
}
function stripNonRenderedRegions(body) {
  return body.replace(FENCE, "").replace(COMMENT, "");
}
function hasRenderableReferenceImage(visible) {
  const definitions = new Set([...visible.matchAll(/^\s*\[([^\]]+)\]:\s*\S+/gm)].map(m => m[1].trim().toLowerCase()));
  return [...visible.matchAll(/!\[([^\]]*)\]\[([^\]]*)\]/g)].some(m => definitions.has((m[2] || m[1]).trim().toLowerCase()));
}
function hasScreenshotEvidence(body) {
  if (typeof body !== "string") return false;
  const visible = stripNonRenderedRegions(body);
  return /!\[[^\]]*\]\([^)]+\)/.test(visible) ||
    /<img\b[^>]*\bsrc\s*=\s*(?:"[^"]+"|'[^']+'|[^\s>"']+)[^>]*>/i.test(visible) ||
    hasRenderableReferenceImage(visible) ||
    /^[ \t]*https:\/\/github\.com\/user-attachments\/assets\/[a-zA-Z0-9-]+[ \t]*\r?$/m.test(visible);
}
function hasOverride(comments, author) {
  return comments.some(c => ["OWNER", "MEMBER", "COLLABORATOR"].includes(c.author_association) &&
    c.user?.login && c.user.login.toLowerCase() !== author?.toLowerCase() && typeof c.body === "string" && OVERRIDE.test(c.body));
}
// Links written by scripts/pr-evidence-upload.sh: .../<repo>/<asset commit>/pr/<number>/<head12>-<name>.
const UPLOAD_LINK = /\]\((https:\/\/raw\.githubusercontent\.com\/([A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+)\/([0-9a-f]{40})\/(pr\/(\d+)\/([0-9a-f]{12})-[A-Za-z0-9._-]+))\)/g;
// Rendered upload links for this repo, PR and exact head (never in fenced, commented or indented
// code). The workflow checks each one exists on its asset commit.
function headEvidenceAssets(body, { repo, number, headSha }) {
  if (typeof body !== "string" || typeof headSha !== "string") return [];
  return [...stripNonRenderedRegions(body).replace(/^(?: {4,}|\t).*$/gm, "").matchAll(UPLOAD_LINK)]
    .filter(m => m[2].toLowerCase() === String(repo).toLowerCase() && m[5] === String(number) && m[6] === headSha.slice(0, 12))
    .map(m => ({ commit: m[3], path: m[4] }));
}
function assess({ paths, listedLength = paths.length, count, headMatches, body, labels, comments, author, mobileEvidence = false }) {
  if (isChangedFileListTruncated(count, listedLength, headMatches)) return "incomplete_files";
  if (!uiPathsChanged(paths) || labels.includes(WAIVER_LABEL)) return null;
  // Mobile needs a verified simulator upload for this exact head; any other image or a "no UI change"
  // comment does not count: runtime changes crash before any UI.
  if (mobileProductionPathsChanged(paths)) return mobileEvidence === true ? null : "missing_mobile_simulator_screenshot";
  return hasScreenshotEvidence(body) || hasOverride(comments, author) ? null : "missing_screenshot";
}
const MESSAGES = {
  incomplete_files: {
    heading: "UI screenshot evidence required",
    reason: "The changed-file list was incomplete or the PR changed during this check. Re-run the job on the current head.",
  },
  missing_screenshot: {
    heading: "UI screenshot evidence required",
    reason: `Drag an image or short video of the UI change into the PR description, or upload it with scripts/pr-evidence-upload.sh <pr-number> <file>. Never commit screenshots to the branch. A maintainer may apply the ${WAIVER_LABEL} label or comment “no UI change”; after a comment, re-run this job.`,
  },
  missing_mobile_simulator_screenshot: {
    heading: "iOS Simulator screenshot evidence required (mobile production change)",
    reason: `This PR changes production code under apps/mobile/. Boot the iOS Simulator (GOAT Dev iPhone or iPhone 17e) with the Hermes build of the current head, confirm the app gets past the splash screen into the live UI with no JS errors, capture a screenshot (xcrun simctl io booted screenshot shot.png), and run scripts/pr-evidence-upload.sh <pr-number> shot.png from that head checkout. Evidence counts only for the current head: after every push, boot and upload again. Without push access (fork), a maintainer boots this head and uploads the screenshot. Never commit screenshots to the branch. A "no UI change" comment or another image does not count for mobile: runtime, i18n and startup files can crash before any UI renders (#4433). The ${WAIVER_LABEL} label is only for test or refactor PRs with zero runtime change.`,
  },
};
function evidenceMessage(result) {
  return MESSAGES[result];
}
module.exports = { uiPathsChanged, mobileProductionPathsChanged, isChangedFileListTruncated, stripNonRenderedRegions, hasRenderableReferenceImage, hasScreenshotEvidence, hasOverride, headEvidenceAssets, assess, evidenceMessage };
