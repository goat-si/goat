package si.goat.mobile.core.ffi

import si.goat.mobile.features.bots.BotPaletteColor
import si.goat.mobile.features.bots.RustDerivedBotFace

/**
 * Stands in for the bot faces and colors of the Rust library on a JVM without it. An app never contains it. CoreGoldenVectorsTest holds it
 * to the golden vectors of the core.
 */
internal object BotFaceStandIn {
    private val SHAPES = arrayOf(
        "round", "squircle", "bean", "pebble", "hex", "tri", "cloud", "flower",
        "drop", "diamond", "shield", "tall", "cat", "star", "clover", "ghost",
    )

    val palette = listOf(
        "Zinc" to "#18181B", "Slate" to "#5F6672", "Stone" to "#8C8279", "Clay" to "#B4644A", "Ember" to "#E9782F", "Wheat" to "#D6A23F",
        "Moss" to "#5C9A57", "Glacier" to "#3E9DA0", "Goat" to "#1B4ED8", "Dusk" to "#7259D6", "Heather" to "#BE5A97",
    ).map { (label, hex) -> BotPaletteColor(label.lowercase(), label, hex) }

    private val HEX = Regex("#(?:[0-9a-fA-F]{3}|[0-9a-fA-F]{6})")

    fun hexOf(raw: String?): String? {
        val saved = raw.orEmpty().trim { it.isWhitespace() || it == '\uFEFF' }
        palette.firstOrNull { it.id == saved.lowercase() }?.let { return it.hex }
        if (!HEX.matches(saved)) return null
        val digits = saved.drop(1).uppercase()
        return "#" + if (digits.length == 3) digits.map { "$it$it" }.joinToString("") else digits
    }

    fun derive(botId: String): RustDerivedBotFace {
        var hash: UInt = 2_166_136_261u
        for (i in botId.indices) {
            hash = (hash xor botId[i].code.toUInt()) * 16_777_619u
        }
        val shapeCount = SHAPES.size.toUInt()
        val colorCount = palette.size.toUInt()
        val shapeIndex = (hash % shapeCount).toInt()
        val paletteIndex = ((hash / shapeCount) % colorCount).toInt()
        val shape = SHAPES[shapeIndex]
        val (paletteId, _, accentHex) = palette[paletteIndex]
        val lum = relativeLuminanceHex(accentHex)
        val contrastBlack = (lum + 0.05) / 0.05
        val contrastWhite = 1.05 / (lum + 0.05)
        val fgHex = if (contrastBlack >= contrastWhite) "#000000" else "#FFFFFF"
        return RustDerivedBotFace(
            shape = shape,
            shapeIndex = shapeIndex,
            paletteId = paletteId,
            paletteIndex = paletteIndex,
            accentHex = accentHex,
            accentForegroundHex = fgHex,
            isGoat = false,
        )
    }

    private fun relativeLuminanceHex(hex: String): Double {
        val rgb = hex.removePrefix("#").toIntOrNull(16) ?: return 0.0
        fun lin(c: Int): Double {
            val s = c / 255.0
            return if (s <= 0.04045) s / 12.92 else Math.pow((s + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * lin((rgb ushr 16) and 0xFF) +
            0.7152 * lin((rgb ushr 8) and 0xFF) +
            0.0722 * lin(rgb and 0xFF)
    }
}
