package ai.trygoat.bridge.files

/** A name that another app or the computer gave, as a plain file name without any path. */
object SharedFileName {
    private const val MAX_BYTES = 180
    private const val FALLBACK = "file"

    fun clean(raw: String?): String {
        val last = raw.orEmpty().substringAfterLast('/').substringAfterLast('\\')
        val plain = last.filterNot { it.isISOControl() || it in FORBIDDEN || it.category == CharCategory.FORMAT }.trim().trimStart('.')
        if (plain.isEmpty()) return FALLBACK
        val extension = plain.substringAfterLast('.', "").takeIf { it.length in 1..12 }?.let { ".$it" }.orEmpty()
        var stem = plain.removeSuffix(extension)
        while ((stem + extension).toByteArray().size > MAX_BYTES) stem = stem.dropLast(if (stem.last().isLowSurrogate()) 2 else 1)
        return (stem + extension).ifEmpty { FALLBACK }
    }

    private const val FORBIDDEN = ":*?\"<>|"
}
