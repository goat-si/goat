package si.goat.mobile.core.i18n

import java.text.Normalizer

/**
 * The Korean interface has one word for one thing: 기기 for a computer, 모바일 기기 for a phone or simulator, 새 대화 for a
 * chat a person starts. A person who learned the former words still finds every page with them. The web app has the same
 * table in `apps/web/src/palette/formerKoreanWords.ts`.
 */
object FormerKoreanWords {
    private val TABLE = listOf(
        Regex("새 ?(?:스레드|채팅)") to "새 대화",
        Regex("스레드|채팅") to "대화",
        Regex("머신") to "기기",
        Regex("디바이스") to "모바일 기기",
    )

    /** The query in today's words, or null when it holds none of the former ones. */
    fun inCurrentWords(query: String): String? {
        val typed = Normalizer.normalize(query, Normalizer.Form.NFC)
        val current = TABLE.fold(typed) { text, (former, word) -> former.replace(text, word) }
        return current.takeIf { it != typed }
    }
}
