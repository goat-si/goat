package si.goat.mobile.core.rpc

import java.util.Locale
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONObject
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.ffi.NativeOutboxEntryRecord
import si.goat.mobile.core.ffi.NativeOutboxKind
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.detail.isDeliveryUnconfirmed

/** A saved answer the computer did not take. It has left the queue. */
internal data class RefusedApproval(val entryId: String, val scopedThreadId: String, val requestId: String, val message: String)

/** What screens say about saved messages: which ones still wait, and which saved answers were refused. */
internal class LiveGoatCoreClientOutboxNotices {
    private val _waiting = MutableStateFlow<Map<String, String>>(emptyMap())

    /** Entries the person was told are waiting, with their scoped thread. One leaves when it is delivered, fails or is removed. */
    val waiting: StateFlow<Map<String, String>> = _waiting.asStateFlow()

    private val _refused = MutableStateFlow<List<RefusedApproval>>(emptyList())
    val refused: StateFlow<List<RefusedApproval>> = _refused.asStateFlow()
    private val claimed = ConcurrentHashMap.newKeySet<String>()

    /** The result for a saved entry that was not delivered yet. */
    fun queued(bridge: NativeClientBridge, entryId: String, scopedThreadId: String, isAnswer: Boolean = false): CoreActionResult.QueuedOffline {
        _waiting.update { it + (entryId to scopedThreadId) }
        // It may have been delivered just before it was added.
        settle(bridge.listOutboxEntries(null))
        return CoreActionResult.QueuedOffline(entryId, if (isAnswer) OutboxCopy.answerSaved() else OutboxCopy.messageSaved())
    }

    fun settle(entries: List<NativeOutboxEntryRecord>) {
        if (_waiting.value.isEmpty() || OutboxReadMemory.lastReadFailed) return
        val open = entries.mapNotNullTo(HashSet()) { entry ->
            entry.entryId.takeIf { entry.status != OutboxStatus.FAILED && !isDeliveryUnconfirmed(entry.lastError) }
        }
        _waiting.update { current -> if (open.containsAll(current.keys)) current else current.filterKeys { it in open } }
    }

    /**
     * An answer the computer decided against has no row a person could retry or remove, and the queue sends nothing of its
     * thread past it. So it leaves the queue and is reported instead. True when one left. [reasons] has the host's words by
     * entry id; an answer without one was not refused and stays ([keepExhaustedAnswers]).
     */
    fun retireFailedApprovals(
        bridge: NativeClientBridge, environmentId: String, nodeIds: Map<String, String>, reasons: Map<String, String>, nowMs: Long,
    ): Boolean {
        var retired = false
        for (entry in bridge.listOutboxEntries(environmentId)) {
            if (entry.kind != NativeOutboxKind.OFFLINE_APPROVAL || entry.status != OutboxStatus.FAILED) continue
            if (entry.entryId !in reasons && !OutboxOutcomes.isStaleAnswer(entry)) continue
            if (!bridge.cancelOutboxEntry(entry.entryId, nowMs)) continue
            retired = true
            val payload = runCatching { JSONObject(entry.payloadJson) }.getOrNull()
            val params = payload?.optJSONObject("params") ?: payload
            val threadEnv = LiveGoatCoreClientProjections.canonicalizeMachineNodeId(params?.optJSONObject("machine")?.optNonNullString("nodeId"), nodeIds)
                ?: entry.environmentId
            val refusal = RefusedApproval(
                entry.entryId, HostScopedThreadId.format(threadEnv, entry.threadId), params?.optNonNullString("requestId").orEmpty(),
                OutboxCopy.answerRefused(reasons[entry.entryId]),
            )
            _refused.update { (it + refusal).takeLast(MAX_REFUSED) }
        }
        return retired
    }

    /**
     * The core stops trying an answer after a few attempts, although its computer may only be away. Such an answer goes back
     * into the queue. True while an answer of this computer waits.
     */
    fun keepExhaustedAnswers(bridge: NativeClientBridge, environmentId: String, nowMs: Long): Boolean {
        var waits = false
        for (entry in bridge.listOutboxEntries(environmentId)) {
            if (entry.kind != NativeOutboxKind.OFFLINE_APPROVAL) continue
            if (entry.status == OutboxStatus.FAILED) requeueAnswer(bridge, entry, nowMs)
            waits = true
        }
        return waits
    }

    /** True for the first screen that reports this refusal. */
    fun claim(refusal: RefusedApproval): Boolean = claimed.add(refusal.entryId)

    private companion object {
        const val MAX_REFUSED = 32
    }
}

/** Sentences about saved messages, in the languages of the app. */
internal object OutboxCopy {
    private val MESSAGE_SAVED = mapOf(
        "ko" to "이 휴대폰에 저장했어요. 컴퓨터가 응답하면 보낼게요.",
        "ja" to "このスマートフォンに保存しました。コンピューターが応答すると送信します。",
        "zh" to "已保存在此手机上，电脑响应后会发送。",
        "de" to "Auf diesem Telefon gespeichert. Die Nachricht wird gesendet, sobald der Computer antwortet.",
        "es" to "Guardado en este teléfono. Se enviará cuando el ordenador responda.",
        "fr" to "Enregistré sur ce téléphone. L'envoi se fera quand l'ordinateur répondra.",
        "pt" to "Salvo neste telefone. Será enviado quando o computador responder.",
        "ru" to "Сохранено на этом телефоне. Сообщение отправится, когда компьютер ответит.",
    )
    private const val MESSAGE_SAVED_EN = "Saved on this phone. It will be sent when the computer responds."
    private val ANSWER_SAVED = mapOf(
        "ko" to "답변을 이 휴대폰에 저장했어요. 컴퓨터가 응답하면 보낼게요.",
        "ja" to "回答をこのスマートフォンに保存しました。コンピューターが応答すると送信します。",
        "zh" to "回答已保存在此手机上，电脑响应后会发送。",
        "de" to "Antwort auf diesem Telefon gespeichert. Sie wird gesendet, sobald der Computer antwortet.",
        "es" to "Respuesta guardada en este teléfono. Se enviará cuando el ordenador responda.",
        "fr" to "Réponse enregistrée sur ce téléphone. L'envoi se fera quand l'ordinateur répondra.",
        "pt" to "Resposta salva neste telefone. Será enviada quando o computador responder.",
        "ru" to "Ответ сохранён на этом телефоне. Он отправится, когда компьютер ответит.",
    )
    private const val ANSWER_SAVED_EN = "Your answer is saved on this phone. It will be sent when the computer responds."
    private val ANSWER_REFUSED = mapOf(
        "ko" to "저장한 답변이 전달되지 않았어요. 요청이 아직 열려 있으면 다시 답해 주세요.",
        "ja" to "保存した回答は届きませんでした。リクエストがまだ開いている場合は、もう一度回答してください。",
        "zh" to "已保存的回答未送达。如果请求仍未关闭，请重新回答。",
        "de" to "Die gespeicherte Antwort ist nicht angekommen. Antworte erneut, falls die Anfrage noch offen ist.",
        "es" to "La respuesta guardada no llegó. Responde de nuevo si la solicitud sigue abierta.",
        "fr" to "La réponse enregistrée n'est pas passée. Répondez à nouveau si la demande est encore ouverte.",
        "pt" to "A resposta salva não foi aceita. Responda novamente se a solicitação ainda estiver aberta.",
        "ru" to "Сохранённый ответ не дошёл. Ответьте ещё раз, если запрос всё ещё открыт.",
    )
    private const val ANSWER_REFUSED_EN = "Your saved answer did not go through. Answer again if the request is still open."
    private val NOT_REMOVED = mapOf(
        "ko" to "이미 보내는 중이거나 보낸 메시지라서 취소할 수 없어요.",
        "ja" to "このメッセージは送信中または送信済みのため、取り消せません。",
        "zh" to "此消息正在发送或已发送，无法取消。",
        "de" to "Diese Nachricht wird gerade gesendet oder ist schon gesendet und kann nicht mehr abgebrochen werden.",
        "es" to "Este mensaje se está enviando o ya se envió, así que no se puede cancelar.",
        "fr" to "Ce message est en cours d'envoi ou déjà envoyé, il ne peut plus être annulé.",
        "pt" to "Esta mensagem está sendo enviada ou já foi enviada e não pode ser cancelada.",
        "ru" to "Это сообщение уже отправляется или отправлено, отменить его нельзя.",
    )
    private const val NOT_REMOVED_EN = "This message is already being sent or was sent, so it can't be cancelled."
    private val NOT_SAVED = mapOf(
        "ko" to "답변을 저장하지 못했어요. 다시 시도해 주세요.",
        "ja" to "回答を保存できませんでした。もう一度お試しください。",
        "zh" to "无法保存回答，请重试。",
        "de" to "Die Antwort konnte nicht gespeichert werden. Bitte versuche es noch einmal.",
        "es" to "No se pudo guardar la respuesta. Inténtalo de nuevo.",
        "fr" to "La réponse n'a pas pu être enregistrée. Réessayez.",
        "pt" to "Não foi possível salvar a resposta. Tente novamente.",
        "ru" to "Не удалось сохранить ответ. Повторите попытку.",
    )
    private const val NOT_SAVED_EN = "Your answer could not be saved. Please try again."

    /** What formatUserFacingHostRejection says when the host gave no words of its own. */
    private const val NO_REASON = "Host rejected '"

    private val savedTexts: Set<String> = HashSet(MESSAGE_SAVED.values + ANSWER_SAVED.values + MESSAGE_SAVED_EN + ANSWER_SAVED_EN)

    private fun pick(texts: Map<String, String>, english: String, locale: Locale) = texts[locale.language.lowercase(Locale.US)] ?: english

    fun messageSaved(locale: Locale = Locale.getDefault()): String = pick(MESSAGE_SAVED, MESSAGE_SAVED_EN, locale)
    fun answerSaved(locale: Locale = Locale.getDefault()): String = pick(ANSWER_SAVED, ANSWER_SAVED_EN, locale)
    fun notRemoved(locale: Locale = Locale.getDefault()): String = pick(NOT_REMOVED, NOT_REMOVED_EN, locale)
    fun answerNotSaved(locale: Locale = Locale.getDefault()): String = pick(NOT_SAVED, NOT_SAVED_EN, locale)
    fun answerRefused(hostReason: String?, locale: Locale = Locale.getDefault()): String =
        pick(ANSWER_REFUSED, ANSWER_REFUSED_EN, locale) + hostReason?.trim()?.takeIf { it.isNotEmpty() && !it.startsWith(NO_REASON) }?.let { " ($it)" }.orEmpty()

    /** True for a sentence that is only right while the message waits. */
    fun saysSaved(text: String?): Boolean = text != null && text in savedTexts
}
