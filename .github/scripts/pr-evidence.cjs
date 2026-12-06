"use strict";

// Adapted from lidge-jun/opencodex .github/scripts/pr-quality.cjs at
// 981765cbae5195a7ac7dc8bdc3b2d194a964ea9b.
const UI_ROOTS = ["apps/web/", "apps/desktop/", "apps/mobile/", "packages/bot-face/", "packages/provider-icons/", "packages/agent-cursor/"];
const FENCE = /(?:^|\n)[ \t]*(`{3,}|~{3,})[^\n]*\n[\s\S]*?^[ \t]*\1[ \t]*(?=\n|$)/gm;
const COMMENT = /<!--[\s\S]*?(?:-->|$)/g;
const OVERRIDE = /\b(?:no|not|doesn'?t|does not|never|without)\b[^.!?\n]{0,40}?\b(?:gui|ui)\b/i;

function uiPathsChanged(paths) {
  return paths.some(path => UI_ROOTS.some(root => path.startsWith(root)) &&
    !/(?:^|\/)(?:e2e|__snapshots__|snapshots)\//.test(path) &&
    !/\.go$/.test(path) && !/^apps\/mobile\/modules\/[^/]+\/go\//.test(path) &&
    !/\.test\.[cm]?[jt]sx?$/.test(path) && !/\.snap$/.test(path));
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
function assess({ paths, listedLength = paths.length, count, headMatches, body, labels, comments, author }) {
  if (isChangedFileListTruncated(count, listedLength, headMatches)) return "incomplete_files";
  if (!uiPathsChanged(paths) || labels.includes("ui-screenshot-waived") || hasOverride(comments, author) || hasScreenshotEvidence(body)) return null;
  return "missing_screenshot";
}
module.exports = { uiPathsChanged, isChangedFileListTruncated, stripNonRenderedRegions, hasRenderableReferenceImage, hasScreenshotEvidence, hasOverride, assess };
