package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiSecretReferenceKind
import expo.modules.goatpenrs.core.isValidComposerSecretName
import expo.modules.goatpenrs.core.readSecretReferences
import expo.modules.goatpenrs.core.scanComposerSecrets
import si.goat.mobile.features.secrets.ComposerSecretScanner
import si.goat.mobile.features.secrets.DetectedSecret

/** domains_parity_ffi/secret_scan.rs through the generated bindings. Without the library a text counts as a key, so none gets out. */
internal object DirectSecretScanUniFfi {
    fun scan(text: String): List<DetectedSecret> = try {
        scanComposerSecrets(whole(text), false).map {
            val start = it.utf16Start.toInt()
            val end = it.utf16End.toInt()
            DetectedSecret(start, end, text.substring(start, end), it.suggestedName, it.ruleId)
        }
    } catch (_: LinkageError) {
        listOf(DetectedSecret(0, text.length, text, "SECRET_TOKEN", ComposerSecretScanner.SCAN_FAILED))
    }

    fun isValidName(name: String, value: String?): Boolean = try {
        isValidComposerSecretName(whole(name), value?.let(::whole))
    } catch (_: LinkageError) {
        false
    }

    /** The references a message carries, without the `vault:NAME` that a person types on the web. */
    fun references(text: String): List<Pair<IntRange, String>> = try {
        readSecretReferences(whole(text)).filter { it.kind != FfiSecretReferenceKind.VAULT }
            .map { it.utf16Start.toInt() until it.utf16End.toInt() to it.name }
    } catch (_: LinkageError) {
        emptyList()
    }

    /** The bindings refuse half an emoji. A question mark takes its place, so the offsets stay. */
    private fun whole(text: String) = String(text.toByteArray())
}
