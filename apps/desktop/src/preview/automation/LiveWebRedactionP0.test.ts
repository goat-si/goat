// RED-first regression tests for Live Web Browser P0/P1 Fixes (Items 1 & 2):
// - Item 1: visiting 12 commercial sites with dense/rotating cookies never bricks the thread with redaction_history_lost;
//           even when redaction_history_lost DOES occur on a real invariant failure, housekeeping (list_tabs, direct select_tab,
//           close_tab, tabStatus, emulate reset) stays operational with ZERO redacted content leak, while URL-probing
//           select_tab({ url }) and page reads remain strictly fail-closed.
// - Item 2: common locale/currency/boolean/city/domain/short-number cookie values never shred public webpage text or
//           trigger waitInPage false refusals, while real auth/session/JWT/CSRF tokens and filledSecrets stay 100% redacted.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import { redactText, REDACTION_REPLACEMENT } from "@goat2/secret-redaction";
import type { DesktopPreviewTabState } from "../previewContracts.ts";
import { serveRequest } from "../../screen/ScreenRelay.ts";
import { newAutomationEpoch, type AgentTabRef } from "./AutomationPort.ts";
import { createAutomationPorts, runtimeTabIdFor } from "./AutomationPorts.ts";
import { createDeliverySessions, DEFAULT_DELIVERY_LIMITS } from "./DeliverySession.ts";
import { readyCdpStub } from "./testing/automationPorts.test.harness.ts";
import { finalizeObservation, observationSlots, type ObservationDraft, type ObservationMasking } from "./Observation.ts";
import type { Cookie } from "./pageSecrets.ts";

const EPOCH = newAutomationEpoch();
const THREAD = "env-live:thread-p0";
let seq = 1;
const reqId = () => `${EPOCH}.host1:${seq++}`;
let nodeId = 100;

const draftPage = (threadId: string, tabId: string, url: string, texts: ReadonlyArray<string>): ObservationDraft => ({
  ref: { threadId, tabId, generation: 1 },
  surfaceGeneration: 1,
  url,
  title: "Public Storefront",
  frames: [{ frameId: "F0", parentFrameId: null, url }],
  elements: texts.map((text) => ({
    frameId: "F0",
    backendNodeId: nodeId++,
    parentBackendNodeId: 1,
    role: "text",
    text,
  })),
});

const observeWith = (
  all: ReturnType<typeof createDeliverySessions>,
  draft: ObservationDraft,
) => {
  const masking = all.masking(draft.ref.threadId);
  if ("kind" in masking) return masking;
  const observation = finalizeObservation(draft, masking as ObservationMasking);
  const delivery = all.admit(draft.ref.threadId, observationSlots(observation));
  return "kind" in delivery ? delivery : { ...observation, delivery };
};

test("Item 1: visiting 12 commercial websites with 60+ mixed & rotating cookies each never bricks thread with redaction_history_lost and keeps active secrets & filledSecrets protected", () => {
  const all = createDeliverySessions({ redactText, replacement: REDACTION_REPLACEMENT });
  const filledSecret = "FilledPass99!Alpha";
  const filledOtp = "481516";
  assert.equal(
    all.remember(THREAD, [filledSecret], [{ name: "otp", value: filledOtp, filled: true }]),
    true,
  );

  for (let site = 0; site < 12; site += 1) {
    const origin = `https://shop${site}.example.com`;
    const tabId = `tab-${site}`;
    // Each commercial site emits ~65 cookies: ~45 analytics/consent/locale/currency/UI + ~20 high-entropy/session/bot cookies across navigations.
    for (let nav = 0; nav < 3; nav += 1) {
      const cookies: Cookie[] = [
        { name: "locale", value: "en-us", httpOnly: false },
        { name: "market", value: "en_AE", httpOnly: false },
        { name: "currency", value: "SAR", httpOnly: false },
        { name: "alt_currency", value: "TRY", httpOnly: false },
        { name: "utm_medium", value: "direct", httpOnly: false },
        { name: "gdpr_ok", value: "true", httpOnly: false },
        { name: "geo_city", value: "Chicago", httpOnly: false },
        { name: "site_host", value: `shop${site}.example.com`, httpOnly: false },
        { name: "item_count", value: "544", httpOnly: false },
        { name: "OptanonConsent", value: `isGpcEnabled=0&datestamp=Fri+Dec+11+2026+${site}${nav}&version=6.33.0`, httpOnly: false },
        { name: "_ga", value: `GA1.1.${100000000 + site * 10 + nav}.1700000000`, httpOnly: false },
        { name: "_gid", value: `GA1.2.${200000000 + site * 10 + nav}.1700000001`, httpOnly: false },
        { name: "_fbp", value: `fb.1.170000000${nav}.${900000000 + site}`, httpOnly: false },
        ...Array.from({ length: 18 }, (_, k) => ({
          name: k < 4 ? `sess_${site}_${k}` : `bm_tok_${site}_${k}`,
          value: `T${site}n${nav}k${k}_${(site * 997 + nav * 31 + k * 17).toString(36)}XyZ9aB8cD7eF`,
          httpOnly: k < 4,
        })),
      ];
      const ok = all.remember(THREAD, [], cookies, { tabId, origin });
      assert.equal(ok, true, `site ${site} nav ${nav} must not overflow into redaction_history_lost`);
    }
    const out = observeWith(
      all,
      draftPage(THREAD, tabId, `${origin}/product/544`, [
        `Product 544.99 SAR in Chicago (${origin})`,
        `Echo ${filledSecret} and ${filledOtp}`,
      ]),
    );
    assert.ok("delivery" in out, `site ${site} observe must succeed, got ${JSON.stringify(out)}`);
    const serialized = JSON.stringify(out);
    assert.ok(!serialized.includes(filledSecret), "filledSecret must stay 100% masked across 12 sites");
    assert.ok(!serialized.includes(filledOtp), "filledOtp must stay 100% masked across 12 sites");
  }

  // Protected filledSecret split-leak coverage MUST still refuse fail-closed after 12 commercial sites!
  assert.ok("delivery" in observeWith(all, draftPage(THREAD, "tab-check", "https://check.example/", ["FilledPass"])));
  const splitRefused = observeWith(all, draftPage(THREAD, "tab-check", "https://check.example/", ["99!Alpha"]));
  assert.equal((splitRefused as { reason?: string }).reason, "redaction_refused");
});

test("Item 1 + C-Gate R1 P1-1 & P1-2: retired non-HttpOnly cookies evict safely while active-tab cookies, HttpOnly cookies, and incomplete history strictly fail closed", () => {
  // 1) Retired (rotated / closed-tab) non-HttpOnly ambient cookies evict cleanly under tight caps without touching Tier 1.
  const tight = createDeliverySessions({
    redactText,
    replacement: REDACTION_REPLACEMENT,
    limits: { ...DEFAULT_DELIVERY_LIMITS, maxValues: 5, maxForms: 32 },
  });
  assert.equal(tight.remember(THREAD, ["Tier1Secret!99"], [{ name: "pin", value: "739152", filled: true }]), true);
  for (let i = 0; i < 8; i += 1) {
    const tabId = `tab-rot-${i}`;
    assert.equal(
      tight.remember(
        THREAD,
        [],
        [{ name: "bm_tok", value: `R${i}_a1b2c3d4e5f6g7h8i9j0`, httpOnly: false }],
        { tabId, origin: "https://shop.example" },
      ),
      true,
      `rotated non-HttpOnly batch ${i} must evict prior rotated values cleanly`,
    );
    tight.onTabClosed(THREAD, tabId);
  }
  const check = observeWith(tight, draftPage(THREAD, "tab-b", "https://b.example/", ["Leak Tier1Secret!99 and 739152"]));
  assert.ok("delivery" in check, JSON.stringify(check));
  const json = JSON.stringify(check);
  assert.ok(!json.includes("Tier1Secret!99"));
  assert.ok(!json.includes("739152"));

  // 2) C-Gate R1 P1-1: active-tab HttpOnly session cookie MUST NEVER be evicted by Tab B (fails closed!).
  const activeHttpOnly = createDeliverySessions({
    redactText,
    replacement: REDACTION_REPLACEMENT,
    limits: { ...DEFAULT_DELIVERY_LIMITS, maxValues: 1 },
  });
  const tabASess = "TabA_HttpOnly_9f8e7d6c5b4a";
  assert.equal(
    activeHttpOnly.remember(THREAD, [], [{ name: "sid", value: tabASess, httpOnly: true }], { tabId: "tab-A", origin: "https://a.example" }),
    true,
  );
  assert.equal(
    activeHttpOnly.remember(THREAD, [], [{ name: "sid", value: "TabB_HttpOnly_1a2b3c4d5e6f", httpOnly: true }], { tabId: "tab-B", origin: "https://b.example" }),
    false,
    "must fail closed instead of evicting Tab A's HttpOnly session cookie",
  );
  assert.equal((observeWith(activeHttpOnly, draftPage(THREAD, "tab-B", "https://b.example/", [tabASess])) as { reason?: string }).reason, "redaction_history_lost");

  // 3) C-Gate R1 P1-1: active-tab non-HttpOnly cookie on an OPEN tab MUST NEVER be evicted either!
  const activeNonHttpOnly = createDeliverySessions({
    redactText,
    replacement: REDACTION_REPLACEMENT,
    limits: { ...DEFAULT_DELIVERY_LIMITS, maxValues: 1 },
  });
  assert.equal(
    activeNonHttpOnly.remember(THREAD, [], [{ name: "csrftoken", value: "CsrfActive_1234567890", httpOnly: false }], { tabId: "tab-A", origin: "https://a.example" }),
    true,
  );
  assert.equal(
    activeNonHttpOnly.remember(THREAD, [], [{ name: "csrftoken", value: "CsrfTabB_0987654321", httpOnly: false }], { tabId: "tab-B", origin: "https://b.example" }),
    false,
    "must fail closed instead of evicting an unrotated cookie on an open tab",
  );

  // 4) C-Gate R1 P1-2: incomplete delivered-token history MUST fail closed on new ambient cookie enrollment too!
  const satHist = createDeliverySessions({
    redactText,
    replacement: REDACTION_REPLACEMENT,
    limits: { ...DEFAULT_DELIVERY_LIMITS, maxHistoryTokens: 3 },
  });
  assert.ok("delivery" in observeWith(satHist, draftPage(THREAD, "tab-1", "https://a.example/", ["one two three four Alpha123"])));
  assert.equal(
    satHist.remember(THREAD, [], [{ name: "session_id", value: "Alpha123Beta456", httpOnly: true }], { tabId: "tab-1", origin: "https://a.example" }),
    false,
    "new ambient cookie after incomplete history must fail closed to prevent split disclosure",
  );
  assert.equal((satHist.masking(THREAD) as { reason?: string }).reason, "redaction_history_lost");
});

test("Item 1: even when redaction_history_lost triggers on a real invariant failure, list_tabs, direct select_tab, tabStatus, emulate reset, and close_tab still work with ZERO leaked URL/title while observe and select_tab({url}) stay refused", async () => {
  const states = new Map<string, DesktopPreviewTabState>();
  const subs = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  const emit = (id: string, next: DesktopPreviewTabState) => {
    states.set(id, next);
    for (const fn of [...subs]) fn(id, next);
  };
  let triggerOversizedCookie = false;
  const secretUrl = "https://bank.example.test/account?token=TOP_SECRET_QUERY_999";
  const secretTitle = "Account Balance TOP_SECRET_TITLE_888";

  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "tab-brick",
    renderer: {
      open: ({ threadKey, tabId, url }) => {
        const runtimeTabId = runtimeTabIdFor(threadKey, tabId)!;
        queueMicrotask(() => {
          emit(runtimeTabId, {
            tabId: runtimeTabId,
            webContentsId: 701,
            navStatus: { kind: "Success", url: secretUrl, title: secretTitle },
            canGoBack: false,
            canGoForward: false,
            zoomFactor: 1,
            pictureInPicture: false,
            colorScheme: "system",
            audioMuted: false,
            audible: false,
            controller: "agent",
            capturing: false,
            updatedAt: "2026-12-11T00:00:00.000Z",
          });
          void url;
        });
      },
      close: () => undefined,
    },
    tabs: {
      state: (id) => states.get(id) ?? null,
      subscribe: (listener) => {
        subs.add(listener);
        return () => subs.delete(listener);
      },
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      observeSources: async () => ({
        title: secretTitle,
        frameTree: { frame: { id: "F1", url: secretUrl } },
        snapshot: {
          documents: [{ documentURL: 0, frameId: 1, nodes: {}, layout: { nodeIndex: [], styles: [], bounds: [], text: [] } }],
          strings: [secretUrl, "F1"],
        },
        ax: [],
        cookies: triggerOversizedCookie ? [{ name: "sid", value: "x".repeat(20_000), httpOnly: true }] : [],
      }),
      cdp: async () => readyCdpStub(),
    },
  });

  const port = ports.portFor(THREAD);
  const opened = await serveRequest(port, reqId(), { op: "open", url: "https://bank.example.test/" }, 60_000, () => 0);
  assert.equal(opened.kind, "ok", JSON.stringify(opened));
  const tabRef = opened.tabRef as AgentTabRef;

  // Trigger a genuine fail-closed redaction_history_lost via an oversized HttpOnly sid cookie (> 16 KiB).
  triggerOversizedCookie = true;
  const obsLost = await serveRequest(port, reqId(), { op: "observe", tabRef }, 60_000, () => 0);
  assert.deepEqual(obsLost, { kind: "refused", reason: "redaction_history_lost" });

  // 1. list_tabs MUST succeed for housekeeping and NEVER leak secretUrl or secretTitle!
  const listed = await serveRequest(port, reqId(), { op: "list_tabs" }, 60_000, () => 0);
  assert.equal(listed.kind, "ok", `list_tabs must work under redaction_history_lost, got ${JSON.stringify(listed)}`);
  const listedJson = JSON.stringify(listed);
  assert.ok(!listedJson.includes("TOP_SECRET_QUERY_999"), "list_tabs must never leak raw URL under redaction_history_lost");
  assert.ok(!listedJson.includes("TOP_SECRET_TITLE_888"), "list_tabs must never leak raw title under redaction_history_lost");
  const listedTabs = (listed.value as { tabs: Array<{ tabId: string; url: string; title: string }> }).tabs;
  assert.equal(listedTabs.length, 1);
  assert.equal(listedTabs[0]?.tabId, tabRef.tabId);
  assert.equal(listedTabs[0]?.url, REDACTION_REPLACEMENT);
  assert.equal(listedTabs[0]?.title, "");

  // 2. select_tab by URL MUST stay refused (never act as a URL-probing oracle)!
  const byUrl = await serveRequest(port, reqId(), { op: "select_tab", url: "TOP_SECRET_QUERY_999" }, 60_000, () => 0);
  assert.deepEqual(byUrl, { kind: "refused", reason: "redaction_history_lost" });

  // 3. select_tab by direct tabId MUST succeed with redacted url/title so agent can close the tab!
  const byId = await serveRequest(port, reqId(), { op: "select_tab", tabId: tabRef.tabId }, 60_000, () => 0);
  assert.equal(byId.kind, "ok", `direct select_tab must work under redaction_history_lost, got ${JSON.stringify(byId)}`);
  const byIdJson = JSON.stringify(byId);
  assert.ok(!byIdJson.includes("TOP_SECRET_QUERY_999"));
  assert.ok(!byIdJson.includes("TOP_SECRET_TITLE_888"));
  assert.deepEqual(byId.tabRef, tabRef);

  // 4. status MUST succeed with redacted url/title (never leaking raw URL/title)!
  const statusRes = await serveRequest(port, reqId(), { op: "status", tabRef }, 60_000, () => 0);
  assert.equal(statusRes.kind, "ok", `status must work under redaction_history_lost, got ${JSON.stringify(statusRes)}`);
  assert.ok(!JSON.stringify(statusRes).includes("TOP_SECRET_QUERY_999"));
  assert.ok(!JSON.stringify(statusRes).includes("TOP_SECRET_TITLE_888"));

  // 5. emulate({ reset: true }) MUST succeed!
  const emuReset = await serveRequest(port, reqId(), { op: "emulate", tabRef, emulation: { reset: true } }, 60_000, () => 0);
  assert.equal(emuReset.kind, "ok", `emulate reset must work under redaction_history_lost, got ${JSON.stringify(emuReset)}`);

  // 6. close_tab MUST succeed using the tabRef returned by direct select_tab!
  const closed = await serveRequest(port, reqId(), { op: "close", tabRef: byId.tabRef as AgentTabRef }, 60_000, () => 0);
  assert.equal(closed.kind, "ok", `close must work under redaction_history_lost, got ${JSON.stringify(closed)}`);

  // 7. After close, list_tabs shows 0 tabs cleanly.
  const afterClose = await serveRequest(port, reqId(), { op: "list_tabs" }, 60_000, () => 0);
  assert.equal(afterClose.kind, "ok");
  assert.deepEqual((afterClose.value as { tabs: unknown[] }).tabs, []);

  ports.destroy();
});

test("Item 2: common commercial cookie values (locale/currency/boolean/city/domain/short numbers) never shred public webpage text, while real auth/JWT/session/CSRF tokens & filledSecrets remain 100% redacted", () => {
  const all = createDeliverySessions({ redactText, replacement: REDACTION_REPLACEMENT });
  const jwt = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiJ1c2VyXzQyIn0.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c";
  const httpOnlySession = "sess_9f8e7d6c5b4a3210fedcba";
  const csrfToken = "csrf_a8f9b2c3d4e5f6a7b8c9";
  const filledSecret = "544"; // Short user-entered filledSecret (e.g. CVC) MUST still redact if explicitly filled!
  const filledPassword = "MyUserPass!42";

  // First test WITHOUT short filledSecret so we verify public "544" is NOT redacted by an ambient cookie!
  assert.equal(
    all.remember("public-thread", [], [
      { name: "locale", value: "en-us", httpOnly: false },
      { name: "region_locale", value: "en_AE", httpOnly: false },
      { name: "currency", value: "SAR", httpOnly: false },
      { name: "alt_currency", value: "TRY", httpOnly: false },
      { name: "traffic_src", value: "direct", httpOnly: false },
      { name: "feature_flag", value: "true", httpOnly: false },
      { name: "geo_city", value: "Chicago", httpOnly: false },
      { name: "metro", value: "San Francisco", httpOnly: false },
      { name: "site_domain", value: "www.travel-portal.example", httpOnly: false },
      { name: "store_id", value: "544", httpOnly: false },
      { name: "http_only_short", value: "544", httpOnly: true },
      { name: "http_only_locale", value: "en-US", httpOnly: true },
      { name: "timezone", value: "America/Los_Angeles", httpOnly: true },
      { name: "id_token", value: jwt, httpOnly: false },
      { name: "session_id", value: httpOnlySession, httpOnly: true },
      { name: "csrftoken", value: csrfToken, httpOnly: false },
    ]),
    true,
  );

  const publicLine =
    "Flight from Chicago to San Francisco: 544.99 SAR (or 544 TRY) at https://www.travel-portal.example/en-us/direct?r=en_AE&ok=true&tz=America/Los_Angeles";
  const out = observeWith(
    all,
    draftPage("public-thread", "tab1", "https://www.travel-portal.example/en-us/direct", [
      publicLine,
      `Secrets: ${jwt} ${httpOnlySession} ${csrfToken}`,
    ]),
  );
  assert.ok("delivery" in out, JSON.stringify(out));
  // Public webpage text, URLs, currencies, cities, and numbers MUST remain 100% uncorrupted!
  assert.equal(out.url, "https://www.travel-portal.example/en-us/direct");
  assert.equal(out.elements[0]?.text, publicLine);
  // Real auth/session/JWT/CSRF tokens MUST remain 100% redacted!
  const secretLine = out.elements[1]?.text ?? "";
  assert.ok(!secretLine.includes(jwt), "JWT cookie must be redacted");
  assert.ok(!secretLine.includes(httpOnlySession), "HttpOnly session cookie must be redacted");
  assert.ok(!secretLine.includes(csrfToken), "CSRF token cookie must be redacted");

  // Second test: user-entered filledSecrets (including 3-char CVC "544" and password) STILL redact 100%!
  const filledSess = createDeliverySessions({ redactText, replacement: REDACTION_REPLACEMENT });
  assert.equal(
    filledSess.remember("filled-thread", [filledPassword], [{ name: "cvc", value: filledSecret, filled: true }]),
    true,
  );
  const outFilled = observeWith(
    filledSess,
    draftPage("filled-thread", "tab2", "https://checkout.example/", [
      `Echo cvc ${filledSecret} and password ${filledPassword}`,
    ]),
  );
  assert.ok("delivery" in outFilled, JSON.stringify(outFilled));
  const filledJson = JSON.stringify(outFilled);
  assert.ok(!filledJson.includes(filledSecret), "filled 3-char secret must stay redacted");
  assert.ok(!filledJson.includes(filledPassword), "filled password must stay redacted");
});

test("Item 1: onTabClosed prioritizes evicting closed-tab non-HttpOnly cookies while protecting active-tab and HttpOnly cookies", () => {
  const tight = createDeliverySessions({
    redactText,
    replacement: REDACTION_REPLACEMENT,
    limits: { ...DEFAULT_DELIVERY_LIMITS, maxValues: 2, maxForms: 32 },
  });
  const closedCookie = "ClosedTabBot_9a8b7c6d5e4f";
  const activeCookie = "ActiveTabSess_1a2b3c4d5e6f";
  const newCookie = "NewestTabSess_7a8b9c0d1e2f";
  assert.equal(
    tight.remember(THREAD, [], [{ name: "bm_tok", value: closedCookie, httpOnly: false }], { tabId: "tab-closed", origin: "https://old.example" }),
    true,
  );
  assert.equal(
    tight.remember(THREAD, [], [{ name: "sid", value: activeCookie, httpOnly: true }], { tabId: "tab-active", origin: "https://active.example" }),
    true,
  );
  // Close tab-closed -> its non-HttpOnly cookie is evicted while active HttpOnly cookie survives!
  tight.onTabClosed(THREAD, "tab-closed");
  assert.equal(
    tight.remember(THREAD, [], [{ name: "sid", value: newCookie, httpOnly: true }], { tabId: "tab-new", origin: "https://new.example" }),
    true,
  );
  const known = tight.knownValues(THREAD) as ReadonlyArray<string>;
  assert.ok(known.includes(activeCookie), "active tab HttpOnly cookie must survive eviction");
  assert.ok(known.includes(newCookie), "new tab cookie must be retained");
  assert.ok(!known.includes(closedCookie), "closed tab non-HttpOnly cookie must be evicted");
});

test("Item 2 + C-Gate R1/R2 P1-3: short/low-entropy/slash/dot secret-named cookies and HttpOnly tokens stay redacted and witness-guarded", async () => {
  const all = createDeliverySessions({ redactText, replacement: REDACTION_REPLACEMENT });
  assert.equal(
    all.remember("r1-p1-3", [], [
      { name: "session", value: "12345678", httpOnly: true },
      { name: "csrf", value: "aaaaaaaaaaaa", httpOnly: false },
      { name: "locale", value: "Xk9pQ2mN7vR4wZ8t", httpOnly: true },
      { name: "session", value: "AbCdEfGh/IjKlMnOp", httpOnly: true },
      { name: "opaque_tok", value: "QrStUvWx/YzAbCdEf", httpOnly: true },
      { name: "opaque_dot", value: "abc123def.xyzabcdef", httpOnly: true },
      { name: "otp", value: "4815", httpOnly: false },
      { name: "cvc", value: "544", httpOnly: false },
      { name: "csrf", value: "abcde", httpOnly: false },
    ]),
    true,
  );
  const out = observeWith(
    all,
    draftPage("r1-p1-3", "tab1", "https://app.example/", [
      "Echo 12345678 aaaaaaaaaaaa Xk9pQ2mN7vR4wZ8t AbCdEfGh/IjKlMnOp QrStUvWx/YzAbCdEf abc123def.xyzabcdef 4815 544 abcde",
    ]),
  );
  assert.ok("delivery" in out, JSON.stringify(out));
  const text = out.elements[0]?.text ?? "";
  for (const secret of [
    "12345678",
    "aaaaaaaaaaaa",
    "Xk9pQ2mN7vR4wZ8t",
    "AbCdEfGh/IjKlMnOp",
    "QrStUvWx/YzAbCdEf",
    "abc123def.xyzabcdef",
    "4815",
    "544",
    "abcde",
  ]) {
    assert.ok(!text.includes(secret), `credential cookie value '${secret}' must stay redacted`);
  }
});

test("C-Gate R2 P1-1: rotated non-HttpOnly cookie on an OPEN tab is never evicted under cap pressure (fails closed)", () => {
  const tight = createDeliverySessions({
    redactText,
    replacement: REDACTION_REPLACEMENT,
    limits: { ...DEFAULT_DELIVERY_LIMITS, maxValues: 2, maxForms: 32 },
  });
  const firstVal = "OpenTabCsrf_1111aaaa";
  const secondVal = "OpenTabCsrf_2222bbbb";
  const thirdVal = "OpenTabOther_3333cccc";
  // Tab A observes firstVal, then rotates same cookie name to secondVal while Tab A is STILL OPEN.
  assert.equal(
    tight.remember(THREAD, [], [{ name: "csrftoken", value: firstVal, httpOnly: false }], {
      tabId: "tab-open",
      origin: "https://site.example",
    }),
    true,
  );
  assert.equal(
    tight.remember(THREAD, [], [{ name: "csrftoken", value: secondVal, httpOnly: false }], {
      tabId: "tab-open",
      origin: "https://site.example",
    }),
    true,
  );
  // Attempting to enroll a 3rd cookie while tab-open is still open MUST fail closed (NOT evict firstVal!).
  assert.equal(
    tight.remember(THREAD, [], [{ name: "other_tok", value: thirdVal, httpOnly: false }], {
      tabId: "tab-other",
      origin: "https://other.example",
    }),
    false,
  );
  assert.equal(tight.isLost(THREAD), true);
  assert.equal((tight.masking(THREAD) as { reason?: string }).reason, "redaction_history_lost");
});

test("C-Gate R2 P1-2: re-enrolling a shared coverage form across closed-tab eviction with incomplete history preserves prior coverage", () => {
  const sharedVal = "AlphaHalf99BetaHalf88";
  const tight = createDeliverySessions({
    redactText,
    replacement: REDACTION_REPLACEMENT,
    limits: { ...DEFAULT_DELIVERY_LIMITS, maxValues: 1, maxForms: 16, maxHistoryTokens: 3 },
  });
  // 1. Tab A enrolls cookie old_tok=sharedVal.
  assert.equal(
    tight.remember(THREAD, [], [{ name: "old_tok", value: sharedVal, httpOnly: false }], {
      tabId: "tab-A",
      origin: "https://a.example",
    }),
    true,
  );
  // 2. First half of sharedVal is delivered to the agent; then history saturates (historyComplete becomes false).
  const first = observeWith(
    tight,
    draftPage(THREAD, "tab-A", "https://a.example/", ["AlphaHalf99 one two three four five six"]),
  );
  assert.ok("delivery" in first, JSON.stringify(first));
  // 3. Tab A closes so old_tok becomes an eviction candidate.
  tight.onTabClosed(THREAD, "tab-A");
  // 4. Tab B enrolls a DIFFERENT cookie name with the SAME value -> evicts old_tok, MUST preserve prior coverage bitmap!
  assert.equal(
    tight.remember(THREAD, [], [{ name: "new_tok", value: sharedVal, httpOnly: false }], {
      tabId: "tab-B",
      origin: "https://b.example",
    }),
    true,
  );
  // 5. Delivering the second half MUST STILL BE REFUSED because prior coverage for AlphaHalf99 was preserved!
  const second = observeWith(tight, draftPage(THREAD, "tab-B", "https://b.example/", ["BetaHalf88"]));
  assert.equal((second as { reason?: string }).reason, "redaction_refused");
});

test("Item 2: waitInPage does not false-refuse public text matching ambient locale/currency/city/short cookies while refusing real session tokens", async () => {
  const states = new Map<string, DesktopPreviewTabState>();
  const subs = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  const emit = (id: string, next: DesktopPreviewTabState) => {
    states.set(id, next);
    for (const fn of [...subs]) fn(id, next);
  };
  const realSess = "sess_9f8e7d6c5b4a3210fedcba";
  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "tab-witness",
    renderer: {
      open: ({ threadKey, tabId, url }) => {
        const runtimeTabId = runtimeTabIdFor(threadKey, tabId)!;
        queueMicrotask(() => {
          emit(runtimeTabId, {
            tabId: runtimeTabId,
            webContentsId: 702,
            navStatus: { kind: "Success", url, title: "Store" },
            canGoBack: false,
            canGoForward: false,
            zoomFactor: 1,
            pictureInPicture: false,
            colorScheme: "system",
            audioMuted: false,
            audible: false,
            controller: "agent",
            capturing: false,
            updatedAt: "2026-12-11T00:00:00.000Z",
          });
        });
      },
      close: () => undefined,
    },
    tabs: {
      state: (id) => states.get(id) ?? null,
      subscribe: (listener) => {
        subs.add(listener);
        return () => subs.delete(listener);
      },
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      observeSources: async () => "unavailable",
      cdp: async () => readyCdpStub(),
      readCookies: async () => [
        { name: "geo_city", value: "Chicago", httpOnly: false },
        { name: "store_id", value: "544", httpOnly: false },
        { name: "currency", value: "SAR", httpOnly: false },
        { name: "session_id", value: realSess, httpOnly: true },
        { name: "session", value: "12345678", httpOnly: true },
        { name: "csrf", value: "aaaaaaaaaaaa", httpOnly: false },
        { name: "locale", value: "Xk9pQ2mN7vR4wZ8t", httpOnly: true },
        { name: "opaque_tz", value: "AbCdEfGh/IjKlMnOp", httpOnly: true },
        { name: "otp", value: "4815", httpOnly: false },
      ],
      runInPage: async () => ({ value: { met: true, elapsedMs: 10 } }),
    },
  });
  const port = ports.portFor("env-live:thread-witness");
  const opened = await port.openAgentTab({ requestId: reqId(), url: "https://store.example.test/" });
  assert.ok(!("kind" in opened));

  // Public text waits must NOT be falsely refused by Chicago/544/SAR cookies.
  const okCity = await port.waitInPage?.(opened, { text: "Chicago", timeoutMs: 500 });
  assert.equal(okCity && !("kind" in okCity) ? okCity.met : false, true);
  const okPrice = await port.waitInPage?.(opened, { text: "544 SAR", timeoutMs: 500 });
  assert.equal(okPrice && !("kind" in okPrice) ? okPrice.met : false, true);

  // Wait overlapping real HttpOnly session token, short HttpOnly session, low-entropy csrf, HttpOnly slash token, or short otp MUST be refused!
  const refusedSess = await port.waitInPage?.(opened, { text: realSess.slice(0, 12), timeoutMs: 500 });
  assert.equal((refusedSess as { reason?: string } | null)?.reason, "redaction_refused");
  const refusedShortSess = await port.waitInPage?.(opened, { text: "12345678", timeoutMs: 500 });
  assert.equal((refusedShortSess as { reason?: string } | null)?.reason, "redaction_refused");
  const refusedCsrf = await port.waitInPage?.(opened, { text: "aaaaaaaaaaaa", timeoutMs: 500 });
  assert.equal((refusedCsrf as { reason?: string } | null)?.reason, "redaction_refused");
  const refusedLocaleTok = await port.waitInPage?.(opened, { text: "Xk9pQ2mN7vR4", timeoutMs: 500 });
  assert.equal((refusedLocaleTok as { reason?: string } | null)?.reason, "redaction_refused");
  const refusedSlashTok = await port.waitInPage?.(opened, { text: "AbCdEfGh/IjKlMnOp", timeoutMs: 500 });
  assert.equal((refusedSlashTok as { reason?: string } | null)?.reason, "redaction_refused");
  const refusedOtp = await port.waitInPage?.(opened, { text: "4815", timeoutMs: 500 });
  assert.equal((refusedOtp as { reason?: string } | null)?.reason, "redaction_refused");
  ports.destroy();
});
