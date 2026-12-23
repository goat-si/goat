"use strict";

// Adapted from lidge-jun/opencodex .github/scripts/pr-quality.cjs at
// 981765cbae5195a7ac7dc8bdc3b2d194a964ea9b.
const UI_ROOTS = ["apps/web/", "apps/desktop/", "apps/mobile/", "packages/bot-face/", "packages/provider-icons/", "packages/agent-cursor/"];
const FENCE = /(?:^|\n)[ \t]*(`{3,}|~{3,})[^\n]*\n[\s\S]*?^[ \t]*\1[ \t]*(?=\n|$)/gm;
const COMMENT = /<!--[\s\S]*?(?:-->|$)/g;
const OVERRIDE = /\b(?:no|not|doesn'?t|does not|never|without)\b[^.!?\n]{0,40}?\b(?:gui|ui)\b/i;
const WAIVER_LABEL = "ui-screenshot-waived";
// Web, desktop and RN mobile rules apply to pull requests into goat2 only; the native rule applies on every base.
const LEGACY_BASE = "goat2";
// Native iOS and Android pull requests numbered below this were opened before the native rule and are never failed
// by it, also after a retarget to goat2. It is the number of the pull request that added the rule.
const NATIVE_EVIDENCE_FROM_PR = 6523;
const NATIVE_ROOTS = ["apps/mobile-ios/", "apps/mobile-android/"];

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
// Native production = anything under the two native app roots except tests (apps/mobile-ios/Tests, and every Android
// test source set directly under a module's src/: src/test, src/androidTest and the same names followed by a
// capitalised variant such as src/testPreviewDebug, src/testRelease or src/androidTestDebug; src/testing or a package
// directory inside src/main is not one), Markdown and .gitignore files (they change what git tracks, never the
// build). Build config counts, the Gradle wrapper included: it picks the Gradle that builds the APK. Variant main
// source sets (src/debug, src/previewDebug) ship in the APK and count.
function isNativeProductionPath(path) {
  return NATIVE_ROOTS.some(root => path.startsWith(root)) &&
    !/^apps\/mobile-ios\/Tests\//.test(path) &&
    !/^apps\/mobile-android\/(?:(?!src\/)[^/]+\/)*src\/(?:test|androidTest)(?:[A-Z][A-Za-z0-9]*)?\//.test(path) &&
    !/\.mdx?$/i.test(path) && !/(?:^|\/)\.gitignore$/.test(path);
}
function nativeProductionPathsChanged(paths) {
  return paths.some(isNativeProductionPath);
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
// mobileEvidence: a scripts/pr-evidence-upload.sh asset for the current head exists (checked by the workflow).
// It is the proof for both the RN mobile and the native rule.
function assess({ paths, listedLength = paths.length, count, headMatches, body, labels, comments, author, mobileEvidence = false, baseRef, number }) {
  if (!Number.isInteger(NATIVE_EVIDENCE_FROM_PR) || NATIVE_EVIDENCE_FROM_PR <= 0) throw new TypeError("NATIVE_EVIDENCE_FROM_PR must be a positive integer");
  if (typeof baseRef !== "string" || baseRef === "") throw new TypeError("assess needs the pull request base ref");
  if (!Number.isInteger(number) || number <= 0) throw new TypeError("assess needs the pull request number");
  // A head that moved during the check fails even with the waiver. A list GitHub cut off (it returns at most 3000
  // files) does not: the waiver covers every path, so a removal of thousands of files can still pass.
  if (!headMatches) return "incomplete_files";
  if (labels.includes(WAIVER_LABEL)) return null;
  if (isChangedFileListTruncated(count, listedLength, headMatches)) return "incomplete_files";
  const legacy = baseRef === LEGACY_BASE;
  const mobile = legacy && mobileProductionPathsChanged(paths);
  const native = number >= NATIVE_EVIDENCE_FROM_PR && nativeProductionPathsChanged(paths);
  // Mobile and native need a verified upload for this exact head; any other image or a "no UI change"
  // comment does not count: runtime changes crash before any UI.
  if (mobile || native) {
    if (mobileEvidence === true) return null;
    return mobile && native ? "missing_mobile_and_native_screenshot" : mobile ? "missing_mobile_simulator_screenshot" : "missing_native_screenshot";
  }
  if (!legacy || !uiPathsChanged(paths)) return null;
  return hasScreenshotEvidence(body) || hasOverride(comments, author) ? null : "missing_screenshot";
}
const MOBILE_REASON = `This PR changes production code under apps/mobile/. Boot the iOS Simulator (GOAT Dev iPhone or iPhone 17e) with the Hermes build of the current head, confirm the app gets past the splash screen into the live UI with no JS errors, capture a screenshot (xcrun simctl io booted screenshot shot.png), and run scripts/pr-evidence-upload.sh <pr-number> shot.png from that head checkout. Evidence counts only for the current head: after every push, boot and upload again. Without push access (fork), a maintainer boots this head and uploads the screenshot. Never commit screenshots to the branch. A "no UI change" comment or another image does not count for mobile: runtime, i18n and startup files can crash before any UI renders (#4433). The ${WAIVER_LABEL} label is only for test or refactor PRs with zero runtime change.`;
const NATIVE_REASON = `This PR changes production code under apps/mobile-ios/ or apps/mobile-android/. Capture the changed screen in Light and Dark from the current head on the iOS Simulator (GOAT Dev iPhone) or the Android emulator (goat-dev). When the screen is not reachable in the app yet, render it headless from the head (ImageRenderer or UIHostingController on iOS, Roborazzi or Robolectric on Android) and label it headless in the description. Upload with scripts/pr-evidence-upload.sh <pr-number> <png...> from that head checkout. Evidence counts only for the current head: after every push, capture and upload again. Never commit screenshots to the branch. A "no UI change" comment or another image does not count. The ${WAIVER_LABEL} label is only for pull requests with zero runtime change.`;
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
    reason: MOBILE_REASON,
  },
  missing_native_screenshot: {
    heading: "Native app screenshot evidence required (iOS or Android production change)",
    reason: NATIVE_REASON,
  },
  missing_mobile_and_native_screenshot: {
    heading: "iOS Simulator and native app screenshot evidence required (mobile and native production change)",
    reason: `${MOBILE_REASON} ${NATIVE_REASON}`,
  },
};
function evidenceMessage(result) {
  return MESSAGES[result];
}
module.exports = { NATIVE_EVIDENCE_FROM_PR, uiPathsChanged, mobileProductionPathsChanged, nativeProductionPathsChanged, isChangedFileListTruncated, stripNonRenderedRegions, hasRenderableReferenceImage, hasScreenshotEvidence, hasOverride, headEvidenceAssets, assess, evidenceMessage };
