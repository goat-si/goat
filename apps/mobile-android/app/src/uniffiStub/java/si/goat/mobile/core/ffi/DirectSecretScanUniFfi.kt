package si.goat.mobile.core.ffi

import si.goat.mobile.features.secrets.DetectedSecret

/** Without the Rust library no key is known and no name is accepted. Release builds refuse this source set. */
internal object DirectSecretScanUniFfi {
    fun scan(text: String): List<DetectedSecret> = emptyList()
    fun isValidName(name: String, value: String?): Boolean = false
    fun references(text: String): List<Pair<IntRange, String>> = emptyList()
}
