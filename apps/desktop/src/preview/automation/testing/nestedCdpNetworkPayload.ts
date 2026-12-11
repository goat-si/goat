// A raw CDP Network payload with cookie and auth fields at every depth from 1 to 6 (scrub and recorder tests).
export const COOKIE = "sid=SECRETCOOKIEVALUE42";
export const AUTH = "Bearer SECRETBEARERTOKEN42";

/** One CDP payload with cookies and auth headers at every depth from 1 to 6. */
export function nestedNetworkPayload(): Record<string, unknown> {
  let deepest: Record<string, unknown> = {
    associatedCookies: [{ cookie: { name: "sid", value: "SECRETCOOKIEVALUE42" }, blockedReasons: [] }],
    headersText: `GET / HTTP/1.1\r\nCookie: ${COOKIE}\r\nAuthorization: ${AUTH}\r\n`,
  };
  for (let level = 0; level < 4; level++) {
    deepest = {
      wrapper: deepest,
      blockedCookies: [{ cookieLine: `Set-Cookie: ${COOKIE}`, blockedReasons: ["SameSiteLax"] }],
      exemptedCookies: [{ cookie: { value: "SECRETCOOKIEVALUE42" } }],
      binaryResponseHeaders: Buffer.from(`set-cookie: ${COOKIE}`).toString("base64"),
      headers: { Cookie: COOKIE, "Set-Cookie": COOKIE, Authorization: AUTH, "Proxy-Authorization": AUTH, Accept: "*/*" },
    };
  }
  return {
    requestId: "R1",
    timestamp: 1,
    type: "XHR",
    request: { url: "https://app.example/api?token=x", method: "GET", headers: { Cookie: COOKIE, Authorization: AUTH, Accept: "*/*" } },
    extra: deepest,
  };
}
