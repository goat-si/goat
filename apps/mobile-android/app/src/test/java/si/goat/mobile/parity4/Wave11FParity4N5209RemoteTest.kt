package si.goat.mobile.parity4

import java.io.File
import javax.xml.parsers.DocumentBuilderFactory
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * N5-209 (Wave 11F string resources, RN translations) for remotebrowser and devicepreview:
 * (a) Source scan across all Kotlin files in features/remotebrowser and features/devicepreview
 *     catching hardcoded user-visible English copy in composables, models, and view models.
 * (b) Resource parity check verifying every resource in values/strings_w11f_remote.xml exists
 *     with a non-empty translation in all eight RN locale directories.
 */
class Wave11FParity4N5209RemoteTest {

    private data class AllowedLiteral(val value: String, val reason: String)

    /**
     * Explicit allowlist for non-UI protocol tokens, formatting constants, keys, RPC audit reasons,
     * and RN untranslated platform product names. Every user-visible UI string must live in
     * strings_w11f_remote.xml instead.
     */
    private val allowedNonUiLiterals: Map<String, String> = listOf(
        // Empty / formatting / separator tokens
        AllowedLiteral("", "Empty draft / clear string"),
        AllowedLiteral("browser", "Computer use target on the wire"),
        AllowedLiteral("phone", "Computer use target on the wire"),
        AllowedLiteral("desktop", "Computer use target on the wire"),
        AllowedLiteral("finished", "Reason of a run that ended by itself, shown as b26_live_finished"),
        AllowedLiteral("remote-browser-dock", "Test tag"),
        AllowedLiteral(" · ", "Metadata bullet separator matching RN threadDevicePreviews.ts:99"),
        AllowedLiteral(":", "URL scheme separator"),
        AllowedLiteral("://", "URL scheme authority separator"),
        AllowedLiteral("/", "URL path root"),
        AllowedLiteral("[", "IPv6 host bracket"),
        AllowedLiteral("]", "IPv6 host bracket"),
        AllowedLiteral("%.4f", "Fixed-precision decimal format for normalized coordinates"),
        // JSON escaping in DevicePreviewKey.toRouteKey (RN JSON.stringify tuple; raw source escape tokens)
        AllowedLiteral("""\\\"""", "JSON string quote escape"),
        AllowedLiteral("""\\\\""", "JSON string backslash escape"),
        AllowedLiteral("""\\b""", "JSON string backspace escape"),
        AllowedLiteral("""\\f""", "JSON string form-feed escape"),
        AllowedLiteral("""\\n""", "JSON string newline escape"),
        AllowedLiteral("""\\r""", "JSON string carriage-return escape"),
        AllowedLiteral("""\\t""", "JSON string tab escape"),
        AllowedLiteral("""\\u%04x""", "JSON control-char unicode escape"),
        // ViewModel / route / wire key templates
        AllowedLiteral(
            "device-preview:\$threadId:\${normalizedInitialKey.orEmpty()}",
            "Compose ViewModelStore key",
        ),
        AllowedLiteral(
            "remote-browser:\$threadId:\${surface.name}:\${initialTabId.orEmpty()}",
            "Compose ViewModelStore key",
        ),
        AllowedLiteral(
            "[\${encodeJsonString(hostId)},\${encodeJsonString(deviceId)}]",
            "JSON tuple route key matching RN threadDevicePreviews.ts:93",
        ),
        AllowedLiteral("\$browserLabel \${index + 1}", "Localized Browser label + 1-based tab number (RN BrowserPreviewRouteScreen.tsx:570)"),
        AllowedLiteral("/\$path", "Normalized URL path"),
        AllowedLiteral("[\$host]", "IPv6 bracketed host"),
        AllowedLiteral("http://", "Loopback URL scheme prefix"),
        AllowedLiteral("https://", "Default web URL scheme prefix"),
        AllowedLiteral("http://\$trimmed", "Loopback URL normalization"),
        // Protocol MIME / activity / controller / cursor / unavailable reason wire tokens
        AllowedLiteral("image/jpeg", "Default frame MIME type"),
        AllowedLiteral("running", "Host activity status wire token"),
        AllowedLiteral("waiting", "Host activity status wire token"),
        AllowedLiteral("goat2-remote:", "Remote machine thread id prefix"),
        AllowedLiteral("you", "Live view controller wire token"),
        AllowedLiteral("agent", "Live view controller wire token"),
        AllowedLiteral("anotherViewer", "Live view controller wire token"),
        AllowedLiteral("another-viewer", "Live view controller wire token"),
        AllowedLiteral("hidden", "Agent cursor phase wire token"),
        AllowedLiteral("yielded", "Agent cursor phase wire token"),
        AllowedLiteral("private", "Live view unavailable reason wire token"),
        AllowedLiteral("paused", "Live view unavailable reason wire token"),
        AllowedLiteral("person_in_control", "Live view unavailable reason wire token"),
        AllowedLiteral("stopped", "Live view unavailable reason wire token"),
        AllowedLiteral("windowGone", "Live view unavailable reason wire token"),
        AllowedLiteral("windowUnknown", "Live view unavailable reason wire token"),
        AllowedLiteral("screenRecordingNotGranted", "Live view unavailable reason wire token"),
        AllowedLiteral("appNotApproved", "Live view unavailable reason wire token"),
        AllowedLiteral("host_unsupported", "Live view unavailable reason wire token"),
        AllowedLiteral("unsupported", "Live view unavailable reason wire token"),
        AllowedLiteral("remote_unsupported", "Live view unavailable reason wire token"),
        AllowedLiteral("permission_denied", "Live view unavailable reason wire token"),
        AllowedLiteral("not_authorized", "Live view unavailable reason wire token"),
        AllowedLiteral("live_access_off", "Live view unavailable reason wire token"),
        AllowedLiteral("live_access_view_only", "Live view unavailable reason wire token"),
        AllowedLiteral("live_access_revoked", "Live view unavailable reason wire token"),
        AllowedLiteral("live_access_", "Live view unavailable reason prefix"),
        AllowedLiteral("disconnected", "Live view transport disconnect reason/code wire token"),
        AllowedLiteral("device_preview_stream_frame", "Compose test tag"),
        AllowedLiteral("device_preview_floating_bar_expanded", "Compose test tag"),
        AllowedLiteral("device_preview_floating_bar_collapsed", "Compose test tag"),
        AllowedLiteral("remote-browser-collapse", "Compose test tag"),
        AllowedLiteral("remote-browser-header-close-tab", "Compose test tag"),
        AllowedLiteral("remote-browser-header-tabs", "Compose test tag"),
        AllowedLiteral("remote-browser-header-pc-tab-banner", "Compose test tag"),
        AllowedLiteral("remote-browser-release-control", "Compose test tag"),
        AllowedLiteral("remote-browser-view-url-pill", "Compose test tag"),
        AllowedLiteral("remote-browser-view-open-external", "Compose test tag"),
        AllowedLiteral("remote-browser-pc-tab-notice", "Compose test tag"),
        AllowedLiteral("remote-browser-take-control", "Compose test tag"),
        AllowedLiteral("remote-browser-dock-close-tab", "Compose test tag"),
        AllowedLiteral("remote-browser-dock-tabs", "Compose test tag"),
        AllowedLiteral("remote-browser-reset-zoom", "Compose test tag"),
        AllowedLiteral("remote-browser-tabs-sheet", "Compose test tag"),
        AllowedLiteral("remote-browser-sheet-new-tab", "Compose test tag"),
        AllowedLiteral("remote-browser-sheet-close-all", "Compose test tag"),
        AllowedLiteral("remote-browser-sheet-close-\${tab.tabId}", "Compose test tag"),
        AllowedLiteral("\$host:\${uri.port}", "Host and non-default port technical format"),
        AllowedLiteral("\${(scale * 100f).roundToInt()}%", "Numeric zoom percentage label"),
        AllowedLiteral("\${initialControl.threadId}:\${initialControl.surface.name}", "Session map key"),
        // URL scheme and loopback host constants
        AllowedLiteral("http", "Allowed web URL scheme"),
        AllowedLiteral("https", "Allowed web URL scheme"),
        AllowedLiteral("about:", "Blocked non-web URL scheme"),
        AllowedLiteral("blob:", "Blocked non-web URL scheme"),
        AllowedLiteral("chrome:", "Blocked non-web URL scheme"),
        AllowedLiteral("data:", "Blocked non-web URL scheme"),
        AllowedLiteral("file:", "Blocked non-web URL scheme"),
        AllowedLiteral("ftp:", "Blocked non-web URL scheme"),
        AllowedLiteral("javascript:", "Blocked non-web URL scheme"),
        AllowedLiteral("mailto:", "Blocked non-web URL scheme"),
        AllowedLiteral("sms:", "Blocked non-web URL scheme"),
        AllowedLiteral("ssh:", "Blocked non-web URL scheme"),
        AllowedLiteral("tel:", "Blocked non-web URL scheme"),
        AllowedLiteral("view-source:", "Blocked non-web URL scheme"),
        AllowedLiteral("ws:", "Blocked non-web URL scheme"),
        AllowedLiteral("wss:", "Blocked non-web URL scheme"),
        AllowedLiteral("localhost", "Loopback host check"),
        AllowedLiteral("127.0.0.1", "Loopback host check"),
        AllowedLiteral("0.0.0.0", "Loopback host check"),
        AllowedLiteral("::1", "Loopback host check"),
        AllowedLiteral(".localhost", "Loopback host suffix check"),
        // Host RPC audit reasons (not user-visible UI; RN BrowserPreviewRouteScreen.tsx:444-446 & MobileAutomationStrip)
        AllowedLiteral("Emergency stop requested from mobile", "Host RPC audit reason sent to goat2.stopComputerUse"),
        AllowedLiteral("Emergency stop requested from mobile live view", "Host RPC audit reason matching RN BrowserPreviewRouteScreen.tsx:445"),
        AllowedLiteral("Browser control stop requested from mobile live view", "Host RPC audit reason matching RN BrowserPreviewRouteScreen.tsx:446"),
        // Internal exception default message (never shown in UI; caught by isRemoteBrowserSessionClosedError)
        AllowedLiteral("Session disconnected.", "Internal RemoteBrowserSessionClosedException default message"),
    ).associate { it.value to it.reason }

    /** Key names, JSON fields and host error codes only. Its UI slots are still checked. */
    private val wireCodecFiles = setOf("DevicePreviewLiveInput.kt", "RemoteBrowserKey.kt")

    private val uiSlotPatterns = listOf(
        Regex("""\bText\s*\([^)]*""""),
        Regex("""\bcontentDescription\s*=\s*""""),
        Regex("""\bstateDescription\s*=\s*""""),
        Regex("""\bonClickLabel\s*=\s*""""),
        Regex("""\bplaceholder\s*=\s*""""),
        Regex("""\baccessibilityLabel\s*=\s*""""),
        Regex("""\blabel\s*=\s*""""),
        Regex("""\btitle\s*=\s*""""),
        Regex("""\bcloseLabel\s*=\s*""""),
        Regex("""\bDevicePreviewBarButton\s*\([^)]*""""),
        Regex("""\bDeviceMenuItem\s*\([^)]*""""),
        Regex("""\bFloatingHeaderIconButton\s*\([^)]*""""),
        Regex("""\bHistoryButton\s*\([^)]*""""),
        Regex("""\bDockSecondaryCapsuleButton\s*\([^)]*""""),
        Regex("""\bIcon\s*\([^)]*""""),
        Regex("""(?<!\.)\bImage\s*\([^)]*""""),
    )

    private val inventedStrings = listOf(
        "Close desktop",
        "Remote browser frame",
        "Opening address",
    )

    private val requiredLocales = listOf(
        "values-de",
        "values-es",
        "values-fr",
        "values-ja",
        "values-ko",
        "values-pt-rBR",
        "values-ru",
        "values-zh",
    )

    @Test
    fun n5_209_noHardcodedUiStringLiteralsInRemoteBrowserAndDevicePreview() {
        val sourceRoot = androidSourceRoot()
        val files = listOf("features/liveview/remotebrowser", "features/liveview/devicepreview").flatMap { dir ->
            File(sourceRoot, dir).listFiles { f -> f.isFile && f.extension == "kt" }?.toList().orEmpty()
        }.sortedBy { it.path }

        assertTrue("Expected Kotlin files in remotebrowser and devicepreview", files.size >= 11)

        val violations = mutableListOf<String>()
        for (file in files) {
            val relPath = file.relativeTo(sourceRoot).path
            val cleaned = stripCommentsAndRawRegexes(file.readText())
            cleaned.lines().forEachIndexed { idx, line ->
                val lineNo = idx + 1
                // 1. Flag any UI slot directly receiving a string literal.
                for (pattern in uiSlotPatterns) {
                    if (pattern.containsMatchIn(line)) {
                        violations += "$relPath:$lineNo UI slot uses string literal: ${line.trim()}"
                        break
                    }
                }
                // 2. Flag every double-quoted literal not in the explicit non-UI allowlist.
                if (file.name in wireCodecFiles) return@forEachIndexed
                for (literal in extractDoubleQuotedLiterals(line)) {
                    if (literal in inventedStrings) {
                        violations += "$relPath:$lineNo invented string must be removed/replaced: \"$literal\""
                    } else if (literal !in allowedNonUiLiterals) {
                        violations += "$relPath:$lineNo unlocalized string literal: \"$literal\""
                    }
                }
            }
        }

        assertTrue(
            "Found hardcoded/unlocalized UI strings (${violations.size}):\n" + violations.joinToString("\n"),
            violations.isEmpty(),
        )
    }

    @Test
    fun n5_209_remoteStringResourcesExistInAllEightLocales() {
        val resRoot = androidResRoot()
        val baseFile = File(resRoot, "values/strings_w11f_remote.xml")
        assertTrue("Missing base resource file: ${baseFile.path}", baseFile.isFile)

        val baseStrings = parseStringResources(baseFile)
        assertTrue("Base strings_w11f_remote.xml must not be empty", baseStrings.isNotEmpty())

        val badPrefixes = baseStrings.keys.filter { !it.startsWith("w11f_remote_") && !it.startsWith("w11f_device_") }
        assertTrue("Resource names must use w11f_remote_ or w11f_device_ prefix: $badPrefixes", badPrefixes.isEmpty())

        val missingByLocale = mutableListOf<String>()
        for (localeDir in requiredLocales) {
            val localeFile = File(resRoot, "$localeDir/strings_w11f_remote.xml")
            if (!localeFile.isFile) {
                missingByLocale += "$localeDir: missing strings_w11f_remote.xml"
                continue
            }
            val localeStrings = parseStringResources(localeFile)
            for (name in baseStrings.keys) {
                val value = localeStrings[name]
                if (value.isNullOrBlank()) {
                    missingByLocale += "$localeDir: missing or blank '$name'"
                }
            }
        }

        assertTrue(
            "Locale resource parity failures:\n" + missingByLocale.joinToString("\n"),
            missingByLocale.isEmpty(),
        )
    }

    private fun stripCommentsAndRawRegexes(source: String): String {
        val out = StringBuilder(source.length)
        var i = 0
        while (i < source.length) {
            when {
                source.startsWith("/*", i) -> {
                    val end = source.indexOf("*/", i + 2).let { if (it < 0) source.length else it + 2 }
                    for (k in i until end) if (source[k] == '\n') out.append('\n')
                    i = end
                }
                source.startsWith("//", i) -> {
                    val end = source.indexOf('\n', i + 2).let { if (it < 0) source.length else it }
                    i = end
                }
                source.startsWith("\"\"\"", i) -> {
                    val end = source.indexOf("\"\"\"", i + 3).let { if (it < 0) source.length else it + 3 }
                    for (k in i until end) if (source[k] == '\n') out.append('\n')
                    i = end
                }
                source[i] == '"' -> {
                    // Preserve double-quoted strings intact so // or /* inside strings (e.g. "http://") are not stripped.
                    out.append('"')
                    i++
                    while (i < source.length) {
                        val ch = source[i]
                        out.append(ch)
                        i++
                        if (ch == '\\' && i < source.length) {
                            out.append(source[i])
                            i++
                        } else if (ch == '"') {
                            break
                        }
                    }
                }
                source[i] == '\'' -> {
                    // Preserve character literals (e.g. '"') so they are not misread as string starts.
                    out.append('\'')
                    i++
                    if (i < source.length && source[i] == '\\') {
                        out.append(source[i])
                        i++
                    }
                    if (i < source.length) {
                        out.append(source[i])
                        i++
                    }
                    if (i < source.length && source[i] == '\'') {
                        out.append('\'')
                        i++
                    }
                }
                else -> {
                    out.append(source[i])
                    i++
                }
            }
        }
        return out.toString()
    }

    private fun extractDoubleQuotedLiterals(line: String): List<String> {
        val results = mutableListOf<String>()
        var i = 0
        while (i < line.length) {
            if (line[i] == '\'') {
                // Skip char literal
                i++
                if (i < line.length && line[i] == '\\') i++
                i += 2
                continue
            }
            if (line[i] == '"') {
                val sb = StringBuilder()
                i++
                while (i < line.length) {
                    val ch = line[i]
                    if (ch == '\\' && i + 1 < line.length) {
                        sb.append(ch).append(line[i + 1])
                        i += 2
                    } else if (ch == '"') {
                        i++
                        break
                    } else {
                        sb.append(ch)
                        i++
                    }
                }
                results += sb.toString()
            } else {
                i++
            }
        }
        return results
    }

    private fun parseStringResources(xmlFile: File): Map<String, String> {
        val doc = DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(xmlFile)
        val nodes = doc.getElementsByTagName("string")
        val map = LinkedHashMap<String, String>()
        for (i in 0 until nodes.length) {
            val node = nodes.item(i)
            val name = node.attributes?.getNamedItem("name")?.nodeValue ?: continue
            map[name] = node.textContent.orEmpty()
        }
        return map
    }

    private fun androidSourceRoot(): File {
        val candidates = listOf(
            File("src/main/java/si/goat/mobile"),
            File("app/src/main/java/si/goat/mobile"),
            File("apps/mobile-android/app/src/main/java/si/goat/mobile"),
        )
        return candidates.firstOrNull { it.isDirectory }
            ?: error("Android Kotlin sources not found from ${File(".").absolutePath}")
    }

    private fun androidResRoot(): File {
        val candidates = listOf(
            File("src/main/res"),
            File("app/src/main/res"),
            File("apps/mobile-android/app/src/main/res"),
        )
        return candidates.firstOrNull { it.isDirectory }
            ?: error("Android res directory not found from ${File(".").absolutePath}")
    }
}
