package si.goat.mobile.core.push

import si.goat.mobile.features.richcontent.marks.InlineMarkScanner

/** Extract only a bounded, plain first line from a host-redacted alert preview. */
internal fun alertPreviewLine(input: String?): String? {
    if (input.isNullOrEmpty()) return null
    val head = input.take(512)
    val lines = InlineMarkScanner.strip(head).split('\n')
    var fenced = false
    lines.forEachIndexed { index, raw ->
        var line = raw.trim()
        if (line.startsWith("```") || line.startsWith("~~~")) {
            fenced = !fenced
        } else if (!fenced && !Regex("^([-*_])(\\s*\\1){2,}\\s*$").matches(line)) {
            val prefix = Regex("^(?:#+\\s*|>+\\s*|[-*+•]\\s+|\\[[ xX]\\]\\s+|\\d+[.)]\\s+)")
            while (true) {
                val next = line.replaceFirst(prefix, "")
                if (next == line) break
                line = next
            }
            line = line.replace(Regex("!?\\[([^]]*)]\\([^)]*\\)"), "$1")
                .replace(Regex("[*_~`\\[\\]]"), "")
                .replace(Regex("[\\s\\p{Cc}]+"), " ").trim()
            if (line.isNotEmpty()) {
                val points = line.codePoints().toArray()
                val more = index == lines.lastIndex && head.length < input.length
                if (points.size <= 160 && !more) return line
                return String(points, 0, minOf(points.size, 159)).trimEnd() + "…"
            }
        }
    }
    return null
}

/** The short statuses in RN phoneAlerts.ts. Private notification bodies use the generic app resources. */
private data class StatusCopy(val needsYou: String, val finished: String, val failed: String, val replied: String)

private val shortStatus = mapOf(
    "en" to StatusCopy("Needs you", "Finished", "Failed", "Replied"),
    "es" to StatusCopy("Te necesita", "Terminado", "Con error", "Respondió"),
    "zh" to StatusCopy("需要你处理", "已完成", "失败", "已回复"),
    "pt" to StatusCopy("Precisa de você", "Concluído", "Falhou", "Respondeu"),
    "fr" to StatusCopy("Vous attend", "Terminé", "Échec", "A répondu"),
    "de" to StatusCopy("Braucht dich", "Fertig", "Fehlgeschlagen", "Antwort"),
    "ja" to StatusCopy("対応が必要", "完了", "失敗", "返信"),
    "ko" to StatusCopy("확인 필요", "완료", "실패", "답장"),
    "ru" to StatusCopy("Нужны вы", "Готово", "Ошибка", "Ответ"),
)

internal fun alertHeading(language: String, kind: String, title: String?, legacy: String?): String {
    val text = shortStatus[language] ?: shortStatus.getValue("en")
    val status = when (kind) {
        "needs_you" -> text.needsYou
        "turn_failed" -> text.failed
        "bot_reply" -> text.replied
        else -> text.finished
    }
    val name = title.orEmpty().take(512).replace(Regex("[\\s\\p{Cc}]+"), " ").trim()
    if (name.isEmpty()) return status
    val points = name.codePoints().toArray()
    val short = if (points.size > 36) String(points, 0, 35).trimEnd() + "…" else name
    return when (legacy) {
        "question" -> "$short has a question"
        "approval" -> "$short needs approval"
        "sign_in" -> "$short needs you to sign in"
        "failed" -> "$short couldn’t finish"
        "finished" -> "$short finished"
        else -> "$short · $status"
    }
}
