import test from "node:test";
import assert from "node:assert/strict";
import * as NodePath from "node:path";
import { fileURLToPath } from "node:url";
import {
  ANDROID_EXPOVIEW_ALLOWLIST,
  evaluateAndroidExpoViewFindings,
  findAndroidExpoViewViolations,
  maskKotlin,
  measureAndroidExpoViewRatchet,
} from "./ratchet-android-expoview.ts";

const repoRoot = NodePath.resolve(NodePath.dirname(fileURLToPath(import.meta.url)), "../..");
const SAMPLE_FILE = "apps/mobile/modules/goat-sample/android/src/main/java/expo/modules/goatsample/SampleView.kt";

test("flags ExpoView subclasses embedding RecyclerView, WebView, ViewPager2, or NestedScrollView without shouldUseAndroidLayout", () => {
  const badRecycler = [
    "package expo.modules.goatsample",
    "private data class Payload(val lane: Int)",
    "class BadFeedView(",
    "  context: Context,",
    "  appContext: AppContext,",
    ") : ExpoView(context, appContext), SomeInterface {",
    "  private val list = RecyclerView(context)",
    "  init { addView(list) }",
    "}",
  ].join("\n");
  assert.deepEqual(findAndroidExpoViewViolations(SAMPLE_FILE, badRecycler), [
    { file: SAMPLE_FILE, line: 3, className: "BadFeedView", embeddedView: "RecyclerView" },
  ]);

  const badWebFalse = [
    "class BadWebView(context: Context, appContext: AppContext) : ExpoView(context, appContext) {",
    "  override val shouldUseAndroidLayout = false",
    "  private val web = WebView(context)",
    "}",
  ].join("\n");
  assert.deepEqual(findAndroidExpoViewViolations(SAMPLE_FILE, badWebFalse), [
    { file: SAMPLE_FILE, line: 1, className: "BadWebView", embeddedView: "WebView" },
  ]);

  // Nested helper declaring shouldUseAndroidLayout = true must not satisfy the enclosing ExpoView.
  const nestedSpoof = [
    "class SpoofedView(context: Context, appContext: AppContext) : ExpoView(context, appContext) {",
    "  private val pager = ViewPager2(context)",
    "  inner class FakeChild {",
    "    override val shouldUseAndroidLayout = true",
    "  }",
    "}",
  ].join("\n");
  assert.deepEqual(findAndroidExpoViewViolations(SAMPLE_FILE, nestedSpoof), [
    { file: SAMPLE_FILE, line: 1, className: "SpoofedView", embeddedView: "ViewPager2" },
  ]);

  // NestedScrollView without layout opt-in is also flagged.
  const badNestedScroll = [
    "class BadScroll(context: Context, appContext: AppContext) : ExpoView(context, appContext) {",
    "  private val scroller = NestedScrollView(context)",
    "}",
  ].join("\n");
  assert.equal(findAndroidExpoViewViolations(SAMPLE_FILE, badNestedScroll).length, 1);
});

test("accepts compliant ExpoView subclasses (shouldUseAndroidLayout = true, typed/getter forms, manual onMeasure+onLayout, or no embedded view)", () => {
  const validDirect = [
    "class GoodDirect(context: Context, appContext: AppContext) : ExpoView(context, appContext) {",
    "  override val shouldUseAndroidLayout = true",
    "  private val list = RecyclerView(context)",
    "}",
  ].join("\n");
  assert.deepEqual(findAndroidExpoViewViolations(SAMPLE_FILE, validDirect), []);

  const validTypedGetter = [
    "class GoodGetter(context: Context, appContext: AppContext) : ExpoView(context, appContext) {",
    "  override val shouldUseAndroidLayout: Boolean get() = true",
    "  private val web = WebView(context)",
    "}",
  ].join("\n");
  assert.deepEqual(findAndroidExpoViewViolations(SAMPLE_FILE, validTypedGetter), []);

  const validBlockGetter = [
    "class GoodBlockGetter(context: Context, appContext: AppContext) : ExpoView(context, appContext) {",
    "  override val shouldUseAndroidLayout: kotlin.Boolean",
    "    get() { return true }",
    "  private val web = WebView(context)",
    "}",
  ].join("\n");
  assert.deepEqual(findAndroidExpoViewViolations(SAMPLE_FILE, validBlockGetter), []);

  const validManualLayout = [
    "class GoodManual(context: Context, appContext: AppContext) : ExpoView(context, appContext) {",
    "  private val list = RecyclerView(context)",
    "  override fun onMeasure(w: Int, h: Int) { super.onMeasure(w, h) }",
    "  override fun onLayout(c: Boolean, l: Int, t: Int, r: Int, b: Int) { super.onLayout(c, l, t, r, b) }",
    "}",
  ].join("\n");
  assert.deepEqual(findAndroidExpoViewViolations(SAMPLE_FILE, validManualLayout), []);

  // Identifiers like onWebViewMessage or comments/strings mentioning WebView/RecyclerView do not trigger.
  const noEmbedded = [
    "class PlainView(context: Context, appContext: AppContext) : ExpoView(context, appContext) {",
    "  // RecyclerView WebView in comment",
    '  /* nested /* RecyclerView */ */ val raw = """{ WebView }"""',
    "  val ch = '{'",
    "  private val onWebViewMessage by EventDispatcher()",
    "}",
  ].join("\n");
  assert.deepEqual(findAndroidExpoViewViolations(SAMPLE_FILE, noEmbedded), []);
  assert.equal(maskKotlin('val a = """{ /* } */ """\nval b = 1').includes("{"), false);
});

test("allowlist hides frozen baseline entries, flags unlisted violations, and flags stale entries once fixed", () => {
  const violation = { file: SAMPLE_FILE, line: 5, className: "BadFeedView", embeddedView: "RecyclerView" };
  const allowlist = [{ file: SAMPLE_FILE, className: "BadFeedView", reason: "baseline" }];
  assert.deepEqual(evaluateAndroidExpoViewFindings([violation], allowlist, () => true), []);
  assert.equal(evaluateAndroidExpoViewFindings([violation], [], () => true).length, 1);

  const staleCompliant = evaluateAndroidExpoViewFindings([], allowlist, () => true);
  assert.equal(staleCompliant.length, 1);
  assert.match(staleCompliant[0]?.detail ?? "", /is now compliant: remove it/u);

  const staleDeleted = evaluateAndroidExpoViewFindings([], allowlist, () => false);
  assert.equal(staleDeleted.length, 1);
  assert.match(staleDeleted[0]?.detail ?? "", /is gone: remove it/u);
});

test("live repository passes with empty shrink-only allowlist (0 violations or stale entries)", () => {
  assert.equal(ANDROID_EXPOVIEW_ALLOWLIST.length, 0);
  const findings = measureAndroidExpoViewRatchet(repoRoot);
  assert.deepEqual(findings, [], findings.map((f) => `${f.file}:${f.line} ${f.detail}`).join("\n"));
});
