package ai.trygoat.bridge.rpc

import org.json.JSONException
import org.json.JSONObject
import org.json.JSONTokener

object BridgeProtocol {
    const val VERSION = "goat2-android-bridge/v1"
    const val PATH = "/android-bridge/v1"

    /** The service a Pen 2 stream adapter dials. Pen accepts phones on this service only. */
    const val PEN_SERVICE = "goat2"
    const val MAX_FRAME_BYTES = 8 * 1024 * 1024
    const val MAX_REQUEST_CHARS = 256 * 1024
    const val MAX_SCREENSHOT_BYTES = 4 * 1024 * 1024
}

enum class ErrorCode(val wire: String, val retryable: Boolean = false) {
    INVALID_REQUEST("invalid_request"),
    INVALID_PARAMS("invalid_params"),
    UNKNOWN_OP("unknown_op"),
    PAUSED("paused"),
    REVOKED("revoked"),
    BUSY("busy", true),
    DEADLINE_EXCEEDED("deadline_exceeded", true),
    ACCESSIBILITY_UNAVAILABLE("accessibility_unavailable", true),
    NOTIFICATION_ACCESS_UNAVAILABLE("notification_access_unavailable", true),
    NOTIFICATION_LISTENER_UNBOUND("notification_listener_unbound", true),
    STALE_SNAPSHOT("stale_snapshot", true),
    ELEMENT_NOT_FOUND("element_not_found"),
    PASSWORD_FIELD_PROTECTED("password_field_protected"),
    SENSITIVE_APP_BLOCKED("sensitive_app_blocked"),
    SECURE_SCREEN("secure_screen"),
    APP_NOT_FOUND("app_not_found"),
    GESTURE_FAILED("gesture_failed", true),
    INPUT_FAILED("input_failed"),
    SCREENSHOT_FAILED("screenshot_failed", true),
    SCREENSHOT_UNSUPPORTED("screenshot_unsupported"),
    SCREEN_COVERED("screen_covered"),
    CONVERSATION_CHANGED("conversation_changed"),
    NOTIFICATION_NOT_FOUND("notification_not_found"),
    REPLY_UNAVAILABLE("reply_unavailable"),
    REPLY_FAILED("reply_failed", true),
    DEVICE_LOCKED("device_locked"),
    FILE_NOT_FOUND("file_not_found"),
    FILE_REJECTED("file_rejected"),
    FILE_SAVE_FAILED("file_save_failed"),
    INTERNAL("internal"),
}

/**
 * [message] goes to the host, so it never contains text from the screen, a notification or a request. [disconnectReason] says why a
 * service is away, in the words that health uses.
 */
class BridgeException(
    val code: ErrorCode,
    override val message: String,
    val retryable: Boolean = code.retryable,
    val disconnectReason: String? = null,
) : Exception(message)

/**
 * [pauseEpoch] is the pause epoch of this phone that the host knew when it was asked for this. A request can wait on its way or in the
 * queue here while the person pauses and resumes, and then it no longer counts.
 */
class BridgeRequest(
    val id: String,
    val op: String,
    val operationId: String?,
    val params: JSONObject,
    val pauseEpoch: Long? = null,
) {
    fun heldTo(epoch: Long) = if (pauseEpoch != null) this else BridgeRequest(id, op, operationId, params, epoch)
}

object BridgeWire {
    private const val MAX_DEPTH = 200

    /** The JSON parser calls itself for every level, so a message with thousands of levels would end the app. */
    private fun isTooDeep(text: String): Boolean {
        var depth = 0
        for (char in text) {
            // Brackets inside strings count too. Text with 200 open ones in a row is not worth a second parser.
            if (char == '{' || char == '[') depth++ else if (char == '}' || char == ']') depth--
            if (depth > MAX_DEPTH) return true
        }
        return false
    }

    fun parse(text: String): BridgeRequest {
        if (text.length > BridgeProtocol.MAX_REQUEST_CHARS || isTooDeep(text)) {
            throw BridgeException(ErrorCode.INVALID_REQUEST, "The request is too large.")
        }
        val json = try {
            JSONTokener(text).nextValue() as? JSONObject
        } catch (_: JSONException) {
            null
        } catch (_: StackOverflowError) {
            // Brackets inside strings can hide real nesting from the count above.
            null
        } ?: throw BridgeException(ErrorCode.INVALID_REQUEST, "The request is not a JSON object.")
        val id = (json.opt("id") as? String)?.takeIf { it.isNotEmpty() && it.length <= 200 }
            ?: throw BridgeException(ErrorCode.INVALID_REQUEST, "The request has no usable id.")
        val op = json.opt("op") as? String
            ?: throw InvalidRequest(id, "The request has no op.")
        val operationId = when (val value = json.opt("operationId")) {
            null, JSONObject.NULL -> null
            is String -> value
            else -> throw InvalidRequest(id, "operationId is not a string.")
        }
        val params = when (val value = json.opt("params")) {
            null, JSONObject.NULL -> JSONObject()
            is JSONObject -> value
            else -> throw InvalidRequest(id, "params is not an object.")
        }
        val pauseEpoch = when (val value = json.opt("pauseEpoch")) {
            null, JSONObject.NULL -> null
            is Int -> value.toLong()
            is Long -> value
            else -> throw InvalidRequest(id, "pauseEpoch is not a number.")
        }
        return BridgeRequest(id, op, operationId, params, pauseEpoch)
    }

    fun success(id: String, result: JSONObject): String =
        JSONObject().put("id", id).put("ok", true).put("result", result).toString()

    fun failure(id: String, error: BridgeException): String = JSONObject()
        .put("id", id)
        .put("ok", false)
        .put(
            "error",
            JSONObject()
                .put("code", error.code.wire)
                .put("message", error.message)
                .put("retryable", error.retryable)
                .putOpt("disconnectReason", error.disconnectReason),
        )
        .toString()

    fun event(name: String, tsMs: Long, payload: JSONObject): String =
        JSONObject().put("event", name).put("tsMs", tsMs).put("payload", payload).toString()
}

/** A bad request whose id is known, so the answer can still name it. */
class InvalidRequest(val id: String, val detail: String) : Exception(detail) {
    fun toBridgeException() = BridgeException(ErrorCode.INVALID_REQUEST, detail)
}

private fun invalid(detail: String): Nothing = throw BridgeException(ErrorCode.INVALID_PARAMS, detail)

fun JSONObject.optionalString(name: String, maxLength: Int): String? = when (val value = opt(name)) {
    null, JSONObject.NULL -> null
    is String -> if (value.length <= maxLength) value else invalid("$name is too long.")
    else -> invalid("$name is not a string.")
}

fun JSONObject.requiredString(name: String, maxLength: Int): String =
    optionalString(name, maxLength)?.takeIf { it.isNotEmpty() } ?: invalid("$name is missing.")

fun JSONObject.optionalInt(name: String): Int? = when (val value = opt(name)) {
    null, JSONObject.NULL -> null
    is Number -> {
        val number = value.toDouble()
        if (number.isNaN() || number < Int.MIN_VALUE || number > Int.MAX_VALUE) invalid("$name is out of range.")
        number.toInt()
    }
    else -> invalid("$name is not a number.")
}

fun JSONObject.requiredInt(name: String): Int = optionalInt(name) ?: invalid("$name is missing.")

fun JSONObject.optionalDouble(name: String): Double? = when (val value = opt(name)) {
    null, JSONObject.NULL -> null
    is Number -> {
        val number = value.toDouble()
        if (!number.isFinite()) invalid("$name is out of range.")
        number
    }
    else -> invalid("$name is not a number.")
}

fun JSONObject.requiredDouble(name: String): Double = optionalDouble(name) ?: invalid("$name is missing.")

fun JSONObject.flag(name: String): Boolean = when (val value = opt(name)) {
    null, JSONObject.NULL -> false
    is Boolean -> value
    else -> invalid("$name is not true or false.")
}

