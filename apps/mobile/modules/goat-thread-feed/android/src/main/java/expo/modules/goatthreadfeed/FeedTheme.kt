package expo.modules.goatthreadfeed

import android.graphics.Color

/** Colors one markdown surface draws with (assistant prose, user bubble, reasoning). */
data class MarkdownPalette(
  val body: Int,
  val strong: Int,
  val link: Int,
  val codeText: Int,
  val codeBackground: Int,
  val quoteBackground: Int,
  val quoteBorder: Int,
  val rule: Int,
) {
  companion object {
    fun assistant(t: FeedTheme): MarkdownPalette = t.assistantPalette
    fun user(t: FeedTheme): MarkdownPalette = t.userPalette
    fun muted(t: FeedTheme): MarkdownPalette = t.mutedPalette
  }
}

/** Colors and type sizes from the React Native theme payload (`src/theme.ts`). */
class FeedTheme(
  val dark: Boolean,
  private val colors: Map<String, Int>,
  val body: Pair<Float, Float>,
  val small: Pair<Float, Float>,
  val headings: List<Float>,
  val code: Pair<Float, Float>,
  val mathRenderingEnabled: Boolean = true,
) {
  private val fallbackColor: Int = if (dark) Color.WHITE else Color.BLACK

  private fun resolve(role: String): Int = colors[role] ?: fallbackColor

  val canvasColor: Int = resolve("canvas")
  val foregroundColor: Int = resolve("foreground")
  val foregroundSecondaryColor: Int = resolve("foregroundSecondary")
  val foregroundMutedColor: Int = resolve("foregroundMuted")
  val iconSubtleColor: Int = resolve("iconSubtle")
  val borderColor: Int = resolve("border")
  val borderSubtleColor: Int = resolve("borderSubtle")
  val separatorColor: Int = resolve("separator")
  val cardColor: Int = resolve("card")
  val userBubbleColor: Int = resolve("userBubble")
  val userBubbleForegroundColor: Int = resolve("userBubbleForeground")
  val userBubbleForegroundMutedColor: Int = resolve("userBubbleForegroundMuted")
  val mdBodyColor: Int = resolve("mdBody")
  val mdStrongColor: Int = resolve("mdStrong")
  val mdLinkColor: Int = resolve("mdLink")
  val mdBlockquoteBorderColor: Int = resolve("mdBlockquoteBorder")
  val mdBlockquoteBgColor: Int = resolve("mdBlockquoteBg")
  val mdCodeBgColor: Int = resolve("mdCodeBg")
  val mdCodeTextColor: Int = resolve("mdCodeText")
  val mdHrColor: Int = resolve("mdHr")
  val dangerColor: Int = resolve("danger")
  val warningColor: Int = resolve("warning")
  val attentionSurfaceColor: Int = resolve("attentionSurface")
  val statusRunningColor: Int = resolve("statusRunning")
  val statusDoneColor: Int = resolve("statusDone")
  val statusFailedColor: Int = resolve("statusFailed")

  val assistantPalette: MarkdownPalette = MarkdownPalette(
    body = mdBodyColor,
    strong = mdStrongColor,
    link = mdLinkColor,
    codeText = mdCodeTextColor,
    codeBackground = mdCodeBgColor,
    quoteBackground = mdBlockquoteBgColor,
    quoteBorder = mdBlockquoteBorderColor,
    rule = mdHrColor,
  )

  val userPalette: MarkdownPalette = assistantPalette.copy(
    body = userBubbleForegroundColor,
    strong = userBubbleForegroundColor,
    codeText = userBubbleForegroundMutedColor,
  )

  val mutedPalette: MarkdownPalette = assistantPalette.copy(
    body = foregroundMutedColor,
    strong = foregroundSecondaryColor,
  )

  fun color(role: String): Int = when (role) {
    "canvas" -> canvasColor
    "foreground" -> foregroundColor
    "foregroundSecondary" -> foregroundSecondaryColor
    "foregroundMuted" -> foregroundMutedColor
    "iconSubtle" -> iconSubtleColor
    "border" -> borderColor
    "borderSubtle" -> borderSubtleColor
    "separator" -> separatorColor
    "card" -> cardColor
    "userBubble" -> userBubbleColor
    "userBubbleForeground" -> userBubbleForegroundColor
    "userBubbleForegroundMuted" -> userBubbleForegroundMutedColor
    "mdBody" -> mdBodyColor
    "mdStrong" -> mdStrongColor
    "mdLink" -> mdLinkColor
    "mdBlockquoteBorder" -> mdBlockquoteBorderColor
    "mdBlockquoteBg" -> mdBlockquoteBgColor
    "mdCodeBg" -> mdCodeBgColor
    "mdCodeText" -> mdCodeTextColor
    "mdHr" -> mdHrColor
    "danger" -> dangerColor
    "warning" -> warningColor
    "attentionSurface" -> attentionSurfaceColor
    "statusRunning" -> statusRunningColor
    "statusDone" -> statusDoneColor
    "statusFailed" -> statusFailedColor
    else -> colors[role] ?: fallbackColor
  }

  fun statusColor(status: String?): Int = when (status) {
    "running" -> statusRunningColor
    "done" -> statusDoneColor
    "failed" -> statusFailedColor
    else -> warningColor
  }

  companion object {
    val REQUIRED_ROLES = listOf(
      "canvas", "foreground", "foregroundSecondary", "foregroundMuted", "iconSubtle", "border", "borderSubtle",
      "separator", "card", "userBubble", "userBubbleForeground", "userBubbleForegroundMuted", "mdBody", "mdStrong",
      "mdLink", "mdBlockquoteBorder", "mdBlockquoteBg", "mdCodeBg", "mdCodeText", "mdHr", "danger", "warning",
      "attentionSurface", "statusRunning", "statusDone", "statusFailed",
    )

    val FALLBACK = FeedTheme(true, emptyMap(), 16f to 23f, 14f to 19f, listOf(21f, 19f, 17f, 15f, 15f, 15f), 13f to 19f)

    /** sRGB hex or rgb()/rgba(), the same as the TS `parseFeedColor`; anything else is refused. */
    fun parseColor(value: String): Int? {
      val trimmed = value.trim()
      if (trimmed.startsWith("#")) {
        val hex = trimmed.substring(1)
        if (hex.length != 6 && hex.length != 8) return null
        val raw = hex.toLongOrNull(16) ?: return null
        val rgba = if (hex.length == 6) (raw shl 8) or 0xFF else raw
        return Color.argb((rgba and 0xFF).toInt(), ((rgba shr 24) and 0xFF).toInt(), ((rgba shr 16) and 0xFF).toInt(), ((rgba shr 8) and 0xFF).toInt())
      }
      val lower = trimmed.lowercase()
      if (!lower.startsWith("rgb") || !lower.endsWith(")")) return null
      val open = lower.indexOf('(')
      if (open == -1) return null
      val parts = lower.substring(open + 1, lower.length - 1).split(',').map { it.trim() }
      if (parts.size != 3 && parts.size != 4) return null
      val channels = parts.take(3).map { it.toIntOrNull() ?: return null }
      if (channels.any { it !in 0..255 }) return null
      val alpha = if (parts.size == 4) parts[3].toDoubleOrNull() ?: return null else 1.0
      if (alpha < 0 || alpha > 1) return null
      return Color.argb((alpha * 255).toInt(), channels[0], channels[1], channels[2])
    }

    /** Null when any color or size is missing or malformed: the view keeps its previous theme. */
    fun decode(json: String): FeedTheme? {
      val root = JsonValue.parse(json) ?: return null
      val rawColors = root["colors"]?.obj ?: return null
      val typography = root["typography"] ?: return null
      val colors = HashMap<String, Int>(maxOf(4, (rawColors.size * 4) / 3 + 1))
      for ((role, value) in rawColors) colors[role] = parseColor(value.string ?: return null) ?: return null
      if (REQUIRED_ROLES.any { it !in colors }) return null
      fun style(key: String): Pair<Float, Float>? {
        val size = typography[key]?.get("fontSize")?.number ?: return null
        val line = typography[key]?.get("lineHeight")?.number ?: return null
        return if (size > 0 && line > 0) size.toFloat() to line.toFloat() else null
      }
      val headings = typography["headings"]?.array?.mapNotNull { it.number?.toFloat() } ?: return null
      if (headings.size != 6) return null
      return FeedTheme(root["scheme"]?.string == "dark", colors, style("body") ?: return null, style("small") ?: return null,
        headings, style("code") ?: return null, root["mathRenderingEnabled"]?.bool != false)
    }
  }
}
