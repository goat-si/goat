// Client hints & User-Agent identity on the browser partition (BrowserClientHints.ts; BD-202).
import { strict as assert } from "node:assert";
import { test } from "node:test";
import {
  alignUserAgentWithRequests,
  browserRequestHeaders,
  electronIdentityUserAgent,
  isGoogleAuthUrl,
  isPotentiallyTrustworthy,
  lowEntropyClientHints,
  resetGlobalBrowserUserAgentForTests,
  shouldUseGoogleAuthIdentity,
} from "./BrowserClientHints.ts";

test("BD-202: hints go on secure frames only, Electron/ and GOAT* are stripped globally, and Google Sign-In keeps Electron identity", () => {
  resetGlobalBrowserUserAgentForTests();
  const hints = lowEntropyClientHints("152", "darwin");
  const nativeUa =
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) GOAT 2 (Nightly)/0.1.0 Chrome/152.0.7977.169 Electron/44.10.1 Safari/537.36";
  const cleanUa =
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/152.0.7977.169 Safari/537.36";
  const googleAuthUa = electronIdentityUserAgent(nativeUa);

  assert.deepEqual(
    browserRequestHeaders({ url: "https://www.naver.com/", resourceType: "mainFrame", requestHeaders: { "User-Agent": nativeUa } }, hints, { googleAuthUserAgent: googleAuthUa }),
    { "User-Agent": cleanUa, ...hints },
  );
  // Google auth hosts & their subresources retain Electron identity (without GOAT*).
  assert.equal(isGoogleAuthUrl("https://accounts.google.com/v3/signin"), true);
  assert.equal(isGoogleAuthUrl("https://accounts.youtube.com/accounts/CheckConnection"), true);
  assert.equal(isGoogleAuthUrl("https://mail.google.com/mail/u/0/"), false);
  assert.equal(shouldUseGoogleAuthIdentity("https://ssl.gstatic.com/accounts/script.js", "https://accounts.google.com/signin", "script"), true);
  assert.equal(shouldUseGoogleAuthIdentity("https://www.naver.com/", "https://accounts.google.com/signin", "mainFrame"), false);

  const googleMain = browserRequestHeaders(
    { url: "https://accounts.google.com/v3/signin", resourceType: "mainFrame", requestHeaders: { "User-Agent": cleanUa } },
    hints,
    { googleAuthUserAgent: googleAuthUa },
  );
  assert.equal(googleMain?.["User-Agent"], googleAuthUa);
  const youtubeSub = browserRequestHeaders(
    { url: "https://www.gstatic.com/auth.js", resourceType: "script", referrer: "https://accounts.youtube.com/signin", requestHeaders: { "User-Agent": cleanUa } },
    hints,
    { googleAuthUserAgent: googleAuthUa },
  );
  assert.equal(youtubeSub?.["User-Agent"], googleAuthUa);

  // Unchanged clean requests on non-frame or insecure loads return null.
  assert.equal(browserRequestHeaders({ url: "https://a.example/x.js", resourceType: "script", requestHeaders: {} }, hints), null);
  assert.equal(browserRequestHeaders({ url: "http://a.example/", resourceType: "mainFrame", requestHeaders: {} }, hints), null);
  assert.ok(browserRequestHeaders({ url: "http://localhost:3000/", resourceType: "subFrame", requestHeaders: {} }, hints));
  assert.equal(browserRequestHeaders({ url: "https://a.example/", resourceType: "mainFrame", requestHeaders: { "Sec-CH-UA": "x" } }, hints), null);
  assert.equal(isPotentiallyTrustworthy("http://127.0.0.1:8080/"), true);
  assert.equal(isPotentiallyTrustworthy("not a url"), false);
});

test("requests of a page and navigator.userAgent carry one identity, on Google sign-in and everywhere else", () => {
  const clean = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/156.0.0.0 Safari/537.36";
  const electron = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/156.0.8078.129 Electron/45.7.0 Safari/537.36";
  const listeners: Array<{ event: string; run: (event: unknown) => void }> = [];
  const set: string[] = [];
  let current = clean;
  let shown = "";
  const guest = {
    isDestroyed: () => false,
    getURL: () => shown,
    getUserAgent: () => current,
    setUserAgent: (ua: string) => { current = ua; set.push(ua); },
    on: (event: string, run: (event: unknown) => void) => listeners.push({ event, run }),
  };
  alignUserAgentWithRequests(guest as never, () => electron);
  alignUserAgentWithRequests(guest as never, () => electron);
  assert.equal(listeners.length, 2, "attached once per guest");
  const navigate = (url: string, over: object = {}, event = "did-start-navigation") => {
    for (const each of listeners) if (each.event === event) each.run({ url, isMainFrame: true, isSameDocument: false, ...over });
  };
  const headerFor = (url: string, resourceType: string, pageUrl?: string) => {
    const headers = { "User-Agent": current, "Sec-CH-UA": "x" };
    return (browserRequestHeaders({ url, resourceType, ...(pageUrl ? { pageUrl } : {}), requestHeaders: headers }, {}, { googleAuthUserAgent: electron }) ?? headers)["User-Agent"];
  };
  const signIn = "https://accounts.google.com/v3/signin";
  const shop = "https://shop.example/cart";

  navigate(shop);
  navigate(signIn, { isMainFrame: false });
  navigate(shop + "#a", { isSameDocument: true });
  assert.deepEqual(set, [], "an ordinary page keeps the clean identity");
  assert.equal(headerFor("https://accounts.google.com/gsi/iframe", "subFrame", shop), current, "a sign-in frame on another site's page");

  navigate(signIn);
  assert.equal(current, electron);
  assert.equal(headerFor(signIn, "mainFrame"), current);
  assert.equal(headerFor("https://play.google.com/log", "xhr", signIn), current, "a request whose referrer the page withheld");

  navigate(shop);
  assert.equal(current, clean);
  assert.equal(headerFor(shop, "mainFrame", signIn), current);

  navigate("https://shop.example/auth/google");
  assert.equal(current, clean);
  shown = signIn;
  navigate("", {}, "did-stop-loading");
  assert.equal(current, electron, "a redirect into the sign-in page, once it has loaded");
  assert.ok(!listeners.some((each) => each.event.includes("redirect")), "Chromium aborts when the user agent changes during a redirect");
  alignUserAgentWithRequests({} as never);
});
