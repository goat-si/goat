"use strict";
const { test } = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const e = require("./pr-evidence.cjs");

test("UI paths exclude tests, snapshots and non-UI Go code", () => {
  for (const root of ["apps/web", "apps/desktop", "apps/mobile", "packages/bot-face", "packages/provider-icons", "packages/agent-cursor"]) {
    assert.equal(e.uiPathsChanged([`${root}/src/App.tsx`]), true);
    for (const file of ["src/App.test.tsx", "e2e/home.spec.ts", "src/__snapshots__/App.snap", "snapshots/a.png"]) assert.equal(e.uiPathsChanged([`${root}/${file}`]), false);
  }
  assert.equal(e.uiPathsChanged(["apps/web-other/a.ts", "crates/a.rs"]), false);
});
test("native Go bridge changes do not require screenshots, but UI changes do", () => {
  const paths = [
    "apps/mobile/modules/goat-pen/go/direct.go",
    "apps/mobile/modules/goat-pen/go/direct_test.go",
    "docs/design/devlog/2026-12-07-mobile-relay-fallback.md",
    "pen/internal/daemon/clients.go", "pen/internal/daemon/directaddrs.go",
    "pen/internal/daemon/phoneslots.go", "pen/internal/daemon/roam_test.go",
    "pen/internal/directaddrs/directaddrs.go", "pen/internal/directaddrs/directaddrs_test.go",
    "pen/internal/relays/relays.go", "pen/internal/relays/relays_test.go",
    "pen/mobile/direct_addrs.go", "pen/mobile/direct_addrs_test.go", "pen/mobile/mobile.go",
    "pen/protocol/CONTRACT.md",
  ];
  const input = {paths, count: paths.length, headMatches: true, body: "", labels: [], comments: [], author: "author"};
  assert.equal(e.assess(input), null);
  assert.equal(e.uiPathsChanged(["apps/web/server/main.go"]), false);
  assert.equal(e.uiPathsChanged(["apps/mobile/modules/goat-pen/go/go.mod"]), false);
  for (const path of ["apps/mobile/src/App.tsx", "apps/mobile/modules/goat-review-diff/ios/GoatReviewDiffView.swift", "apps/mobile/modules/goat-review-diff/android/GoatReviewDiffView.kt", "apps/mobile/assets/icon.png", "apps/mobile/src/style.css", "apps/mobile/modules/other/gopher/view.tsx"]) {
    assert.equal(e.uiPathsChanged([path]), true, path);
    assert.equal(e.assess({...input, paths: [...paths, path], count: paths.length + 1}), "missing_mobile_simulator_screenshot", path);
  }
});
test("file list fails closed on missing counts, truncation and head mismatch", () => {
  for (const count of [undefined, -1, 1.1, 3]) assert.equal(e.isChangedFileListTruncated(count, 2), true);
  assert.equal(e.isChangedFileListTruncated(2, 2), false);
  assert.equal(e.isChangedFileListTruncated(2, 2, false), true);
});
test("recognizes rendered evidence and ignores code and comments", () => {
  for (const body of ["![after](https://example.com/a.png)", "![Alt][shot]\n[SHOT]: https://example.com/a", "![Alt][]\n[alt]: /a", "<img src='x'>", "https://github.com/user-attachments/assets/123-abc"]) assert.equal(e.hasScreenshotEvidence(body), true, body);
  for (const body of [null, "![alt][missing]", "<img src=''>", "https://example.com/a.png", "link https://github.com/user-attachments/assets/abc", "<!-- ![x](url) -->", "```\n![x](url)\n```", "~~~\n<img src=x>\n~~~", fs.readFileSync('.github/PULL_REQUEST_TEMPLATE.md', 'utf8')]) assert.equal(e.hasScreenshotEvidence(body), false, String(body));
  assert.equal(e.hasScreenshotEvidence("```html\n<!--\n```\n![x](url)"), true);
});
test("waivers require a different authorized commenter and local negation", () => {
  for (const association of ["OWNER", "MEMBER", "COLLABORATOR"]) assert.equal(e.hasOverride([{author_association: association, user: {login: "reviewer"}, body: "No UI changes"}], "author"), true);
  for (const c of [{author_association:"OWNER",user:{login:"AUTHOR"},body:"no gui"}, {author_association:"CONTRIBUTOR",user:{login:"other"},body:"no gui"}, {author_association:"MEMBER",user:{login:"other"},body:"No API changes. Add a UI screenshot"}]) assert.equal(e.hasOverride([c], "author"), false);
});
test("decision enforces completeness before evidence or waiver", () => {
  const input = {paths:["apps/web/src/App.tsx"],count:1,headMatches:true,body:"",labels:[],comments:[],author:"author"};
  assert.equal(e.assess(input), "missing_screenshot");
  assert.equal(e.assess({...input, body:"![x](url)"}), null);
  assert.equal(e.assess({...input, labels:["ui-screenshot-waived"]}), null);
  assert.equal(e.assess({...input, paths:["docs/a.md"]}), null);
  assert.equal(e.assess({...input, headMatches:false, labels:["ui-screenshot-waived"]}), "incomplete_files");
});

const mobileInput = {count: 1, headMatches: true, body: "", labels: [], comments: [], author: "author"};
const reviewerNoUi = [{author_association: "MEMBER", user: {login: "reviewer"}, body: "No UI change"}];

test("any production mobile file, not just JSX or CSS, needs iOS Simulator evidence", () => {
  // #4433: a non-TSX i18n runtime file crashed the Hermes splash screen in TestFlight.
  for (const path of [
    "apps/mobile/src/i18n/safeGT.ts", "apps/mobile/src/lib/startup.js", "apps/mobile/index.ts", "apps/mobile/index.js",
    "apps/mobile/app.config.ts", "apps/mobile/app.config.js", "apps/mobile/plugins/withGoatPen.js",
    "apps/mobile/modules/goat-pen/ios/GoatPenModule.swift", "apps/mobile/modules/goat-pen/src/index.ts",
    "apps/mobile/package.json", "apps/mobile/metro.config.js",
  ]) {
    assert.equal(e.mobileProductionPathsChanged([path]), true, path);
    assert.equal(e.assess({...mobileInput, paths: [path]}), "missing_mobile_simulator_screenshot", path);
  }
  const message = e.evidenceMessage("missing_mobile_simulator_screenshot");
  assert.match(message.heading, /iOS Simulator/);
  for (const needle of [/boot the iOS Simulator/i, /GOAT Dev iPhone/, /Hermes/, /splash screen/i, /scripts\/pr-evidence-upload\.sh/, /Never commit screenshots/, /ui-screenshot-waived/, /zero runtime change/i]) {
    assert.match(message.reason, needle);
  }
});

test("mobile tests, fixtures, docs and the Go bridge need no screenshot", () => {
  for (const path of [
    "apps/mobile/src/i18n/safeGT.test.ts", "apps/mobile/src/components/Row.test.tsx", "apps/mobile/src/__tests__/boot.ts",
    "apps/mobile/src/lib/__mocks__/storage.ts", "apps/mobile/e2e/boot.spec.ts", "apps/mobile/README.md",
    "apps/mobile/docs/release.md", "apps/mobile/modules/goat-pen/go/direct.go",
  ]) {
    assert.equal(e.mobileProductionPathsChanged([path]), false, path);
    assert.equal(e.uiPathsChanged([path]), false, path);
    assert.equal(e.assess({...mobileInput, paths: [path]}), null, path);
  }
  // Only Markdown is documentation; a component in a folder named docs still ships.
  assert.equal(e.assess({...mobileInput, paths: ["apps/mobile/src/docs/HelpScreen.tsx"]}), "missing_mobile_simulator_screenshot");
  assert.equal(e.assess({...mobileInput, paths: ["apps/web/src/docs/Page.tsx"]}), "missing_screenshot");
});

test("mobile evidence accepts an embedded image or the waiver label, never a no-UI comment", () => {
  const input = {...mobileInput, paths: ["apps/mobile/src/i18n/safeGT.ts"]};
  assert.equal(e.assess({...input, body: "![iPhone 17e past the splash](https://example.com/a.png)"}), null);
  assert.equal(e.assess({...input, body: "https://github.com/user-attachments/assets/123-abc"}), null);
  assert.equal(e.assess({...input, labels: ["ui-screenshot-waived"]}), null);
  assert.equal(e.assess({...input, comments: reviewerNoUi}), "missing_mobile_simulator_screenshot");
  assert.equal(e.assess({...input, body: "```\n![x](url)\n```"}), "missing_mobile_simulator_screenshot");
  assert.equal(e.assess({...input, headMatches: false, body: "![x](url)"}), "incomplete_files");
  // Mixed PRs: the mobile rule wins over the desktop/web rule.
  assert.equal(e.assess({...input, paths: ["apps/web/src/App.tsx", "apps/mobile/src/i18n/safeGT.ts"], count: 2}), "missing_mobile_simulator_screenshot");
  // Web and desktop keep the reviewer comment waiver and the generic message.
  const web = {...mobileInput, paths: ["apps/web/src/App.tsx"]};
  assert.equal(e.assess({...web, comments: reviewerNoUi}), null);
  assert.equal(e.assess(web), "missing_screenshot");
  assert.doesNotMatch(e.evidenceMessage("missing_screenshot").reason, /iOS Simulator/);
  assert.match(e.evidenceMessage("incomplete_files").reason, /Re-run the job on the current head/);
});
