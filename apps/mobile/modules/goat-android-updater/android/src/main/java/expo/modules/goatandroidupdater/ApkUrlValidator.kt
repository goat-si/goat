package expo.modules.goatandroidupdater

import java.net.URI
import java.net.URISyntaxException
import java.util.Locale

interface ApkUrlValidator {
  fun validateInitialUrl(rawUrl: String): URI
  fun validateRedirectUrl(currentUri: URI, locationHeader: String): URI
}

object GitHubReleaseUrlValidator : ApkUrlValidator {
  private const val RELEASES_PATH_PREFIX = "/goat-si/goat2-releases/releases/download/"
  private val REDIRECT_ALLOWED_HOSTS = setOf(
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
  )

  override fun validateInitialUrl(rawUrl: String): URI {
    val uri = parseStrictHttpsUri(rawUrl)
    val host = uri.host.lowercase(Locale.US)
    if (host != "github.com") {
      throw UpdaterException("INVALID_URL", "Release URL must point to github.com.")
    }
    val rawPath = uri.rawPath ?: ""
    if (!rawPath.startsWith(RELEASES_PATH_PREFIX) || hasPathTraversal(rawPath)) {
      throw UpdaterException(
        "INVALID_URL",
        "Release URL must point to goat-si/goat2-releases download assets.",
      )
    }
    return uri
  }

  override fun validateRedirectUrl(currentUri: URI, locationHeader: String): URI {
    val trimmed = locationHeader.trim()
    if (trimmed.isEmpty() || trimmed.contains('\\')) {
      throw UpdaterException("INVALID_REDIRECT", "Redirect location is empty or invalid.")
    }
    val rawLocationUri = try {
      URI(trimmed)
    } catch (error: URISyntaxException) {
      throw UpdaterException("INVALID_REDIRECT", "Redirect location is malformed.", error)
    }
    if (hasPathTraversal(rawLocationUri.rawPath ?: "")) {
      throw UpdaterException("INVALID_REDIRECT", "Redirect path contains traversal segments.")
    }
    val resolved = try {
      currentUri.resolve(rawLocationUri)
    } catch (error: IllegalArgumentException) {
      throw UpdaterException("INVALID_REDIRECT", "Redirect URL could not be resolved.", error)
    }
    val uri = parseStrictHttpsUri(resolved.toString())
    val host = uri.host.lowercase(Locale.US)
    if (host !in REDIRECT_ALLOWED_HOSTS) {
      throw UpdaterException("INVALID_REDIRECT", "Redirect host is not allowed: $host")
    }
    val rawPath = uri.rawPath ?: ""
    if (hasPathTraversal(rawPath)) {
      throw UpdaterException("INVALID_REDIRECT", "Redirect path contains traversal segments.")
    }
    if (host == "github.com" && !rawPath.startsWith(RELEASES_PATH_PREFIX)) {
      throw UpdaterException(
        "INVALID_REDIRECT",
        "GitHub redirect must stay under goat-si/goat2-releases download assets.",
      )
    }
    return uri
  }

  private fun parseStrictHttpsUri(rawUrl: String): URI {
    if (rawUrl.isBlank() || rawUrl.contains('\\')) {
      throw UpdaterException("INVALID_URL", "Download URL is empty or malformed.")
    }
    val uri = try {
      URI(rawUrl)
    } catch (error: URISyntaxException) {
      throw UpdaterException("INVALID_URL", "Download URL is malformed.", error)
    }
    val scheme = uri.scheme?.lowercase(Locale.US)
    if (scheme != "https") {
      throw UpdaterException("INVALID_URL", "Only HTTPS download URLs are permitted.")
    }
    if (uri.rawUserInfo != null) {
      throw UpdaterException("INVALID_URL", "Download URL must not contain user credentials.")
    }
    val host = uri.host?.lowercase(Locale.US)
    if (host.isNullOrEmpty() || host.endsWith('.')) {
      throw UpdaterException("INVALID_URL", "Download URL host is missing or invalid.")
    }
    if (uri.port != -1 && uri.port != 443) {
      throw UpdaterException("INVALID_URL", "Download URL must use default HTTPS port 443.")
    }
    return uri
  }

  private fun hasPathTraversal(rawPath: String): Boolean {
    val decoded = rawPath.lowercase(Locale.US)
    if (decoded.contains("%2e") || decoded.contains("%2f") || decoded.contains("%5c")) {
      return true
    }
    return rawPath.split('/').any { segment -> segment == ".." || segment == "." }
  }
}
