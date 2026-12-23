"use strict";
const { test } = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const e = require("./pr-evidence.cjs");

test("UI paths exclude tests, snapshots and non-UI Go code", () => {
  for (const root of ["apps/web", "apps/desktop", "packages/bot-face", "packages/provider-icons", "packages/agent-cursor"]) {
    assert.equal(e.uiPathsChanged([`${root}/src/App.tsx`]), true);
    for (const file of ["src/App.test.tsx", "e2e/home.spec.ts", "src/__snapshots__/App.snap", "snapshots/a.png"]) assert.equal(e.uiPathsChanged([`${root}/${file}`]), false);
  }
  assert.equal(e.uiPathsChanged(["apps/web-other/a.ts", "crates/a.rs"]), false);
});
test("Go changes and the retired React Native folder need no screenshot", () => {
  assert.equal(e.uiPathsChanged(["apps/web/server/main.go", "pen/internal/daemon/clients.go"]), false);
  // apps/mobile/ is archived (tag archive-rn-mobile-legacy-20261223); its native successors share the prefix and keep their rule.
  assert.equal(e.uiPathsChanged(["apps/mobile/src/App.tsx"]), false);
  assert.equal(e.nativeProductionPathsChanged(["apps/mobile/src/App.tsx"]), false);
  assert.equal(e.nativeProductionPathsChanged(["apps/mobile-ios/Package.swift"]), true);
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
test("decision checks the head before the waiver and completeness before evidence", () => {
  const input = {paths:["apps/web/src/App.tsx"],count:1,headMatches:true,body:"",labels:[],comments:[],author:"author",baseRef:"goat2",number:e.NATIVE_EVIDENCE_FROM_PR};
  assert.equal(e.assess(input), "missing_screenshot");
  assert.equal(e.assess({...input, body:"![x](url)"}), null);
  assert.equal(e.assess({...input, labels:["ui-screenshot-waived"]}), null);
  assert.equal(e.assess({...input, paths:["docs/a.md"]}), null);
  assert.equal(e.assess({...input, headMatches:false, labels:["ui-screenshot-waived"]}), "incomplete_files");
  // GitHub lists at most 3000 files: only the waiver decides such a pull request, never an uploaded screenshot.
  assert.equal(e.assess({...input, count:4001, labels:["ui-screenshot-waived"]}), null);
  assert.equal(e.assess({...input, count:4001}), "incomplete_files");
  assert.equal(e.assess({...input, count:4001, body:"![x](url)", mobileEvidence:true}), "incomplete_files");
});

const mobileInput = {count: 1, headMatches: true, body: "", labels: [], comments: [], author: "author", mobileEvidence: false, baseRef: "goat2", number: e.NATIVE_EVIDENCE_FROM_PR};
const reviewerNoUi = [{author_association: "MEMBER", user: {login: "reviewer"}, body: "No UI change"}];
const HEAD = "0123456789abcdef0123456789abcdef01234567";
const OLD_HEAD = "fedcba9876543210fedcba9876543210fedcba98";
const ASSET_COMMIT = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const assetUrl = (head, {repo = "goat-si/goat", number = 77, name = "sim.png"} = {}) =>
  `https://raw.githubusercontent.com/${repo}/${ASSET_COMMIT}/pr/${number}/${head.slice(0, 12)}-${name}`;
const ctx = {repo: "goat-si/goat", number: 77, headSha: HEAD};

test("web and desktop accept a rendered image or a reviewer's no-UI comment", () => {
  const web = {...mobileInput, paths: ["apps/web/src/App.tsx"]};
  assert.equal(e.assess({...web, comments: reviewerNoUi}), null);
  assert.equal(e.assess(web), "missing_screenshot");
  assert.equal(e.assess({...web, paths: ["apps/web/src/docs/Page.tsx"]}), "missing_screenshot");
  assert.doesNotMatch(e.evidenceMessage("missing_screenshot").reason, /iOS Simulator/);
  assert.match(e.evidenceMessage("incomplete_files").reason, /Re-run the job on the current head/);
});

test("head evidence assets come only from pr-evidence-upload.sh links for this repo, PR and head", () => {
  const body = [
    "## Screenshots", "",
    `![sim.png](${assetUrl(HEAD)})`,
    `[boot.mov](${assetUrl(HEAD, {name: "boot.mov"})})`,
    `![old.png](${assetUrl(OLD_HEAD)})`,
    `![other-pr.png](${assetUrl(HEAD, {number: 78})})`,
    `![fork.png](${assetUrl(HEAD, {repo: "someone/goat"})})`,
    "```", `![fenced.png](${assetUrl(HEAD, {name: "fenced.png"})})`, "```",
    `<!-- ![hidden.png](${assetUrl(HEAD, {name: "hidden.png"})}) -->`,
    "",
    `    ![indented.png](${assetUrl(HEAD, {name: "indented.png"})})`,
    `\t![tab.png](${assetUrl(HEAD, {name: "tab.png"})})`,
    `bare ${assetUrl(HEAD, {name: "bare.png"})}`,
  ].join("\n");
  assert.deepEqual(e.headEvidenceAssets(body, ctx), [
    {commit: ASSET_COMMIT, path: `pr/77/${HEAD.slice(0, 12)}-sim.png`},
    {commit: ASSET_COMMIT, path: `pr/77/${HEAD.slice(0, 12)}-boot.mov`},
  ]);
  assert.deepEqual(e.headEvidenceAssets(`![SIM](${assetUrl(HEAD, {repo: "Goat-SI/Goat"})})`, ctx).length, 1);
  for (const value of [null, "", `![old](${assetUrl(OLD_HEAD)})`]) assert.deepEqual(e.headEvidenceAssets(value, ctx), []);
});

test("a typed head attestation is never native evidence: only a verified head upload is", () => {
  assert.equal(e.hasHeadAttestation, undefined);
  for (const body of [
    `iOS Simulator evidence: ${HEAD}\n![broken](missing.png)`,
    `iOS Simulator evidence: ${HEAD}\n\n    ![x](missing.png)`,
    `iOS Simulator evidence: ${HEAD}\nhttps://github.com/user-attachments/assets/123-abc`,
  ]) assert.deepEqual(e.headEvidenceAssets(body, ctx), [], body);
});

// Native iOS/Android rule (owner 2026-12-19): head-tied evidence on every base, for PRs numbered from the cutoff.
const CUT = e.NATIVE_EVIDENCE_FROM_PR;
const nativeInput = {...mobileInput, baseRef: "goat2_native_ios_trunk", number: CUT};
const NATIVE_PRODUCTION = [
  "apps/mobile-ios/Sources/Features/Bots/BotsTabView.swift", "apps/mobile-ios/Sources/App/GoatAppBootstrap.swift",
  "apps/mobile-ios/project.yml", "apps/mobile-ios/Package.swift", "apps/mobile-ios/SupportingFiles/Info.plist",
  "apps/mobile-ios/Configs/Base.xcconfig", "apps/mobile-ios/Sources/Tests/Helper.swift", "apps/mobile-ios/Sources/My.gitignore.swift",
  "apps/mobile-android/app/src/main/java/si/goat/mobile/features/gitwrite/GitWriteState.kt",
  "apps/mobile-android/app/src/main/java/si/goat/mobile/test/Probe.kt", "apps/mobile-android/app/src/main/res/values/themes.xml",
  "apps/mobile-android/app/src/main/AndroidManifest.xml", "apps/mobile-android/app/build.gradle.kts",
  "apps/mobile-android/gradle/libs.versions.toml", "apps/mobile-android/app/proguard-rules.pro",
  // The Gradle wrapper picks the Gradle that builds the APK, so it counts like RN package and build config.
  "apps/mobile-android/gradlew", "apps/mobile-android/gradlew.bat",
  "apps/mobile-android/gradle/wrapper/gradle-wrapper.properties", "apps/mobile-android/gradle/wrapper/gradle-wrapper.jar",
];

test("the native cutoff is a pull request number above the grandfathered native backlog", () => {
  assert.ok(Number.isInteger(CUT) && CUT > 6513, String(CUT));
});

test("native production paths need head-tied evidence on any base", () => {
  for (const path of NATIVE_PRODUCTION) {
    assert.equal(e.nativeProductionPathsChanged([path]), true, path);
    for (const baseRef of ["goat2", "goat2_native_ios_trunk", "goat2_native_android_trunk", "goat2_wave7a_native_ios_design"]) {
      const input = {...nativeInput, baseRef, paths: [path]};
      assert.equal(e.assess(input), "missing_native_screenshot", `${baseRef} ${path}`);
      // A plain image, a drag-dropped attachment or a reviewer's "no UI change" never counts.
      for (const body of ["![after](https://example.com/a.png)", "https://github.com/user-attachments/assets/123-abc"]) {
        assert.equal(e.assess({...input, body}), "missing_native_screenshot", body);
      }
      assert.equal(e.assess({...input, comments: reviewerNoUi}), "missing_native_screenshot");
      assert.equal(e.assess({...input, mobileEvidence: true}), null);
      assert.equal(e.assess({...input, labels: ["ui-screenshot-waived"]}), null);
      assert.equal(e.assess({...input, headMatches: false, mobileEvidence: true}), "incomplete_files");
    }
  }
});

test("native tests, Markdown and .gitignore files need no evidence", () => {
  for (const path of [
    "apps/mobile-ios/Tests/GoatMobileiOSTests/BotsAndThreadsTests.swift", "apps/mobile-ios/README.md",
    "apps/mobile-ios/.gitignore", "apps/mobile-android/.gitignore", "apps/mobile-android/README.md", "apps/mobile-android/docs/notes.mdx",
    "apps/mobile-android/app/src/test/java/si/goat/mobile/features/M4BGitWriteTests.kt",
    "apps/mobile-android/app/src/androidTest/java/si/goat/mobile/BootTest.kt",
  ]) {
    assert.equal(e.nativeProductionPathsChanged([path]), false, path);
    assert.equal(e.assess({...nativeInput, paths: [path]}), null, path);
    assert.equal(e.assess({...nativeInput, baseRef: "goat2", paths: [path]}), null, path);
  }
});

test("native pull requests below the cutoff are never failed by the native rule, also after a retarget to goat2", () => {
  for (const number of [CUT - 1, 6513, 6472]) {
    for (const baseRef of ["goat2_native_ios_trunk", "goat2"]) {
      assert.equal(e.assess({...nativeInput, number, baseRef, paths: NATIVE_PRODUCTION, count: NATIVE_PRODUCTION.length}), null, `${number} ${baseRef}`);
    }
  }
  // The older rules still apply to their own paths in a grandfathered pull request into goat2.
  const old = {...nativeInput, number: CUT - 1, baseRef: "goat2", count: 2};
  assert.equal(e.assess({...old, paths: ["apps/mobile-ios/project.yml", "apps/web/src/App.tsx"]}), "missing_screenshot");
});

test("web and desktop rules keep their goat2-only scope; the native rule runs on any base", () => {
  for (const path of ["apps/web/src/App.tsx", "apps/desktop/src/main.ts", "packages/bot-face/src/Face.tsx"]) {
    assert.equal(e.assess({...nativeInput, paths: [path]}), null, path);
    assert.notEqual(e.assess({...nativeInput, baseRef: "goat2", paths: [path]}), null, path);
  }
  assert.equal(e.assess({...nativeInput, paths: ["apps/web/src/App.tsx", "apps/mobile-ios/project.yml"], count: 2}), "missing_native_screenshot");
});

test("mixed native and web pull requests", () => {
  const mixed = {...nativeInput, baseRef: "goat2", paths: ["apps/web/src/App.tsx", "apps/mobile-android/app/build.gradle.kts"], count: 2};
  assert.equal(e.assess(mixed), "missing_native_screenshot");
  // A web screenshot does not satisfy the native rule; a head-tied upload satisfies both (it is a rendered image).
  assert.equal(e.assess({...mixed, body: "![web](https://example.com/a.png)"}), "missing_native_screenshot");
  assert.equal(e.assess({...mixed, mobileEvidence: true}), null);
  assert.equal(e.assess({...mixed, labels: ["ui-screenshot-waived"]}), null);
});

test("an upload for an older head is not native evidence", () => {
  const body = `![sim.png](${assetUrl(OLD_HEAD)})\n![dark.png](${assetUrl(OLD_HEAD, {name: "dark.png"})})`;
  const mobileEvidence = e.headEvidenceAssets(body, ctx).length > 0;
  assert.equal(mobileEvidence, false);
  assert.equal(e.assess({...nativeInput, number: Math.max(CUT, ctx.number), paths: ["apps/mobile-ios/project.yml"], body, mobileEvidence}), "missing_native_screenshot");
  assert.equal(e.headEvidenceAssets(`![sim.png](${assetUrl(HEAD)})`, ctx).length, 1);
});

test("assess fails loudly without the base ref or the pull request number", () => {
  const input = {...nativeInput, paths: ["apps/mobile-ios/project.yml"]};
  for (const bad of [{baseRef: undefined}, {baseRef: ""}, {number: undefined}, {number: 0}, {number: "6600"}, {number: 1.5}]) {
    assert.throws(() => e.assess({...input, ...bad}), TypeError, JSON.stringify(bad));
  }
});

test("the native message asks for Light and Dark head captures uploaded with the script", () => {
  const message = e.evidenceMessage("missing_native_screenshot");
  assert.match(message.heading, /Native/);
  for (const needle of [/apps\/mobile-ios\//, /apps\/mobile-android\//, /iOS Simulator \(GOAT Dev iPhone\)/, /Android emulator \(goat-dev\)/,
    /Light and Dark/, /current head/, /headless/, /scripts\/pr-evidence-upload\.sh/, /after every push/, /Never commit screenshots/,
    /no UI change/, /ui-screenshot-waived/, /zero runtime change/]) {
    assert.match(message.reason, needle);
  }
});

// pull_request_target runs with the base repository's token: the job must never run pull request code or put pull
// request text into a shell or an expression.
test("the PR Evidence workflow keeps its pull_request_target trust boundary", () => {
  const yml = fs.readFileSync(".github/workflows/pr-evidence.yml", "utf8");
  const code = yml.replace(/^\s*#.*$/gm, "");
  assert.match(code, /\non:\n  pull_request_target:\n/);
  assert.doesNotMatch(code, /\n  pull_request:\n/);
  assert.match(code, /\npermissions: \{\}\n/);
  assert.doesNotMatch(code, /:\s*write\b/);
  assert.doesNotMatch(code, /\n\s+(?:- )?run:/, "no shell steps");
  assert.match(code, /\n\s+ref: \$\{\{ github\.event\.repository\.default_branch \}\}\n/);
  assert.match(code, /\n\s+persist-credentials: false\n/);
  assert.match(code, /\n\s+sparse-checkout: \.github\/scripts\n/);
  assert.match(code, /\n    timeout-minutes: \d+\n/);
  // A distinct group: a stacked base that still has the old pull_request copy uses pr-evidence-<number>, and a
  // shared group would let that run cancel this one.
  assert.match(code, /\n  group: pr-evidence-target-\$\{\{ github\.event\.pull_request\.number \}\}\n/);
  const expressions = [...code.matchAll(/\$\{\{([\s\S]*?)\}\}/g)].map(m => m[1]);
  for (const expression of expressions) {
    assert.doesNotMatch(expression, /\b(?:title|body|head_ref|head\.ref|head\.sha|head\.label|base\.ref|comment|review)\b/, expression);
  }
  const ifLine = code.split("\n").find(line => /^    if: /.test(line)) ?? "";
  for (const expression of expressions.filter(x => !ifLine.includes(x))) {
    assert.match(expression.trim(), /^github\.event\.(?:pull_request\.number|repository\.default_branch)$/, expression);
  }
  const rules = fs.readFileSync(".github/workflows/triage-rules.yml", "utf8");
  assert.match(rules, /'\.github\/scripts\/pr-evidence\*'/);
  assert.match(rules, /'\.github\/workflows\/pr-evidence\.yml'/);
  assert.match(rules, /node --test [^\n]*\.github\/scripts\/pr-evidence\.test\.cjs/);
});

test("Android variant test source sets are tests; variant main source sets still ship", () => {
  // The Android trunk's headless contact-sheet test lives in app/src/testPreviewDebug.
  for (const path of [
    "apps/mobile-android/app/src/testPreviewDebug/java/si/goat/mobile/contactsheet/DemoContactSheetTest.kt",
    "apps/mobile-android/app/src/testDebug/java/si/goat/mobile/DemoLaunchDebugTest.kt",
    "apps/mobile-android/app/src/testRelease/java/si/goat/mobile/DemoLaunchReleaseTest.kt",
    "apps/mobile-android/app/src/testDevDebug/java/si/goat/mobile/DevTest.kt",
    "apps/mobile-android/app/src/testFixtures/kotlin/si/goat/mobile/Fakes.kt",
    "apps/mobile-android/app/src/androidTestDebug/java/si/goat/mobile/BootTest.kt",
    "apps/mobile-android/app/src/androidTestPreview/res/values/strings.xml",
  ]) {
    assert.equal(e.nativeProductionPathsChanged([path]), false, path);
    assert.equal(e.assess({...nativeInput, paths: [path]}), null, path);
  }
  for (const path of [
    "apps/mobile-android/app/src/main/java/si/goat/mobile/MainActivity.kt",
    "apps/mobile-android/app/src/previewDebug/java/si/goat/mobile/Flags.kt",
    "apps/mobile-android/app/src/debug/java/si/goat/mobile/DemoLaunch.kt",
    "apps/mobile-android/app/src/release/java/si/goat/mobile/DemoLaunch.kt",
    "apps/mobile-android/app/src/testing/java/si/goat/mobile/Harness.kt",
    "apps/mobile-android/app/src/main/java/si/goat/mobile/test/Probe.kt",
    // A package directory named like a test source set inside a shipping source set is still production.
    "apps/mobile-android/app/src/main/java/si/goat/src/testDebug/Probe.kt",
    "apps/mobile-android/app/src/debug/kotlin/src/androidTest/Probe.kt",
  ]) {
    assert.equal(e.nativeProductionPathsChanged([path]), true, path);
    assert.equal(e.assess({...nativeInput, paths: [path]}), "missing_native_screenshot", path);
  }
});
