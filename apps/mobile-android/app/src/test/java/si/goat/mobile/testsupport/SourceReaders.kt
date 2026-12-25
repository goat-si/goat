package si.goat.mobile.testsupport

import java.io.File
import org.junit.Assert.assertTrue

internal fun tabsSource(relativeUnderMobile: String): String {
    val relative = "src/main/java/si/goat/mobile/$relativeUnderMobile"
    val file = listOf(File(relative), File("app/$relative"), File("apps/mobile-android/app/$relative"))
        .firstOrNull { it.isFile } ?: error("missing $relative")
    return file.readText()
}

internal fun threadDetailSource(name: String): String {
    val relative = "src/main/java/si/goat/mobile/features/threads/detail/$name"
    val file = listOf(File(relative), File("app/$relative"), File("apps/mobile-android/app/$relative"))
        .firstOrNull { it.isFile } ?: error("missing $relative")
    return file.readText()
}

internal fun functionBody(text: String, signature: String): String {
    val start = text.indexOf(signature)
    assertTrue("missing $signature", start >= 0)
    val next = Regex("""\n(@Composable|internal |private |@OptIn)""").find(text, start + signature.length)
    return text.substring(start, next?.range?.first ?: text.length)
}

internal fun mainSource(relativeUnderMobile: String): String {
    val relative = "src/main/java/si/goat/mobile/$relativeUnderMobile"
    val file = listOf(
        File(relative),
        File("app/$relative"),
        File("apps/mobile-android/app/$relative"),
    ).firstOrNull { it.isFile } ?: error("Missing source file: $relative")
    return file.readText()
}
