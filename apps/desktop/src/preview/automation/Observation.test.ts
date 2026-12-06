// observe() snapshot rules (Observation.ts) with P3-V's real ruleset and v1's dynamic maskers.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import { redactText, REDACTION_REPLACEMENT } from "@goat2/secret-redaction";
import {
  buildObservationMasking,
  collectSafeOopifObservations,
  DEFAULT_OBSERVATION_LIMITS,
  diffObservations,
  finalizeLogs,
  finalizeObservation,
  formatStitchedRef,
  isSensitiveOopifOrigin,
  MASK_LOOKAHEAD,
  OBSERVATION_VERSION,
  OOPIF_MAX_DEPTH,
  OOPIF_MAX_IFRAMES,
  OOPIF_MIN_EDGE,
  scopeObservation,
  scrubLogUrl,
  scrubUrlsInText,
  TRUNCATION_MARKER,
  type LogEntry,
  type ObservationDraft,
  type ObservedElement,
} from "./Observation.ts";
import { dottedPattern, maskSecrets } from "./pageSecrets.ts";

const ref = { threadId: "t1", tabId: "tab1", generation: 1 };
// Field values the tab holds or GOAT filled: a password with no pattern, an OTP, a cookie.
const masking = {
  maskDynamic: maskSecrets(dottedPattern(["hunter2", "481516"]), [{ name: "sid", value: "s3ssionCookieValue42" }]),
  redactText,
  replacement: REDACTION_REPLACEMENT,
  lookahead: MASK_LOOKAHEAD,
};
const main = { frameId: "F0", parentFrameId: null, url: "https://shop.example/checkout" };
let next = 10;
const el = (over: Partial<ObservedElement> & { sensitive?: boolean }): ObservedElement & { sensitive?: boolean } => ({
  frameId: "F0",
  backendNodeId: next++,
  parentBackendNodeId: 1,
  role: "generic",
  ...over,
});
const draft = (elements: ReadonlyArray<ObservedElement & { sensitive?: boolean }>, over: Partial<ObservationDraft> = {}): ObservationDraft => ({
  ref,
  surfaceGeneration: 2,
  url: main.url,
  title: "Checkout",
  frames: [main],
  elements,
  ...over,
});
const leaks = (value: unknown, ...secrets: string[]) => secrets.filter((secret) => JSON.stringify(value).includes(secret));

test("title, URL, ordered text, links with href, buttons and field labels reach the agent", () => {
  const out = finalizeObservation(
    draft([
      el({ role: "heading", text: "Your order" }),
      el({ role: "link", name: "Terms", href: "https://shop.example/terms" }),
      el({ role: "textbox", name: "Email", field: { kind: "email", filled: true, required: true } }),
      el({ role: "checkbox", name: "Gift wrap", field: { kind: "checkbox", filled: true, checked: true } }),
      el({ role: "combobox", name: "Country", field: { kind: "select", filled: true, selected: ["Korea"] } }),
      el({ role: "button", name: "Pay now", states: ["focused"] }),
    ]),
    masking,
  );
  assert.equal(out.version, OBSERVATION_VERSION);
  assert.equal(out.title, "Checkout");
  assert.deepEqual(out.elements.map((each) => each.name ?? each.text), ["Your order", "Terms", "Email", "Gift wrap", "Country", "Pay now"]);
  assert.equal(out.elements[1]?.href, "https://shop.example/terms");
  assert.deepEqual(out.elements[4]?.field, { kind: "select", filled: true, selected: ["Korea"] });
  assert.equal(out.truncated, false);
  assert.equal(out.omitted.total, 0);
});

test("password, card and OTP fields keep their kind and filled state only; a page echo of their value is masked", () => {
  const out = finalizeObservation(
    draft([
      el({ role: "textbox", name: "Password hunter2", text: "hunter2", field: { kind: "password", filled: true }, sensitive: true }),
      el({ role: "textbox", name: "Card", text: "4111 1111 1111 1111", field: { kind: "text", filled: true }, sensitive: true }),
      el({ role: "textbox", name: "One-time code", field: { kind: "text", filled: true }, sensitive: true }),
      el({ role: "text", text: "Your password hunter2 is weak; code 481516 sent; card 4111 1111 1111 1111 saved" }),
      el({ role: "link", name: "debug", href: "https://shop.example/?sid=s3ssionCookieValue42" }),
    ]),
    masking,
  );
  assert.deepEqual(leaks(out, "hunter2", "481516", "4111 1111 1111 1111", "s3ssionCookieValue42"), []);
  assert.deepEqual(out.elements[0], { frameId: "F0", backendNodeId: out.elements[0]?.backendNodeId, parentBackendNodeId: 1, role: "textbox", omitted: "sensitive", field: { kind: "password", filled: true } });
  assert.equal(out.omitted.byReason.sensitive, 3);
});

test("a sensitive contenteditable drops its text; a plain one keeps it", () => {
  const out = finalizeObservation(
    draft([
      el({ role: "textbox", text: "draft note", field: { kind: "contenteditable", filled: true } }),
      el({ role: "textbox", text: "otp 9 9 1 2", field: { kind: "contenteditable", filled: true }, sensitive: true }),
    ]),
    masking,
  );
  assert.equal(out.elements[0]?.text, "draft note");
  assert.equal(out.elements[1]?.text, undefined);
  assert.equal(out.elements[1]?.omitted, "sensitive");
});

test("a cross-origin iframe exposes safe metadata (origin, name/id, bounds) when omitted while withholding path and all elements; unknown frames are unresolved", () => {
  const out = finalizeObservation(
    draft(
      [
        el({ role: "text", text: "outer" }),
        el({ frameId: "F1", role: "text", text: "pay.provider secret page" }),
        el({ frameId: "F9", role: "text", text: "orphan" }),
      ],
      {
        frames: [
          main,
          {
            frameId: "F1",
            parentFrameId: "F0",
            url: "https://pay.provider/secret-card-step?token=hunter2",
            name: "paymentFrame",
            id: "pay-iframe",
            bounds: { x: 10, y: 20, width: 300, height: 200 },
            omitted: "cross_origin",
          },
        ],
      },
    ),
    masking,
  );
  assert.deepEqual(out.frames[1], {
    frameId: "F1",
    parentFrameId: "F0",
    origin: "https://pay.provider",
    name: "paymentFrame",
    id: "pay-iframe",
    bounds: { x: 10, y: 20, width: 300, height: 200 },
    omitted: "cross_origin",
  });
  assert.deepEqual(out.elements.map((each) => each.text), ["outer"]);
  assert.deepEqual(leaks(out, "pay.provider secret page", "/secret-card-step", "hunter2", "orphan"), []);
  assert.deepEqual(out.omitted.byReason, { cross_origin: 2, unresolved: 1 });
});

test("open shadow DOM content passes like any element; a closed shadow root is marked omitted", () => {
  const out = finalizeObservation(
    draft([
      el({ role: "button", name: "Inside open shadow" }),
      el({ role: "generic", name: "should not pass", omitted: "closed_shadow" }),
    ]),
    masking,
  );
  assert.equal(out.elements[0]?.name, "Inside open shadow");
  assert.equal(out.elements[1]?.name, undefined);
  assert.equal(out.omitted.byReason.closed_shadow, 1);
});

test("a secret split across adjacent slots is masked in every slot it touches", () => {
  const out = finalizeObservation(
    draft([el({ role: "text", text: "hun" }), el({ role: "text", text: "ter2" }), el({ role: "text", text: "safe" })]),
    masking,
  );
  assert.deepEqual(out.elements.map((each) => each.text), [REDACTION_REPLACEMENT, REDACTION_REPLACEMENT, "safe"]);
  // Split with a space between (zebra 42!) and across name/href slots.
  const spaced = finalizeObservation(
    draft([el({ role: "link", name: "zebra", href: "42!" })]),
    { ...masking, maskDynamic: maskSecrets(dottedPattern(["zebra 42!"]), []) },
  );
  assert.deepEqual(leaks(spaced, "zebra"), []);
  // A token pattern (P3-V) split across title and URL.
  const token = finalizeObservation(draft([], { title: "ghp_ABCDEFGHIJ", url: "KLMNOPQRSTUVWXYZabcdefghij0123" }), masking);
  assert.deepEqual(leaks(token, "ghp_ABCDEFGHIJ", "KLMNOPQRSTUVWXYZ"), []);
});

test("caps: past maxElements elements are dropped and counted; text past maxTextChars is cut with a marker", () => {
  const many = Array.from({ length: 30 }, (_, index) => el({ role: "text", text: `row ${index} ` + "x".repeat(20) }));
  const out = finalizeObservation(draft(many), masking, { ...DEFAULT_OBSERVATION_LIMITS, maxElements: 10, maxTextChars: 120 });
  assert.equal(out.elements.length, 10);
  assert.equal(out.truncated, true);
  assert.equal(out.omitted.byReason.cap, 20);
  const text = [out.title, out.url, ...out.elements.map((each) => each.text ?? "")].join("");
  assert.ok(text.length <= 120 + TRUNCATION_MARKER.length * out.elements.length, String(text.length));
  assert.ok(out.elements.some((each) => each.text?.endsWith(TRUNCATION_MARKER)));
});

test("per-slot caps cut long names and runs after masking", () => {
  const out = finalizeObservation(draft([el({ role: "text", text: "y".repeat(5000) + " hunter2" })]), masking, { ...DEFAULT_OBSERVATION_LIMITS, maxRunChars: 100 });
  assert.equal(out.elements[0]?.text, "y".repeat(100) + TRUNCATION_MARKER);
  assert.equal(out.truncated, true);
});

test("an open dialog's message is masked; data URL payloads are cut to their media type; unknown states are dropped", () => {
  const out = finalizeObservation(
    draft([
      el({ role: "img", name: "logo", href: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUg==" }),
      el({ role: "heading", text: "Title", level: 2, states: ["focused", "secret-hunter2" as never] }),
    ], { dialog: { type: "prompt", message: "Confirm password hunter2?" } }),
    masking,
  );
  assert.equal(out.dialog?.type, "prompt");
  assert.deepEqual(leaks(out, "hunter2", "iVBORw0KGgo"), []);
  assert.equal(out.elements[0]?.href, "data:image/png,…");
  assert.deepEqual(out.elements[1]?.states, ["focused"]);
  assert.equal(out.elements[1]?.level, 2);
});

const entry = (seq: number, text: string, over: Partial<LogEntry> = {}): LogEntry => ({ seq, timestamp: seq * 10, kind: "console.log", text, ...over });

test("logs: since/next paging, masked text, a secret split across entries, scrubbed network URLs", () => {
  const entries = [
    entry(1, "old"),
    entry(2, "user typed hunter2"),
    entry(3, "hun"),
    entry(4, "ter2"),
    entry(5, "GET failed", { kind: "network_failed", network: { method: "get", url: "https://u:pw@api.example/v1?token=s3ssionCookieValue42&page=2#frag" } }),
  ];
  const out = finalizeLogs({ ref, entries, dropped: 7, since: 1 }, masking);
  assert.deepEqual(out.entries.map((each) => each.seq), [2, 3, 4, 5]);
  assert.equal(out.next, 5);
  assert.equal(out.dropped, 7);
  assert.deepEqual(leaks(out, "hunter2", "hun", "ter2", "s3ssionCookieValue42", "pw@", "frag", "page=2"), []);
  assert.deepEqual(out.entries[3]?.network, { method: "GET", url: "https://api.example/v1?token=&page=" });
  assert.equal(scrubLogUrl("not a url"), "");
});

test("logs: past maxEntries or the text budget, entries are omitted and come with the next call", () => {
  const entries = Array.from({ length: 10 }, (_, index) => entry(index + 1, "line " + "z".repeat(30)));
  const first = finalizeLogs({ ref, entries, dropped: 0, since: 0 }, masking, { maxEntries: 5, maxTextChars: 80, maxEntryChars: 2048, maxUrlChars: 2048 });
  assert.equal(first.truncated, true);
  assert.ok(first.entries.length < 5 && first.entries.length > 0);
  assert.equal(first.omitted, 10 - first.entries.length);
  assert.equal(first.next, first.entries.at(-1)?.seq);
  const second = finalizeLogs({ ref, entries, dropped: 0, since: first.next }, masking, { maxEntries: 5, maxTextChars: 80, maxEntryChars: 2048, maxUrlChars: 2048 });
  assert.equal(second.entries[0]?.seq, first.next + 1);
});

test("bounded work: a huge text run is trimmed before masking, and a secret at the cut still masks whole", () => {
  const huge = "a".repeat(100) + "hunter2" + "b".repeat(2_000_000);
  const out = finalizeObservation(draft([el({ role: "text", text: huge }), ...Array.from({ length: 50 }, () => el({ role: "text", text: "c".repeat(9000) }))]), masking, { ...DEFAULT_OBSERVATION_LIMITS, maxRunChars: 103, maxTextChars: 20_000 });
  assert.deepEqual(leaks(out, "hunter2", "hunte"), []);
  assert.ok(out.elements[0]?.text?.endsWith(TRUNCATION_MARKER));
  // Past the total budget slots are emptied: one marker at the cut, not one per slot (review P2-4 on 13dc2f5).
  assert.equal(out.elements.at(-1)?.text, "");
});

test("cookie values mask in their encoded forms, either hex case; short cookies do not mask ordinary text", () => {
  const built = buildObservationMasking({
    fieldValues: ["hunter2"],
    cookies: [{ name: "pref", value: "zebra/42!" }, { name: "lang", value: "en" }],
    redactText,
    replacement: REDACTION_REPLACEMENT,
  });
  const out = finalizeObservation(
    draft([
      el({ role: "link", name: "a", href: "https://x.example/?q=zebra%2f42!" }),
      el({ role: "link", name: "b", href: "https://x.example/?q=zebra%2F42%21" }),
      el({ role: "text", text: "Open in English" }),
    ]),
    built,
  );
  assert.deepEqual(leaks(out, "zebra"), []);
  assert.equal(out.elements[2]?.text, "Open in English");
});

test("collections are capped before copying: frames past maxFrames and selected labels past maxSelected (review P2-4 on 13dc2f5)", () => {
  const frames = [main, ...Array.from({ length: 10 }, (_, index) => ({ frameId: "G" + index, parentFrameId: "F0", url: "https://f.example/" + index }))];
  const out = finalizeObservation(
    draft([el({ frameId: "G9", role: "text", text: "late frame" }), el({ role: "listbox", field: { kind: "select", filled: true, selected: Array.from({ length: 100 }, (_, i) => "opt" + i) } })], { frames }),
    masking,
    { ...DEFAULT_OBSERVATION_LIMITS, maxFrames: 3, maxSelected: 5 },
  );
  assert.equal(out.frames.length, 3);
  assert.equal(out.elements.length, 1);
  assert.equal(out.elements[0]?.field?.selected?.length, 5);
  assert.equal(out.omitted.byReason.cap, 8 + 1);
  assert.equal(out.truncated, true);
});

test("roles come from a closed set: a page-chosen role (a secret, a long string) becomes generic (review P1-1 on 428fdaf)", () => {
  const out = finalizeObservation(draft([el({ role: "hunter2" }), el({ role: "x".repeat(100_000) }), el({ role: "button", name: "OK" })]), masking);
  assert.deepEqual(out.elements.map((each) => each.role), ["generic", "generic", "button"]);
  assert.deepEqual(leaks(out, "hunter2", "xxxxxxxx"), []);
});

test("bounded work: past maxElements the rest is counted without reading; oversized log URLs and buffers are cut first", () => {
  const many = Array.from({ length: 50_000 }, () => el({ role: "text", text: "row" }));
  const out = finalizeObservation(draft(many), masking, { ...DEFAULT_OBSERVATION_LIMITS, maxElements: 10 });
  assert.equal(out.elements.length, 10);
  assert.equal(out.omitted.byReason.cap, 49_990);
  assert.equal(scrubLogUrl("https://a.example/?" + "k=v&".repeat(100_000)), "");
  const logs = finalizeLogs(
    { ref, entries: Array.from({ length: 5000 }, (_, i) => ({ seq: i + 1, timestamp: i, kind: "console.log" as const, text: "l" + i })), dropped: 0, since: 0 },
    masking,
  );
  assert.equal(logs.entries[0]?.seq, 5000 - 600 + 1);
  assert.equal(logs.dropped, 4400);
});

test("every string outside the masked slots is closed: field kind, dialog type and frame ids", () => {
  const out = finalizeObservation(
    draft([el({ role: "textbox", field: { kind: "hunter2" as never, filled: true } })], {
      dialog: { type: "hunter2" as never, message: "ok" },
      frames: [main, { frameId: "hunter2 secret value", parentFrameId: "F0" }],
    }),
    masking,
  );
  assert.equal(out.elements[0]?.field?.kind, "other");
  assert.equal(out.dialog?.type, "alert");
  assert.equal(out.frames.length, 1);
  assert.deepEqual(leaks(out, "hunter2"), []);
});

test("a draft of rejected elements is read only up to a bound (review P2-1 on 0101c9f)", () => {
  const rejected = Array.from({ length: 100_000 }, () => el({ frameId: "nowhere", role: "text", text: "x" }));
  const out = finalizeObservation(draft(rejected), masking, { ...DEFAULT_OBSERVATION_LIMITS, maxElements: 10 });
  assert.equal(out.elements.length, 0);
  assert.equal(out.omitted.byReason.unresolved, 40);
  assert.equal(out.omitted.byReason.cap, 100_000 - 40);
  assert.equal(out.truncated, true);
});

test("URLs inside log text are scrubbed like network URLs, :line:col kept (review P1 on a2706b1)", () => {
  const text = "TypeError at https://cdn.example/app.js?sig=Zk3pQ9vLmN2xR7tY&X-Amz-Signature=abc:12:34 and https://u:p4ssw0rd@host.example/x#access_token=ya29xyz";
  const out = scrubUrlsInText(text);
  for (const leak of ["Zk3pQ9vLmN2xR7tY", "X-Amz-Signature=abc", "p4ssw0rd", "ya29xyz"]) assert.ok(!out.includes(leak), out);
  // With a query, a trailing :n:n may be part of a value: it goes with the URL (review P3 on 3870994).
  assert.ok(out.includes("https://cdn.example/app.js?sig=&X-Amz-Signature=") && !out.includes(":12:34"), out);
  assert.equal(scrubUrlsInText("at https://cdn.example/app.js:12:34"), "at https://cdn.example/app.js:12:34");
  assert.ok(!scrubUrlsInText("https://a.example/?auth=user:84392017:55120934").includes("84392017"));
  const logs = finalizeLogs({ ref, entries: [{ seq: 1, timestamp: 1, kind: "exception", text }], dropped: 0, since: 0 }, masking);
  assert.ok(!JSON.stringify(logs).includes("Zk3pQ9vLmN2xR7tY"));
  assert.ok(scrubUrlsInText("see https://a.example/" + "x".repeat(10_000)).includes("[url]"));
});

test("BD-201: isSensitiveOopifOrigin strictly excludes auth/payment/password-manager/fenced/invalid origins and allows safe embeds like Naver Map", () => {
  assert.equal(OOPIF_MIN_EDGE, 10);
  assert.equal(OOPIF_MAX_IFRAMES, 100);
  assert.equal(OOPIF_MAX_DEPTH, 5);

  // Safe non-sensitive cross-origin embeds
  assert.equal(isSensitiveOopifOrigin("https://pcmap.place.naver.com/restaurant/list?query=coffee"), false);
  assert.equal(isSensitiveOopifOrigin("https://postcode.map.daum.net/search"), false);
  assert.equal(isSensitiveOopifOrigin("https://docs.example.com/embed"), false);

  // Strictly excluded auth, payment, password manager, captcha, and malformed/non-http origins (fail-closed)
  for (const blocked of [
    "https://accounts.google.com/o/oauth2/v2/auth",
    "https://nid.naver.com/nidlogin.login",
    "https://kauth.kakao.com/oauth/authorize",
    "https://js.stripe.com/v3/elements-inner-card.html",
    "https://pay.tosspayments.com/v1/checkout",
    "https://stdpay.inicis.com/stdpay",
    "https://1password.com/vault",
    "https://vault.bitwarden.com/lock",
    "https://challenges.cloudflare.com/turnstile",
    "chrome-extension://aeblfdkhhhdcdjpifhhbdiojplfjncoa/popup.html",
    "javascript:alert(1)",
    "about:blank",
    "not-a-url",
  ]) {
    assert.equal(isSensitiveOopifOrigin(blocked), true, `expected ${blocked} to be excluded`);
  }

  // SecretFence origin exclusion + fail-closed when predicate throws
  assert.equal(
    isSensitiveOopifOrigin("https://pcmap.place.naver.com/list", {
      fencedOrigins: new Set(["https://pcmap.place.naver.com"]),
    }),
    true,
  );
  assert.equal(
    isSensitiveOopifOrigin("https://pcmap.place.naver.com/list", {
      isFencedOrigin: () => {
        throw new Error("fence unavailable");
      },
    }),
    true,
  );
});

test("BD-201: collectSafeOopifObservations attaches via Target.setAutoAttach(flatten:true), stitches Naver Map searchIframe f<n>e<m>, and excludes sensitive/tiny/deep frames", async () => {
  const cdpCalls: Array<{ method: string; params: Record<string, unknown> }> = [];
  const baseDraft = draft([el({ role: "heading", text: "Naver Map" })], {
    url: "https://map.naver.com/p/search/coffee",
    frames: [
      { frameId: "F0", parentFrameId: null, url: "https://map.naver.com/p/search/coffee" },
      {
        frameId: "F_MAP",
        parentFrameId: "F0",
        origin: "https://pcmap.place.naver.com",
        name: "searchIframe",
        id: "searchIframe",
        bounds: { x: 60, y: 80, width: 400, height: 700 },
        omitted: "cross_origin",
      },
      {
        frameId: "F_PAY",
        parentFrameId: "F0",
        origin: "https://js.stripe.com",
        name: "stripeCard",
        bounds: { x: 0, y: 0, width: 320, height: 80 },
        omitted: "cross_origin",
      },
      {
        frameId: "F_PIXEL",
        parentFrameId: "F0",
        origin: "https://tracker.example.com",
        name: "beacon",
        bounds: { x: 0, y: 0, width: 1, height: 1 },
        omitted: "cross_origin",
      },
    ],
  });

  const stitched = await collectSafeOopifObservations({
    baseDraft,
    send: async (method, params = {}) => {
      cdpCalls.push({ method, params });
      return {};
    },
    attachedTargets: [
      {
        sessionId: "sess-map",
        targetId: "F_MAP",
        frameId: "F_MAP",
        parentFrameId: "F0",
        type: "iframe",
        url: "https://pcmap.place.naver.com/restaurant/list",
        depth: 1,
        name: "searchIframe",
        id: "searchIframe",
        bounds: { x: 60, y: 80, width: 400, height: 700 },
      },
      {
        sessionId: "sess-pay",
        targetId: "F_PAY",
        frameId: "F_PAY",
        parentFrameId: "F0",
        type: "iframe",
        url: "https://js.stripe.com/v3/card",
        depth: 1,
        name: "stripeCard",
        bounds: { x: 0, y: 0, width: 320, height: 80 },
      },
      {
        sessionId: "sess-pixel",
        targetId: "F_PIXEL",
        frameId: "F_PIXEL",
        parentFrameId: "F0",
        type: "iframe",
        url: "https://tracker.example.com/pixel",
        depth: 1,
        name: "beacon",
        bounds: { x: 0, y: 0, width: 1, height: 1 },
      },
      {
        sessionId: "sess-deep",
        targetId: "F_DEEP",
        frameId: "F_DEEP",
        parentFrameId: "F_MAP",
        type: "iframe",
        url: "https://pcmap.place.naver.com/nested",
        depth: OOPIF_MAX_DEPTH + 1,
        bounds: { x: 0, y: 0, width: 200, height: 200 },
      },
    ],
    readFrame: async (target) => {
      assert.equal(target.frameId, "F_MAP", "must NEVER read sensitive, tiny, or over-depth OOPIFs");
      return [
        {
          frameId: target.frameId,
          backendNodeId: 42,
          parentBackendNodeId: null,
          role: "link",
          name: "Blue Bottle Samcheong",
          bounds: { x: 10, y: 15, width: 180, height: 24 },
        },
      ];
    },
  });

  // Verified Target.setAutoAttach(flatten:true) enabled and disabled cleanly
  assert.deepEqual(cdpCalls[0], {
    method: "Target.setAutoAttach",
    params: { autoAttach: true, waitForDebuggerOnStart: false, flatten: true },
  });
  assert.deepEqual(cdpCalls.at(-1), {
    method: "Target.setAutoAttach",
    params: { autoAttach: false, waitForDebuggerOnStart: false, flatten: true },
  });

  const out = finalizeObservation(stitched, masking);
  const mapFrame = out.frames.find((f) => f.frameId === "F_MAP");
  assert.equal(mapFrame?.omitted, undefined);
  assert.equal(mapFrame?.frameAlias, "f1");
  assert.equal(mapFrame?.origin, "https://pcmap.place.naver.com");

  const payFrame = out.frames.find((f) => f.frameId === "F_PAY");
  assert.equal(payFrame?.omitted, "cross_origin");
  assert.equal(payFrame?.origin, "https://js.stripe.com");

  const pixelFrame = out.frames.find((f) => f.frameId === "F_PIXEL");
  assert.equal(pixelFrame?.omitted, "cross_origin");

  const mapItem = out.elements.find((e) => e.frameId === "F_MAP");
  assert.equal(mapItem?.name, "Blue Bottle Samcheong");
  assert.equal(mapItem?.stitchedRef, formatStitchedRef(1, 42));
  assert.deepEqual(mapItem?.bounds, { x: 70, y: 95, width: 180, height: 24 });
});

test("scoped + diff snapshots (scopeObservation & diffObservations) reduce payload to subtree or changed lines", () => {
  const obs1 = finalizeObservation(
    draft([
      el({ backendNodeId: 100, parentBackendNodeId: null, role: "region", name: "Header" }),
      el({ backendNodeId: 101, parentBackendNodeId: 100, role: "button", name: "Sort A" }),
      el({ backendNodeId: 200, parentBackendNodeId: null, role: "region", name: "Grid" }),
      el({ backendNodeId: 201, parentBackendNodeId: 200, role: "cell", text: "Row 1" }),
    ]),
    masking,
  );
  const scoped = scopeObservation(obs1, { rootBackendNodeId: 100 });
  assert.deepEqual(
    scoped.elements.map((e) => e.backendNodeId),
    [100, 101],
  );

  const obs2 = finalizeObservation(
    draft(
      [
        el({ backendNodeId: 100, parentBackendNodeId: null, role: "region", name: "Header" }),
        el({ backendNodeId: 101, parentBackendNodeId: 100, role: "button", name: "Sort A", states: ["pressed"] }),
        el({ backendNodeId: 200, parentBackendNodeId: null, role: "region", name: "Grid" }),
        el({ backendNodeId: 202, parentBackendNodeId: 200, role: "cell", text: "Row 2" }),
      ],
      { surfaceGeneration: 3 },
    ),
    masking,
  );

  const initialDiff = diffObservations(null, obs1);
  assert.equal(initialDiff.full, true);
  assert.equal(initialDiff.addedElements.length, 4);

  const delta = diffObservations(obs1, obs2);
  assert.equal(delta.full, false);
  assert.equal(delta.baseSurfaceGeneration, 2);
  assert.equal(delta.unchangedCount, 2);
  assert.deepEqual(
    delta.addedElements.map((e) => e.backendNodeId),
    [202],
  );
  assert.deepEqual(
    delta.changedElements.map((e) => e.backendNodeId),
    [101],
  );
  assert.deepEqual(delta.removedBackendNodeIds, [201]);
  assert.ok(delta.lines.some((line) => line.startsWith("+ ") && line.includes("Row 2")));
  assert.ok(delta.lines.some((line) => line.startsWith("- ") && line.includes("Row 1")));
});
