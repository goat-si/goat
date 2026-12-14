package expo.modules.goatthreadfeed

import java.net.URI
import java.net.URISyntaxException

/**
 * An http(s) URL with a host and no user info, control characters or whitespace.
 * Kept in `FeedPolicies.kt` so WebView popup guards work even when Rust is unlinked.
 */
fun feedIsHttpUrl(value: String): Boolean {
  val lower = value.lowercase()
  val rest = when {
    lower.startsWith("https://") -> value.substring(8)
    lower.startsWith("http://") -> value.substring(7)
    else -> return false
  }
  for (i in value.indices) {
    val code = value[i].code
    if (code <= 0x20 || code == 0x7f) return false
  }
  val end = rest.indexOfFirst { it == '/' || it == '?' || it == '#' }.let { if (it < 0) rest.length else it }
  val authority = rest.substring(0, end)
  return authority.isNotEmpty() && !authority.contains('@')
}

/** Which cookie jar and storage a feed WebView may use. */
sealed class WebViewIsolation {
  /** A WebView profile of its own: cookies, storage and cache apart from the app's default profile. */
  data class Profile(val name: String) : WebViewIsolation()
  /** The default profile, as the existing React Native WebView for this kind uses. */
  object Shared : WebViewIsolation() { override fun toString() = "Shared" }
  /** No safe isolation on this device: the row gets no WebView. */
  object Unavailable : WebViewIsolation() { override fun toString() = "Unavailable" }
}

/**
 * Html renders run in incognito in the RN view (no shared cookies or storage). Android has no per-view
 * incognito, and the RN prop clears every cookie in the app, so the native feed gives renders their own
 * WebView profile instead; without profile support it shows no render rather than share the app's jar.
 */
object FeedWebViewIsolation {
  const val RENDER_PROFILE = "goat-thread-feed-render"

  fun plan(kind: FeedKind, multiProfileSupported: Boolean): WebViewIsolation = when {
    kind != FeedKind.HTML_RENDER -> WebViewIsolation.Shared
    multiProfileSupported -> WebViewIsolation.Profile(RENDER_PROFILE)
    else -> WebViewIsolation.Unavailable
  }
}

/** WebView navigation rules, the same as the TS reference and the current RN WebViews. */
object FeedNavigationPolicy {
  private val HTTPS_FRAME_DOMAIN = Regex("^https://(\\*\\.)?([a-z0-9-]+(?:\\.[a-z0-9-]+)*)(?::(\\d{1,5}))?$", RegexOption.IGNORE_CASE)

  fun withoutFragment(url: String): String = url.substringBefore('#')

  /** An html render loads only its own host URL (fragment ignored). */
  fun htmlRenderAllows(url: String, uri: String): Boolean = url.isNotEmpty() && withoutFragment(url) == withoutFragment(uri)

  private class HttpUrl(val scheme: String, val host: String, val port: String, val href: String)

  private fun parseHttpUrl(raw: String): HttpUrl? {
    if (raw.isEmpty() || raw.any { it.code <= 0x1f || it.code == 0x7f }) return null
    val uri = try { URI(raw) } catch (_: URISyntaxException) { return null }
    val scheme = uri.scheme?.lowercase() ?: return null
    if (scheme != "http" && scheme != "https") return null
    val host = uri.host?.lowercase() ?: return null
    if (host.isEmpty() || uri.rawUserInfo != null) return null
    val defaultPort = if (scheme == "https") 443 else 80
    val port = if (uri.port == -1 || uri.port == defaultPort) "" else uri.port.toString()
    val path = uri.rawPath.let { if (it.isNullOrEmpty()) "/" else it }
    val query = uri.rawQuery?.let { "?" + it } ?: ""
    val href = scheme + "://" + host + (if (port.isEmpty()) "" else ":" + port) + path + query
    return HttpUrl(scheme, host, port, href)
  }

  private fun matchesHttpsFrameDomain(target: HttpUrl, frameDomains: List<String>): Boolean {
    if (target.scheme != "https" || frameDomains.isEmpty()) return false
    val targetPort = if (target.port.isEmpty()) "443" else target.port
    for (domain in frameDomains) {
      val match = HTTPS_FRAME_DOMAIN.find(domain) ?: continue
      val wildcard = match.groupValues[1].isNotEmpty()
      val host = match.groupValues[2].lowercase()
      val port = match.groupValues[3].ifEmpty { "443" }
      if (targetPort != port) continue
      if (if (wildcard) target.host.endsWith(".$host") else target.host == host) return true
    }
    return false
  }

  /** Same rule as `shouldAllowMcpAppNavigation`. */
  fun mcpAppAllows(url: String, isTopFrame: Boolean?, appUri: String, frameDomains: List<String>, platform: String = "android"): Boolean {
    if (url.isEmpty()) return false
    if (withoutFragment(url) == "about:blank") return true
    val initial = parseHttpUrl(appUri) ?: return false
    val target = parseHttpUrl(url) ?: return false
    if (withoutFragment(target.href) == withoutFragment(initial.href)) return true
    return (isTopFrame == false || platform == "android") && matchesHttpsFrameDomain(target, frameDomains)
  }
}

enum class WebViewPressure(val wire: String) {
  NORMAL("normal"), MEMORY_WARNING("memoryWarning"), BACKGROUND("background");

  companion object {
    fun of(wire: String): WebViewPressure = values().first { it.wire == wire }
  }
}

/**
 * `ComponentCallbacks2.onTrimMemory` level -> WebView pressure (the values of `TRIM_MEMORY_UI_HIDDEN` = 20 and
 * `TRIM_MEMORY_RUNNING_LOW` = 10, kept here so the pure core compiles without the Android SDK). Hidden or any
 * background level releases every WebView; running low keeps one.
 */
fun webViewPressureForTrimLevel(level: Int): WebViewPressure? = when {
  level >= 20 -> WebViewPressure.BACKGROUND
  level >= 10 -> WebViewPressure.MEMORY_WARNING
  else -> null
}

/** Live WebViews, most recently used first. Evicted rows show a restore control (no snapshots). */
class WebViewLru {
  companion object {
    const val NORMAL_CAP = 2
    const val MEMORY_WARNING_CAP = 1
    const val BACKGROUND_CAP = 0

    fun cap(pressure: WebViewPressure): Int = when (pressure) {
      WebViewPressure.NORMAL -> NORMAL_CAP
      WebViewPressure.MEMORY_WARNING -> MEMORY_WARNING_CAP
      WebViewPressure.BACKGROUND -> BACKGROUND_CAP
    }
  }

  private val liveIds = ArrayList<String>()
  var pressure = WebViewPressure.NORMAL
    private set

  val live: List<String> get() = liveIds.toList()

  data class Touch(val granted: Boolean, val evicted: List<String>)

  fun touch(id: String): Touch {
    val cap = cap(pressure)
    if (cap == 0) return Touch(false, emptyList())
    liveIds.remove(id)
    liveIds.add(0, id)
    return Touch(true, trim(cap))
  }

  fun setPressure(next: WebViewPressure): List<String> {
    pressure = next
    return trim(cap(next))
  }

  fun remove(id: String) {
    liveIds.remove(id)
  }

  private fun trim(cap: Int): List<String> {
    val evicted = ArrayList<String>()
    while (liveIds.size > cap) evicted.add(liveIds.removeAt(liveIds.size - 1))
    return evicted
  }
}

data class ScrollPositionEvent(val pinned: Boolean, val nearBottom: Boolean)

enum class KeyboardLiftMode(val wire: String) {
  PERSISTENT("persistent"), WHEN_AT_END("whenAtEnd");

  companion object {
    fun of(wire: String?): KeyboardLiftMode = values().firstOrNull { it.wire == wire } ?: WHEN_AT_END
  }
}

/**
 * Keeps the newest row visible while the user stays at the bottom. Only user scrolls (drag or fling)
 * change the pin; programmatic moves and item measurement never do.
 */
class PinnedTailAnchor(private val threshold: Double = 24.0) {
  var pinned = true
    private set
  var nearBottom = true
    private set
  var liftMode = KeyboardLiftMode.WHEN_AT_END
  private var emitted = ScrollPositionEvent(pinned = true, nearBottom = true)

  fun contentChanged(contentHeight: Double, viewport: Double): Double? =
    if (pinned) maxOf(0.0, contentHeight - viewport) else null

  fun scrolled(offset: Double, contentHeight: Double, viewport: Double, user: Boolean): ScrollPositionEvent? {
    val distance = maxOf(0.0, contentHeight - (offset + viewport))
    nearBottom = distance <= threshold
    if (user) pinned = nearBottom
    return emit()
  }

  data class Inset(val target: Double?, val emit: ScrollPositionEvent?)

  fun insetChanged(contentHeight: Double, viewport: Double): Inset {
    if (liftMode == KeyboardLiftMode.PERSISTENT) pinned = true
    if (!pinned) return Inset(null, emit())
    nearBottom = true
    return Inset(maxOf(0.0, contentHeight - viewport), emit())
  }

  /** A send (or another explicit "go to the end"): pin again and scroll to the tail. */
  fun repin(contentHeight: Double, viewport: Double): Inset {
    pinned = true
    nearBottom = true
    return Inset(maxOf(0.0, contentHeight - viewport), emit())
  }

  /** A jump to a row: stop following the tail until the user returns to it or the caller re-pins. */
  fun unpin(): ScrollPositionEvent? {
    pinned = false
    return emit()
  }

  private fun emit(): ScrollPositionEvent? {
    val current = ScrollPositionEvent(pinned, nearBottom)
    if (current == emitted) return null
    emitted = current
    return current
  }
}

/**
 * Where a tapped link goes: the shared markdown link rules (`crates/goat2-client-markdown/src/links.rs`, the TS
 * `classifyFeedLink`). http(s) and mailto are web links, GOAT thread links open the thread, citation and context
 * links go to the app, file paths keep their `:line` position, every other scheme is blocked. `value` is null
 * only for `blocked`.
 */
data class FeedLinkTarget(val kind: String, val value: String?) {
  companion object {
    private val BLOCKED = FeedLinkTarget("blocked", null)
    private val SCHEME = Regex("^[A-Za-z][A-Za-z0-9+.-]*$")
    private val WINDOWS_DRIVE = Regex("^[A-Za-z]:[\\\\/]")

    private fun isDigits(value: String) = value.isNotEmpty() && value.all { it in '0'..'9' }

    private fun isPositionOnly(rest: String): Boolean {
      val colon = rest.indexOf(':')
      if (colon >= 0) return isDigits(rest.substring(0, colon)) && isDigits(rest.substring(colon + 1))
      val dash = rest.indexOf('-')
      if (dash >= 0) return isDigits(rest.substring(0, dash)) && isDigits(rest.substring(dash + 1))
      return isDigits(rest)
    }

    private fun percentDecode(value: String): String =
      try { java.net.URLDecoder.decode(value.replace("+", "%2B"), "UTF-8") } catch (_: IllegalArgumentException) { value }

    fun classify(raw: String, image: Boolean): FeedLinkTarget {
      // Browsers drop tab and newline anywhere and C0 controls / spaces at both ends.
      val cleaned = raw.filter { it != '\t' && it != '\n' && it != '\r' }.trim { it.code <= 0x20 }
      if (cleaned.isEmpty()) return BLOCKED
      val colon = cleaned.indexOf(':')
      val windowsAbsolute = WINDOWS_DRIVE.containsMatchIn(cleaned) || cleaned.startsWith("\\\\")
      val scheme = if (colon > 0 && !windowsAbsolute && SCHEME.matches(cleaned.substring(0, colon))) cleaned.substring(0, colon) else null
      val lower = scheme?.lowercase()
      if (image) return if (lower == "http" || lower == "https") FeedLinkTarget("media", cleaned) else BLOCKED
      if (scheme != null && lower != null) {
        val rest = cleaned.substring(colon + 1)
        if (lower == "javascript" || lower == "vbscript" || lower == "data") return BLOCKED
        // `main.rs:42` is a file position; `tel:123` is a scheme (a file name has an extension).
        if (scheme.contains('.') && !rest.startsWith("//") && isPositionOnly(rest)) return FeedLinkTarget("file", cleaned)
        return when (lower) {
          "http", "https", "mailto" -> FeedLinkTarget("web", cleaned)
          "goat-thread", "t3-thread" -> {
            val id = if (rest.startsWith("//v1/")) rest.substring(5) else ""
            val decoded = percentDecode(id)
            val bad = id.isEmpty() || id.any { it in "/?#\\" || it.isWhitespace() || it.code < 0x20 || it.code == 0x7f } ||
              decoded == "." || decoded == ".." || decoded.contains('/') || decoded.contains('\\')
            if (bad) BLOCKED else FeedLinkTarget("thread", id)
          }
          "goat-citation", "t3-citation", "goat-context", "t3-context" ->
            if (rest.startsWith("//v1/")) FeedLinkTarget("goat", cleaned) else BLOCKED
          "file" -> {
            val path = if (rest.startsWith("//")) rest.substring(2) else rest
            if (path.isEmpty()) BLOCKED else FeedLinkTarget("file", path)
          }
          else -> BLOCKED
        }
      }
      // An in-document anchor has nowhere to go in a feed; a protocol-relative link leaves for an unknown origin.
      if (cleaned.startsWith("#") || cleaned.startsWith("//")) return BLOCKED
      return FeedLinkTarget("file", cleaned)
    }
  }
}
