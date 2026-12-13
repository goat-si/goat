package expo.modules.goatandroidupdater

import org.junit.Assert.assertEquals
import org.junit.Assert.fail
import org.junit.Test
import java.net.URI

class ApkUrlValidatorTest {
  private val validInitial =
    "https://github.com/goat-si/goat2-releases/releases/download/" +
      "goat2-android-v0.1.0-beta.20261213.4/goat2-android-beta-20261213.4-arm64-v8a.apk"

  @Test
  fun acceptsPinnedGitHubReleaseUrlAndAllowedCdnRedirects() {
    val initial = GitHubReleaseUrlValidator.validateInitialUrl(validInitial)
    assertEquals("github.com", initial.host)

    val objectsCdn = GitHubReleaseUrlValidator.validateRedirectUrl(
      initial,
      "https://objects.githubusercontent.com/github-production-release-asset-2e65be/asset.apk?sig=1",
    )
    assertEquals("objects.githubusercontent.com", objectsCdn.host)

    val releaseAssetsCdn = GitHubReleaseUrlValidator.validateRedirectUrl(
      initial,
      "https://release-assets.githubusercontent.com/github-production-release-asset/asset.apk" +
        "?X-Amz-Credential=releaseassetproduction%2F20261213%2Fus-east-1%2Fs3%2Faws4_request" +
        "&response-content-type=application%2Foctet-stream" +
        "&response-content-disposition=attachment%3B%20filename%3Dgoat2-v0.1.0.apk",
    )
    assertEquals("release-assets.githubusercontent.com", releaseAssetsCdn.host)
  }

  @Test
  fun rejectsNonHttpsWrongRepoLookalikeHostsAndUserinfo() {
    val badInitialUrls = listOf(
      "http://github.com/goat-si/goat2-releases/releases/download/v1/a.apk",
      "file:///data/local/tmp/a.apk",
      "content://evil/a.apk",
      "https://github.com/evil-org/goat2-releases/releases/download/v1/a.apk",
      "https://github.com/goat-si/goat2-releases/releases/download/../../evil/a.apk",
      "https://github.com/goat-si/goat2-releases/releases/download/%2e%2e/evil/a.apk",
      "https://codeload.github.com/goat-si/goat2-releases/zip/main",
      "https://github.com@evil.example/goat-si/goat2-releases/releases/download/v1/a.apk",
      "https://github.com.evil.example/goat-si/goat2-releases/releases/download/v1/a.apk",
      "https://github.com.:443/goat-si/goat2-releases/releases/download/v1/a.apk",
      "https://github.com:8443/goat-si/goat2-releases/releases/download/v1/a.apk",
      "https://github.com/goat-si\\goat2-releases/releases/download/v1/a.apk",
    )
    for (badUrl in badInitialUrls) {
      assertRejected("initial $badUrl") {
        GitHubReleaseUrlValidator.validateInitialUrl(badUrl)
      }
    }
  }

  @Test
  fun rejectsHttpsToHttpAndDisallowedRedirectTargets() {
    val current = URI(validInitial)
    val badRedirects = listOf(
      "http://objects.githubusercontent.com/asset.apk",
      "https://codeload.github.com/asset.apk",
      "https://evil.example/asset.apk",
      "https://objects.githubusercontent.com.evil.example/asset.apk",
      "https://user:pass@objects.githubusercontent.com/asset.apk",
      "https://objects.githubusercontent.com:8080/asset.apk",
      "../../../other-org/other-repo/releases/download/v1/evil.apk",
      "https://github.com/other-org/evil/releases/download/v1/evil.apk",
      "",
    )
    for (location in badRedirects) {
      assertRejected("redirect $location") {
        GitHubReleaseUrlValidator.validateRedirectUrl(current, location)
      }
    }
  }

  private fun assertRejected(label: String, block: () -> Unit) {
    try {
      block()
      fail("Expected rejection for $label")
    } catch (_: UpdaterException) {
      // Expected fail-closed rejection.
    }
  }
}
