package si.goat.mobile

import java.io.File
import java.util.Locale
import javax.xml.XMLConstants
import javax.xml.parsers.DocumentBuilderFactory
import org.w3c.dom.Element

/**
 * Pure-JVM Android string resource resolver for lane A8 unit tests (pass-7 N8-307).
 * Reads `values/strings_a8_{git,notes,media,composer}.xml` so JVM tests assert the exact RN English
 * rendered from `R.string.a8_*` resources without Robolectric.
 */
object A8TestStringResolver {
    private val stringsById: Map<Int, String> by lazy { loadStringsById() }

    fun getString(id: Int, vararg args: Any): String {
        val raw = stringsById[id]
            ?: error("Unknown A8 string resource id $id (not in values/strings_a8_*.xml)")
        return if (args.isEmpty()) raw else String.format(Locale.US, raw, *args)
    }

    private fun loadStringsById(): Map<Int, String> {
        val resDir = listOf(
            File("src/main/res/values"),
            File("app/src/main/res/values"),
            File("apps/mobile-android/app/src/main/res/values"),
        ).firstOrNull { it.isDirectory }
            ?: error("Could not locate res/values from ${File(".").absolutePath}")

        val byName = HashMap<String, String>()
        val factory = DocumentBuilderFactory.newInstance().apply {
            setFeature(XMLConstants.FEATURE_SECURE_PROCESSING, true)
            setFeature("http://apache.org/xml/features/disallow-doctype-decl", true)
            isExpandEntityReferences = false
        }
        val builder = factory.newDocumentBuilder()
        for (fileName in listOf("strings_a8_git.xml", "strings_a8_notes.xml", "strings_a8_media.xml", "strings_a8_composer.xml")) {
            val file = File(resDir, fileName)
            if (!file.isFile) continue
            val nodes = builder.parse(file).documentElement.getElementsByTagName("string")
            for (i in 0 until nodes.length) {
                val el = nodes.item(i) as Element
                byName[el.getAttribute("name")] = unescapeAndroidXml(el.textContent)
            }
        }

        val out = HashMap<Int, String>(byName.size)
        for (field in R.string::class.java.fields) {
            val value = byName[field.name] ?: continue
            out[field.getInt(null)] = value
        }
        return out
    }

    private fun unescapeAndroidXml(raw: String): String {
        val sb = StringBuilder(raw.length)
        var i = 0
        while (i < raw.length) {
            val ch = raw[i]
            if (ch == '\\' && i + 1 < raw.length) {
                when (val next = raw[i + 1]) {
                    'n' -> sb.append('\n')
                    't' -> sb.append('\t')
                    '\'', '"', '\\', '@', '?' -> sb.append(next)
                    else -> sb.append(next)
                }
                i += 2
            } else {
                sb.append(ch)
                i += 1
            }
        }
        return sb.toString()
    }
}
