import { describe, expect, it, vi } from "vite-plus/test";

import {
  ANDROID_RELEASES_API_URL,
  compareAndroidVersions,
  createAndroidReleaseChecker,
  isPinnedGitHubReleaseDownloadUrl,
  isReleaseNewerThanInstalled,
  parseAndroidReleaseBodyMetadata,
  parseAndroidVersion,
  selectAndroidReleaseAsset,
  selectLatestAndroidRelease,
  type GitHubReleaseAsset,
  type GitHubReleasePayload,
  type InstalledAndroidAppInfo,
} from "./androidReleaseChecker";

const DOWNLOAD_BASE =
  "https://github.com/goat-si/goat2-releases/releases/download/goat2-android-v0.1.0-beta.20261213.4";

function makeAssets(tag = "20261213.4", abis = ["arm64-v8a", "armeabi-v7a", "x86", "x86_64"]): GitHubReleaseAsset[] {
  const base = `https://github.com/goat-si/goat2-releases/releases/download/goat2-android-v0.1.0-beta.${tag}`;
  const out: GitHubReleaseAsset[] = [];
  for (const abi of abis) {
    const apk = `goat2-android-beta-${tag}-${abi}.apk`;
    out.push(
      { name: apk, size: 117_767_120, browser_download_url: `${base}/${apk}` },
      { name: `${apk}.sha256`, size: 110, browser_download_url: `${base}/${apk}.sha256` },
    );
  }
  return out;
}

function makeAndroidRelease(overrides: Partial<GitHubReleasePayload> = {}): GitHubReleasePayload {
  return {
    tag_name: "goat2-android-v0.1.0-beta.20261213.4",
    name: "GOAT 2 Android Beta 0.1.0-beta.20261213.4 (fea601f50c8)",
    body: "- Package: `si.goat.goat2.mobile`, `versionName 0.1.0-beta.20261213.4`, `versionCode 29952683`",
    draft: false,
    prerelease: true,
    published_at: "2026-12-13T11:56:11Z",
    html_url: "https://github.com/goat-si/goat2-releases/releases/tag/goat2-android-v0.1.0-beta.20261213.4",
    assets: makeAssets("20261213.4"),
    ...overrides,
  };
}

const INSTALLED_ARM64: InstalledAndroidAppInfo = {
  packageName: "si.goat.goat2.mobile",
  versionName: "0.1.0-beta.20261213.3",
  versionCode: 29952682,
  supportedAbis: ["arm64-v8a", "armeabi-v7a"],
};

describe("androidReleaseChecker pure helpers", () => {
  it("parses and compares SemVer and date-stamped beta tags accurately", () => {
    const beta3 = parseAndroidVersion("goat2-android-v0.1.0-beta.20261213.3");
    const beta4 = parseAndroidVersion("goat2-android-v0.1.0-beta.20261213.4");
    const beta10 = parseAndroidVersion("goat2-android-v0.1.0-beta.20261213.10");
    const stable = parseAndroidVersion("goat2-android-v0.1.0");
    expect(beta3).not.toBeNull();
    expect(beta4).not.toBeNull();
    expect(beta10).not.toBeNull();
    expect(stable).not.toBeNull();
    if (!beta3 || !beta4 || !beta10 || !stable) throw new Error("expected parsed versions");

    expect(compareAndroidVersions(beta4, beta3)).toBe(1);
    expect(compareAndroidVersions(beta10, beta4)).toBe(1);
    expect(compareAndroidVersions(stable, beta10)).toBe(1);
    expect(compareAndroidVersions(beta4, beta4)).toBe(0);
  });

  it("extracts versionCode, versionName, and packageName from release body", () => {
    const meta = parseAndroidReleaseBodyMetadata(
      "- Package: `si.goat.goat2.mobile`, `versionName 0.1.0-beta.20261213.4`, `versionCode 29952683`",
    );
    expect(meta).toEqual({
      versionCode: 29952683,
      versionName: "0.1.0-beta.20261213.4",
      packageName: "si.goat.goat2.mobile",
    });
  });

  it("prefers numeric versionCode when both installed and release report it, and falls back to SemVer", () => {
    expect(
      isReleaseNewerThanInstalled(
        { versionName: "0.1.0-beta.20261213.3", versionCode: 29952682 },
        { tagName: "goat2-android-v0.1.0-beta.20261213.4", versionName: "0.1.0-beta.20261213.4", versionCode: 29952683 },
      ),
    ).toBe(true);
    expect(
      isReleaseNewerThanInstalled(
        { versionName: "0.1.0-beta.20261213.3", versionCode: 29952683 },
        { tagName: "goat2-android-v0.1.0-beta.20261213.4", versionName: "0.1.0-beta.20261213.4", versionCode: 29952683 },
      ),
    ).toBe(false);
    expect(
      isReleaseNewerThanInstalled(
        { versionName: "0.1.0-beta.20261213.3", versionCode: 0 },
        { tagName: "goat2-android-v0.1.0-beta.20261213.4", versionName: "0.1.0-beta.20261213.4", versionCode: null },
      ),
    ).toBe(true);
  });

  it("selects the highest-priority ABI with paired .sha256 sidecar and distinguishes x86 vs x86_64", () => {
    const assets = makeAssets("20261213.4");
    const arm64 = selectAndroidReleaseAsset(assets, ["arm64-v8a", "armeabi-v7a"]);
    expect(arm64?.abi).toBe("arm64-v8a");
    expect(arm64?.apkFileName).toBe("goat2-android-beta-20261213.4-arm64-v8a.apk");
    expect(arm64?.sha256FileName).toBe("goat2-android-beta-20261213.4-arm64-v8a.apk.sha256");

    const x86Only = selectAndroidReleaseAsset(
      makeAssets("20261213.4", ["x86_64"]),
      ["x86"],
    );
    expect(x86Only).toBeNull();

    const x8664 = selectAndroidReleaseAsset(assets, ["x86_64", "x86"]);
    expect(x8664?.abi).toBe("x86_64");
  });

  it("fails closed when .sha256 sidecar is missing or download URL is not pinned to goat2-releases", () => {
    const missingSidecar: GitHubReleaseAsset[] = [
      {
        name: "goat2-android-beta-20261213.4-arm64-v8a.apk",
        size: 100,
        browser_download_url: `${DOWNLOAD_BASE}/goat2-android-beta-20261213.4-arm64-v8a.apk`,
      },
    ];
    expect(selectAndroidReleaseAsset(missingSidecar, ["arm64-v8a"])).toBeNull();

    expect(isPinnedGitHubReleaseDownloadUrl(`${DOWNLOAD_BASE}/app.apk`)).toBe(true);
    expect(isPinnedGitHubReleaseDownloadUrl("http://github.com/goat-si/goat2-releases/releases/download/v1/a.apk")).toBe(false);
    expect(isPinnedGitHubReleaseDownloadUrl("https://evil.example/goat-si/goat2-releases/releases/download/v1/a.apk")).toBe(false);
    expect(isPinnedGitHubReleaseDownloadUrl("https://github.com/other/repo/releases/download/v1/a.apk")).toBe(false);
  });

  it("ignores drafts, desktop releases, and mismatched package variants", () => {
    const releases: GitHubReleasePayload[] = [
      makeAndroidRelease({ draft: true, tag_name: "goat2-android-v9.9.9" }),
      {
        tag_name: "goat2-v0.1.0-nightly.20261213.5",
        name: "GOAT 2 Nightly",
        body: null,
        published_at: "2026-12-13T13:00:00Z",
        assets: [],
      },
      makeAndroidRelease({
        tag_name: "goat2-android-v0.1.0-beta.20261213.4",
      }),
    ];
    const selected = selectLatestAndroidRelease(releases, INSTALLED_ARM64);
    expect(selected?.tagName).toBe("goat2-android-v0.1.0-beta.20261213.4");

    // Dev package must not receive a production APK candidate.
    const devSelected = selectLatestAndroidRelease(releases, {
      ...INSTALLED_ARM64,
      packageName: "si.goat.goat2.mobile.dev",
    });
    expect(devSelected).toBeNull();
  });
});

describe("createAndroidReleaseChecker", () => {
  it("paginates boundedly across desktop releases to find the latest Android release", async () => {
    const desktopRelease: GitHubReleasePayload = {
      tag_name: "goat2-v0.1.0-nightly.20261214.1",
      name: "GOAT 2 Nightly",
      body: null,
      published_at: "2026-12-14T00:00:00Z",
      assets: [],
    };
    const fetchMock = vi
      .fn<typeof fetch>()
      .mockResolvedValueOnce(
        new Response(JSON.stringify([desktopRelease]), {
          status: 200,
          headers: {
            etag: '"page-1-etag"',
            link: '<https://api.github.com/repos/goat-si/goat2-releases/releases?per_page=100&page=2>; rel="next"',
          },
        }),
      )
      .mockResolvedValueOnce(
        new Response(JSON.stringify([makeAndroidRelease()]), {
          status: 200,
        }),
      );

    const checker = createAndroidReleaseChecker({ fetchImpl: fetchMock, now: () => 1_000_000 });
    const result = await checker.check(INSTALLED_ARM64, { manual: true });

    expect(fetchMock).toHaveBeenCalledTimes(2);
    expect(fetchMock.mock.calls[0]?.[0]).toBe(ANDROID_RELEASES_API_URL);
    expect(result.status).toBe("available");
    if (result.status === "available") {
      expect(result.release.tagName).toBe("goat2-android-v0.1.0-beta.20261213.4");
      expect(result.release.asset.abi).toBe("arm64-v8a");
    }
  });

  it("reuses cache within TTL and sends If-None-Match ETag on refresh (304 Not Modified)", async () => {
    let clock = 10_000;
    const fetchMock = vi
      .fn<typeof fetch>()
      .mockResolvedValueOnce(
        new Response(JSON.stringify([makeAndroidRelease()]), {
          status: 200,
          headers: { etag: '"abc123"' },
        }),
      )
      .mockResolvedValueOnce(new Response(null, { status: 304 }));

    const checker = createAndroidReleaseChecker({
      fetchImpl: fetchMock,
      now: () => clock,
      cacheTtlMs: 60_000,
    });

    const first = await checker.check(INSTALLED_ARM64);
    expect(first.status).toBe("available");
    expect(fetchMock).toHaveBeenCalledTimes(1);

    clock += 10_000;
    const cached = await checker.check(INSTALLED_ARM64);
    expect(cached.status).toBe("available");
    if (cached.status === "available") expect(cached.fromCache).toBe(true);
    expect(fetchMock).toHaveBeenCalledTimes(1);

    clock += 70_000;
    const revalidated = await checker.check(INSTALLED_ARM64);
    expect(revalidated.status).toBe("available");
    expect(fetchMock).toHaveBeenCalledTimes(2);
    const secondHeaders = fetchMock.mock.calls[1]?.[1]?.headers as Record<string, string>;
    expect(secondHeaders["If-None-Match"]).toBe('"abc123"');
  });

  it("respects GitHub rate-limit headers and backs off without hammering the API", async () => {
    let clock = 1_000_000;
    const fetchMock = vi.fn<typeof fetch>().mockResolvedValueOnce(
      new Response("rate limit", {
        status: 403,
        headers: {
          "x-ratelimit-remaining": "0",
          "x-ratelimit-reset": String(Math.floor((clock + 120_000) / 1000)),
        },
      }),
    );

    const checker = createAndroidReleaseChecker({ fetchImpl: fetchMock, now: () => clock });
    const first = await checker.check(INSTALLED_ARM64, { manual: true });
    expect(first.status).toBe("error");
    if (first.status === "error") expect(first.code).toBe("rate-limited");

    clock += 10_000;
    const secondAuto = await checker.check(INSTALLED_ARM64, { manual: false });
    expect(secondAuto).toEqual({ status: "skipped", reason: "rate-limited" });
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });

  it("skips automatic checks when offline or in background, and surfaces offline errors on manual checks", async () => {
    const fetchMock = vi.fn<typeof fetch>();
    const offlineChecker = createAndroidReleaseChecker({
      fetchImpl: fetchMock,
      isOnline: async () => false,
    });
    expect(await offlineChecker.check(INSTALLED_ARM64, { manual: false })).toEqual({
      status: "skipped",
      reason: "offline",
    });
    expect(await offlineChecker.check(INSTALLED_ARM64, { manual: true })).toMatchObject({
      status: "error",
      code: "offline",
    });

    const backgroundChecker = createAndroidReleaseChecker({
      fetchImpl: fetchMock,
      isForeground: () => false,
    });
    expect(await backgroundChecker.check(INSTALLED_ARM64, { manual: false })).toEqual({
      status: "skipped",
      reason: "background",
    });
    expect(fetchMock).not.toHaveBeenCalled();
  });
});
