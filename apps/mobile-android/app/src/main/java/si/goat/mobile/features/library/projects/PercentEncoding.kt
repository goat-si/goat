package si.goat.mobile.features.library.projects

internal object PercentEncoding {
    fun decode(raw: String): String {
        val bytes = ArrayList<Byte>(raw.length)
        var index = 0
        while (index < raw.length) {
            val ch = raw[index]
            if (ch == '%') {
                if (index + 2 >= raw.length) throw IllegalArgumentException("bad percent encoding")
                val value = raw.substring(index + 1, index + 3).toIntOrNull(16)
                    ?: throw IllegalArgumentException("bad percent encoding")
                bytes.add(value.toByte())
                index += 3
            } else {
                for (byte in ch.toString().toByteArray(Charsets.UTF_8)) bytes.add(byte)
                index += 1
            }
        }
        return bytes.toByteArray().toString(Charsets.UTF_8)
    }
}
