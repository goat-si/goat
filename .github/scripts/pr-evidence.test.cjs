"use strict";
const { test } = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const e = require("./pr-evidence.cjs");

test("UI paths exclude only test and snapshot paths", () => {
  for (const root of ["apps/web", "apps/desktop", "apps/mobile", "packages/bot-face", "packages/provider-icons", "packages/agent-cursor"]) {
    assert.equal(e.uiPathsChanged([`${root}/src/App.tsx`]), true);
    for (const file of ["src/App.test.tsx", "e2e/home.spec.ts", "src/__snapshots__/App.snap", "snapshots/a.png"]) assert.equal(e.uiPathsChanged([`${root}/${file}`]), false);
  }
  assert.equal(e.uiPathsChanged(["apps/web-other/a.ts", "crates/a.rs"]), false);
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
