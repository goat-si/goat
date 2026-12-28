package si.goat.mobile.features.threads

import android.content.res.Resources
import androidx.annotation.StringRes
import androidx.compose.runtime.staticCompositionLocalOf
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.io.InputStream
import java.net.HttpURLConnection
import java.net.URL
import java.util.UUID
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONException
import org.json.JSONObject
import si.goat.mobile.BuildConfig
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatProviderKind
import si.goat.mobile.designsystem.l10n.firstLocale
import si.goat.mobile.features.secrets.ComposerSecretScanner

/** What is wrong with a response. [wire] is its name on the server and in the iOS app. */
internal enum class AiReportReason(val wire: String, @StringRes val label: Int) {
    HARMFUL("harmful_or_dangerous", R.string.b33_report_reason_harmful),
    HATEFUL("hate_or_harassment", R.string.b33_report_reason_hateful),
    SEXUAL("sexual_content", R.string.b33_report_reason_sexual),
    ILLEGAL("illegal_or_csam", R.string.b33_report_reason_illegal),
    MISLEADING("misinformation", R.string.b33_report_reason_misleading),
    PRIVATE_INFORMATION("privacy_or_pii", R.string.b33_report_reason_private),
    OTHER("other", R.string.b33_report_reason_other),
}

/** The server refuses a longer note. It counts code points. */
internal const val MAX_AI_REPORT_DETAILS = 1_000

/** Finds the provider of the replies on the screen when a report is opened. Null when it is not known. */
internal val LocalAiReportProvider = staticCompositionLocalOf<() -> String?> { { null } }

/** The name of the provider itself. The name of an account can be one the person gave it, so it is never used. */
internal fun aiReportProvider(models: List<ComposerModelOption>, selection: ComposerSelection?): String? {
    val model = models.accountOf(selection ?: return null) ?: return null
    return GoatProviderKind.resolveInstance(model.providerDriver, model.providerInstanceId, modelId = model.id)
        .takeIf { it != GoatProviderKind.GENERIC }?.displayName
}

internal fun String.takeCodePoints(limit: Int): String =
    if (codePointCount(0, length) <= limit) this else substring(0, offsetByCodePoints(0, limit))

/**
 * What POST /v1/reports takes, like AIOutputReport.swift. It refuses any other field, so a report never carries the reply, the chat
 * or an address.
 */
internal data class AiOutputReport(
    val reason: AiReportReason,
    val note: String,
    val provider: String,
    val appVersion: String,
    val locale: String,
    /** The same for a retry, which then does not count twice. */
    val clientReportId: String,
) {
    fun toJson(): String = JSONObject()
        .put("category", reason.wire)
        .put("platform", "android")
        .put("reason", note)
        .put("appVersion", appVersion)
        .put("locale", locale)
        .put("provider", provider)
        .put("clientReportId", clientReportId)
        .toString()

    companion object {
        fun newId(): String = UUID.randomUUID().toString()

        fun of(reason: AiReportReason, details: String, provider: String?, resources: Resources, id: String) = AiOutputReport(
            reason = reason,
            note = reportNote(details),
            provider = provider.orEmpty(),
            appVersion = "${BuildConfig.VERSION_NAME} (${BuildConfig.VERSION_CODE})",
            locale = resources.configuration.firstLocale.stripExtensions().toLanguageTag(),
            clientReportId = id,
        )
    }
}

/** The person's own words, without the keys in them. */
internal fun reportNote(details: String): String {
    val words = details.trim()
    return ComposerSecretScanner.detect(words).asReversed()
        .fold(words) { shown, key -> shown.replaceRange(key.start, key.end, "••••") }
        .takeCodePoints(MAX_AI_REPORT_DETAILS)
}

internal fun interface AiReportSender {
    /** True only when the server has the report. */
    suspend fun send(report: AiOutputReport): Boolean
}

internal class AiReportServer(
    private val connect: () -> HttpURLConnection = { URL(ENDPOINT).openConnection() as HttpURLConnection },
) : AiReportSender {
    override suspend fun send(report: AiOutputReport): Boolean = withContext(Dispatchers.IO) {
        try {
            post(report.toJson().toByteArray())
        } catch (_: IOException) {
            false
        }
    }

    private fun post(body: ByteArray): Boolean {
        val connection = connect()
        try {
            connection.requestMethod = "POST"
            connection.instanceFollowRedirects = false
            connection.connectTimeout = TIMEOUT_MS
            connection.readTimeout = TIMEOUT_MS
            connection.doOutput = true
            connection.setRequestProperty("Content-Type", "application/json")
            connection.setRequestProperty("Accept", "application/json")
            connection.setFixedLengthStreamingMode(body.size)
            connection.outputStream.use { it.write(body) }
            val status = connection.responseCode
            // 201 the first time and 200 for a retry.
            if (status != HttpURLConnection.HTTP_OK && status != HttpURLConnection.HTTP_CREATED) return false
            return hasReceipt(connection.inputStream.use { it.readAtMost(MAX_ANSWER_BYTES) })
        } finally {
            connection.disconnect()
        }
    }

    /** The sign-in page of a hotel network answers 200 too, and has no report id. */
    private fun hasReceipt(answer: String): Boolean = try {
        JSONObject(answer).optString("reportId").isNotBlank()
    } catch (_: JSONException) {
        false
    }

    private fun InputStream.readAtMost(limit: Int): String {
        val read = ByteArrayOutputStream()
        val buffer = ByteArray(1_024)
        while (read.size() < limit) {
            val count = read(buffer, 0, minOf(buffer.size, limit - read.size()))
            if (count < 0) break
            read.write(buffer, 0, count)
        }
        return read.toString(Charsets.UTF_8.name())
    }

    companion object {
        const val ENDPOINT = "https://auth.trygoat.ai/v1/reports"
        private const val TIMEOUT_MS = 20_000
        private const val MAX_ANSWER_BYTES = 8 * 1_024
    }
}
