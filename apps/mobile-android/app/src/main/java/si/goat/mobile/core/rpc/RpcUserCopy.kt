package si.goat.mobile.core.rpc

import java.util.Locale

/**
 * What a person reads when a request to the computer fails without words of its own: no RPC method, error code or
 * Rust handle name. The technical detail goes to [si.goat.mobile.core.models.GoatCoreLog]; the structured
 * error code stays on the result. Like [LiveGoatCoreClientRpc.localizedBackpressureMessage], these live in code because
 * the core has no Android resources; the language is the app's ([Locale.getDefault]).
 */
internal object RpcUserCopy {
    private const val NO_ANSWER_EN = "The request timed out. Check the connection and try again."
    private val NO_ANSWER = mapOf(
        "ko" to "요청 시간이 초과됐어요. 연결을 확인하고 다시 시도해 주세요.",
        "ja" to "リクエストがタイムアウトしました。接続を確認して、もう一度お試しください。",
        "zh" to "请求超时。请检查连接后重试。",
        "de" to "Die Anfrage hat zu lange gedauert. Prüfe die Verbindung und versuche es noch einmal.",
        "es" to "La solicitud tardó demasiado. Comprueba la conexión e inténtalo de nuevo.",
        "fr" to "La requête a expiré. Vérifiez la connexion et réessayez.",
        "pt" to "A solicitação expirou. Verifique a conexão e tente novamente.",
        "ru" to "Время ожидания запроса истекло. Проверьте соединение и повторите попытку.",
    )

    private const val REFUSED_EN = "The host couldn't complete this request. Please try again."
    private val REFUSED = mapOf(
        "ko" to "호스트가 이 요청을 처리하지 못했어요. 다시 시도해 주세요.",
        "ja" to "ホストがこのリクエストを処理できませんでした。もう一度お試しください。",
        "zh" to "主机无法完成此请求，请重试。",
        "de" to "Der Host konnte diese Anfrage nicht ausführen. Bitte versuche es noch einmal.",
        "es" to "El host no pudo completar esta solicitud. Inténtalo de nuevo.",
        "fr" to "L'hôte n'a pas pu traiter cette requête. Réessayez.",
        "pt" to "O host não conseguiu concluir esta solicitação. Tente novamente.",
        "ru" to "Хост не смог выполнить этот запрос. Повторите попытку.",
    )

    private const val NOT_CONFIRMED_EN = "The host didn't confirm the request. Please try again."
    private val NOT_CONFIRMED = mapOf(
        "ko" to "호스트가 요청을 확인하지 못했어요. 다시 시도해 주세요.",
        "ja" to "ホストがリクエストを確認できませんでした。もう一度お試しください。",
        "zh" to "主机未确认此请求，请重试。",
        "de" to "Der Host hat die Anfrage nicht bestätigt. Bitte versuche es noch einmal.",
        "es" to "El host no confirmó la solicitud. Inténtalo de nuevo.",
        "fr" to "L'hôte n'a pas confirmé la requête. Réessayez.",
        "pt" to "O host não confirmou a solicitação. Tente novamente.",
        "ru" to "Хост не подтвердил запрос. Повторите попытку.",
    )

    const val SEND_FAILED_EN = "Could not send the request to the host. Please try again."

    private const val DRAFTS_UNAVAILABLE_EN = "Drafts aren't available right now. Please try again in a moment."
    private val DRAFTS_UNAVAILABLE = mapOf(
        "ko" to "지금은 초안을 사용할 수 없어요. 잠시 후 다시 시도해 주세요.",
        "ja" to "現在、下書きを利用できません。少し待ってからもう一度お試しください。",
        "zh" to "草稿暂时不可用，请稍后再试。",
        "de" to "Entwürfe sind gerade nicht verfügbar. Bitte versuche es gleich noch einmal.",
        "es" to "Los borradores no están disponibles ahora. Inténtalo de nuevo en un momento.",
        "fr" to "Les brouillons ne sont pas disponibles pour le moment. Réessayez dans un instant.",
        "pt" to "Os rascunhos não estão disponíveis agora. Tente novamente em instantes.",
        "ru" to "Черновики сейчас недоступны. Повторите попытку чуть позже.",
    )

    private const val DRAFTS_NOT_SAVED_EN = "Your drafts could not be saved. Please try again."
    private val DRAFTS_NOT_SAVED = mapOf(
        "ko" to "초안을 저장하지 못했어요. 다시 시도해 주세요.",
        "ja" to "下書きを保存できませんでした。もう一度お試しください。",
        "zh" to "无法保存草稿，请重试。",
        "de" to "Die Entwürfe konnten nicht gespeichert werden. Bitte versuche es noch einmal.",
        "es" to "No se pudieron guardar los borradores. Inténtalo de nuevo.",
        "fr" to "Les brouillons n'ont pas pu être enregistrés. Réessayez.",
        "pt" to "Não foi possível salvar os rascunhos. Tente novamente.",
        "ru" to "Не удалось сохранить черновики. Повторите попытку.",
    )

    private const val DRAFT_NOT_DISCARDED_EN = "The draft could not be discarded. Please try again."
    private val DRAFT_NOT_DISCARDED = mapOf(
        "ko" to "초안을 버리지 못했어요. 다시 시도해 주세요.",
        "ja" to "下書きを破棄できませんでした。もう一度お試しください。",
        "zh" to "无法丢弃草稿，请重试。",
        "de" to "Der Entwurf konnte nicht verworfen werden. Bitte versuche es noch einmal.",
        "es" to "No se pudo descartar el borrador. Inténtalo de nuevo.",
        "fr" to "Le brouillon n'a pas pu être supprimé. Réessayez.",
        "pt" to "Não foi possível descartar o rascunho. Tente novamente.",
        "ru" to "Не удалось удалить черновик. Повторите попытку.",
    )

    private const val MODEL_NOT_SAVED_EN = "The model choice could not be saved. Please try again."
    private val MODEL_NOT_SAVED = mapOf(
        "ko" to "모델 선택을 저장하지 못했어요. 다시 시도해 주세요.",
        "ja" to "モデルの選択を保存できませんでした。もう一度お試しください。",
        "zh" to "无法保存模型选择，请重试。",
        "de" to "Die Modellauswahl konnte nicht gespeichert werden. Bitte versuche es noch einmal.",
        "es" to "No se pudo guardar el modelo elegido. Inténtalo de nuevo.",
        "fr" to "Le choix du modèle n'a pas pu être enregistré. Réessayez.",
        "pt" to "Não foi possível salvar o modelo escolhido. Tente novamente.",
        "ru" to "Не удалось сохранить выбор модели. Повторите попытку.",
    )

    /** What older builds said when the host gave no reason; a reply may still carry it. */
    private const val LEGACY_REFUSED_PREFIX = "Host rejected '"

    private val refusedTexts: Set<String> = HashSet(REFUSED.values + REFUSED_EN)

    private fun pick(texts: Map<String, String>, english: String, locale: Locale) = texts[locale.language.lowercase(Locale.US)] ?: english

    fun noAnswer(locale: Locale = Locale.getDefault()): String = pick(NO_ANSWER, NO_ANSWER_EN, locale)
    fun refused(locale: Locale = Locale.getDefault()): String = pick(REFUSED, REFUSED_EN, locale)
    fun notConfirmed(locale: Locale = Locale.getDefault()): String = pick(NOT_CONFIRMED, NOT_CONFIRMED_EN, locale)
    fun draftsUnavailable(locale: Locale = Locale.getDefault()): String = pick(DRAFTS_UNAVAILABLE, DRAFTS_UNAVAILABLE_EN, locale)
    fun draftsNotSaved(locale: Locale = Locale.getDefault()): String = pick(DRAFTS_NOT_SAVED, DRAFTS_NOT_SAVED_EN, locale)
    fun draftNotDiscarded(locale: Locale = Locale.getDefault()): String = pick(DRAFT_NOT_DISCARDED, DRAFT_NOT_DISCARDED_EN, locale)
    fun modelNotSaved(locale: Locale = Locale.getDefault()): String = pick(MODEL_NOT_SAVED, MODEL_NOT_SAVED_EN, locale)

    /** True for the words [refused] puts in when the host gave none, in any language, and for the older English one. */
    fun isRefusedWithoutReason(text: String?): Boolean {
        val trimmed = text?.trim() ?: return false
        return trimmed in refusedTexts || trimmed.startsWith(LEGACY_REFUSED_PREFIX)
    }
}
