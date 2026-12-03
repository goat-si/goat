// Chromium launch and sandbox policy for @goat2/browser-helper.
// Lifted from GOAT v1 apps/server/src/preview/PreviewBrowserHost.ts:18 and
// ServerBrowserContexts.ts:174-175 @ 916b5ccc1b2: Chromium's renderer sandbox is enabled
// by default on all platforms (including Linux); only an explicit operator opt-out disables it.

export function isSandboxDisabled(env: Readonly<Record<string, string | undefined>> = process.env): boolean {
  return env["GOAT2_BROWSER_HELPER_SANDBOX"] === "0" || env["GOAT_SERVER_BROWSER_SANDBOX"] === "0";
}

export function launchArgsForPlatform(
  _platform: NodeJS.Platform,
  options?: { readonly proxyUrl?: string },
): ReadonlyArray<string> {
  return [
    ...(options?.proxyUrl
      ? [
          `--proxy-server=${options.proxyUrl}`,
          "--proxy-bypass-list=<-loopback>",
          "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
          "--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE 127.0.0.1",
        ]
      : []),
    "--disable-dev-shm-usage",
    "--disable-gpu",
  ];
}
