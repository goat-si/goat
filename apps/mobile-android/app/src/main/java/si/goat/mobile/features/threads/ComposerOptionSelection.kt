package si.goat.mobile.features.threads

import java.util.Locale

/**
 * Typed provider option value matching Rust `ProviderOptionSelectionValue`
 * (`crates/goat2-contracts/src/model.rs:11-16`).
 */
sealed interface ComposerOptionValue {
    data class Text(val value: String) : ComposerOptionValue
    data class Flag(val value: Boolean) : ComposerOptionValue

    fun toWireValue(): Any = when (this) {
        is Text -> value
        is Flag -> value
    }

    companion object {
        fun fromJsonValue(raw: Any?): ComposerOptionValue? = when (raw) {
            is Boolean -> Flag(raw)
            is String -> raw.trim().takeIf { it.isNotEmpty() }?.let(::Text)
            else -> null
        }
    }
}

/**
 * Canonical Rust `RuntimeMode` (`crates/goat2-contracts/src/model.rs:40-46`) with EN/KO UI labels
 * matching RN `thread-settings-options.ts:8-27` and iOS `ComposerRuntimeMode`.
 */
enum class ComposerRuntimeMode(
    val wireValue: String,
    val englishLabel: String,
    val koreanLabel: String,
    val englishDetail: String,
    val koreanDetail: String,
) {
    FULL_ACCESS(
        wireValue = "full-access",
        englishLabel = "Full access",
        koreanLabel = "전체 권한",
        englishDetail = "Allow commands and edits without prompts.",
        koreanDetail = "확인 없이 명령과 파일 편집을 허용합니다.",
    ),
    AUTO(
        wireValue = "auto",
        englishLabel = "Auto",
        koreanLabel = "자동",
        englishDetail = "Supported providers approve routine actions; others still ask.",
        koreanDetail = "지원 공급자는 일반 작업을 자동 승인하고 나머지는 확인합니다.",
    ),
    AUTO_ACCEPT_EDITS(
        wireValue = "auto-accept-edits",
        englishLabel = "Auto-accept edits",
        koreanLabel = "편집 자동 승인",
        englishDetail = "Auto-approve edits, ask before other actions.",
        koreanDetail = "파일 편집은 자동 승인하고 다른 작업은 먼저 확인합니다.",
    ),
    APPROVAL_REQUIRED(
        wireValue = "approval-required",
        englishLabel = "Supervised",
        koreanLabel = "감독 모드",
        englishDetail = "Ask before commands and file changes.",
        koreanDetail = "명령 실행 및 파일 변경 전에 먼저 확인합니다.",
    );

    fun label(isKorean: Boolean = isKoreanLocale()): String = if (isKorean) koreanLabel else englishLabel

    fun detail(isKorean: Boolean = isKoreanLocale()): String = if (isKorean) koreanDetail else englishDetail

    companion object {
        val DEFAULT: ComposerRuntimeMode = FULL_ACCESS

        /** Canonical picker order matching iOS: Supervised, Auto-accept edits, Auto, Full access. */
        val PICKER_ORDER: List<ComposerRuntimeMode> = listOf(
            APPROVAL_REQUIRED,
            AUTO_ACCEPT_EDITS,
            AUTO,
            FULL_ACCESS,
        )

        fun isKoreanLocale(locale: Locale = Locale.getDefault()): Boolean =
            locale.language.equals("ko", ignoreCase = true)

        /**
         * Parses a wire value, EN/KO display label, or known legacy alias into a canonical
         * [ComposerRuntimeMode]. Explicitly returns `null` for invalid modes such as `"Read only"`.
         */
        fun fromRaw(raw: String?): ComposerRuntimeMode? {
            val trimmed = raw?.trim().orEmpty()
            if (trimmed.isEmpty()) return null
            val lower = trimmed.lowercase(Locale.US)
            return when (lower) {
                "full-access", "full_access", "full access", "full", "전체 권한" -> FULL_ACCESS
                "auto", "자동" -> AUTO
                "auto-accept-edits", "auto_accept_edits", "auto-accept edits", "auto accept edits", "edits", "편집 자동 승인" ->
                    AUTO_ACCEPT_EDITS
                "approval-required", "approval_required", "approval required", "supervised", "ask", "감독 모드", "승인 필요" ->
                    APPROVAL_REQUIRED
                else -> null
            }
        }

        /** Canonical locale-independent display label stored in [ComposerSelection.runtimeMode]. */
        fun canonicalLabel(raw: String?): String? = fromRaw(raw)?.englishLabel

        /** Localized display label for UI controls. */
        fun displayLabel(raw: String?, isKorean: Boolean = isKoreanLocale()): String =
            fromRaw(raw)?.label(isKorean) ?: raw?.trim()?.takeIf { it.isNotEmpty() } ?: DEFAULT.label(isKorean)
    }
}
