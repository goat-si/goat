package si.goat.mobile.features.liveview.overlay

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.liveview.devicepreview.DeviceHostStatus
import si.goat.mobile.features.liveview.devicepreview.DeviceHostStatusEntry
import si.goat.mobile.features.liveview.devicepreview.DeviceHostSummary
import si.goat.mobile.features.liveview.devicepreview.DevicePlatform
import si.goat.mobile.features.liveview.devicepreview.DevicePreview
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewHostState
import si.goat.mobile.features.liveview.devicepreview.DeviceToolVersion
import si.goat.mobile.features.liveview.devicepreview.DeviceToolVersions

/**
 * The devices a computer has open in its threads. [payload] lists them as "sessions", and an empty list means that no thread
 * has one. Only hosts from before that field say it through their device list.
 */
internal fun parseDevicePreviews(payload: JSONObject, fallbackThreadId: String?): List<DevicePreview> {
    val hostLabels = buildMap {
        payload.optJSONArray("hosts")?.let { arr ->
            for (i in 0 until arr.length()) {
                val h = arr.optJSONObject(i) ?: continue
                val id = h.optString("id", "").trim(); val lbl = h.optString("label", h.optString("name", "")).trim()
                if (id.isNotEmpty() && lbl.isNotEmpty()) put(id, lbl)
            }
        }
    }
    val devicesArr = payload.optJSONArray("devices")
    val records = buildMap {
        if (devicesArr != null) for (i in 0 until devicesArr.length()) {
            val d = devicesArr.optJSONObject(i) ?: continue
            val id = d.optString("deviceId", d.optString("id", "")).trim().ifEmpty { continue }
            put(d.optString("hostId", d.optString("environmentId", "local")).trim().ifEmpty { "local" } to id, d)
        }
    }
    val source = when {
        payload.has("sessions") -> payload.optJSONArray("sessions")
        else -> devicesArr ?: payload.optJSONArray("previews")
    } ?: return emptyList()
    return buildList(source.length()) {
        for (i in 0 until source.length()) {
            val o = source.optJSONObject(i) ?: continue
            val devId = o.optString("deviceId", o.optString("id", "")).trim().ifEmpty { continue }
            val hId = o.optString("hostId", o.optString("environmentId", "local")).trim().ifEmpty { "local" }
            val rec = records[hId to devId]
            val rawT = o.optString("threadId", "").trim()
            val tid = when {
                rawT.isEmpty() -> fallbackThreadId.orEmpty()
                rawT.contains("::") -> rawT
                !fallbackThreadId.isNullOrBlank() && fallbackThreadId.contains("::") -> HostScopedThreadId.parse(fallbackThreadId).let { fb ->
                    if (fb.threadId == rawT) fallbackThreadId else if (fb.environmentId.isNotBlank()) HostScopedThreadId.format(fb.environmentId, rawT) else rawT
                }
                else -> rawT
            }
            val plat = if (o.optString("platform", rec?.optString("platform", "ios") ?: "ios").trim().equals("android", true)) DevicePlatform.ANDROID else DevicePlatform.IOS
            val phys = rec?.optBoolean("physical", rec.optBoolean("isPhysical", false)) ?: o.optBoolean("physical", o.optBoolean("isPhysical", false))
            add(
                DevicePreview(
                    hId, devId, tid, plat, phys,
                    name = o.optString("name", rec?.optString("name", "") ?: "").trim().ifEmpty { null },
                    version = o.optString("version", rec?.optString("version", rec.optString("osVersion", "")) ?: "").trim().ifEmpty { null },
                    hostLabel = o.optString("hostLabel", hostLabels[hId].orEmpty()).trim().ifEmpty { null },
                    hasDeviceRecord = rec != null || o.optBoolean("hasDeviceRecord", true),
                ),
            )
        }
    }
}

internal fun parseDevicePreviewHostState(payload: JSONObject): DevicePreviewHostState {
    fun parseTool(o: JSONObject?): DeviceToolVersion = if (o == null) DeviceToolVersion("") else DeviceToolVersion(
        o.optString("requiredVersion", "").trim(),
        (o.optJSONArray("installedVersions") ?: JSONArray()).let { a -> buildList(a.length()) { for (i in 0 until a.length()) a.optString(i, "").trim().takeIf { it.isNotEmpty() }?.let(::add) } },
        o.optString("runningVersion", "").trim().ifEmpty { null },
    )
    val hosts = (payload.optJSONArray("hosts") ?: JSONArray()).let { arr ->
        buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val h = arr.optJSONObject(i) ?: continue
                val id = h.optString("id", "").trim().ifEmpty { continue }
                val tools = h.optJSONObject("tools")?.let { DeviceToolVersions(parseTool(it.optJSONObject("hub")), parseTool(it.optJSONObject("agent"))) }
                add(DeviceHostSummary(id, h.optString("label", h.optString("name", id)).trim().ifEmpty { id }, tools, h.optString("toolInspectionError", "").trim().ifEmpty { null }))
            }
        }
    }
    val statuses = buildMap {
        payload.optJSONObject("hostStatuses")?.let { obj ->
            val keys = obj.keys()
            while (keys.hasNext()) {
                val k = keys.next(); val e = obj.optJSONObject(k) ?: continue
                val st = when (e.optString("status", "").trim().lowercase()) {
                    "disabled" -> DeviceHostStatus.DISABLED; "installing" -> DeviceHostStatus.INSTALLING
                    "starting" -> DeviceHostStatus.STARTING; "ready" -> DeviceHostStatus.READY
                    "failed" -> DeviceHostStatus.FAILED; else -> DeviceHostStatus.IDLE
                }
                put(k, DeviceHostStatusEntry(st, e.optString("detail", "").trim().ifEmpty { null }))
            }
        }
    }
    return DevicePreviewHostState(payload.optBoolean("supportsHostRetry", false), payload.optBoolean("supportsToolInspection", false), hosts, statuses)
}

private val BASE64_DECODE_TABLE = IntArray(128) { -1 }.apply {
    for (c in 'A'..'Z') this[c.code] = c.code - 'A'.code
    for (c in 'a'..'z') this[c.code] = c.code - 'a'.code + 26
    for (c in '0'..'9') this[c.code] = c.code - '0'.code + 52
    this['+'.code] = 62; this['-'.code] = 62; this['/'.code] = 63; this['_'.code] = 63
}

/** Pure-Kotlin RFC 4648 Base64 decoder (API 24+ safe without JDK Base64). */
internal fun decodeBase64Strict(raw: String): ByteArray? {
    val clean = if (raw.any(Char::isWhitespace)) raw.filterNot(Char::isWhitespace) else raw
    var n = clean.length
    while (n > 0 && clean[n - 1] == '=') n--
    if (n == 0 || n % 4 == 1) return null
    val t = BASE64_DECODE_TABLE; val out = ByteArray((n * 3) / 4); var o = 0; var i = 0
    while (i < n) {
        val v0 = clean[i].code.let { if (it < 128) t[it] else -1 }
        val v1 = if (i + 1 < n) clean[i + 1].code.let { if (it < 128) t[it] else -1 } else -1
        val v2 = if (i + 2 < n) clean[i + 2].code.let { if (it < 128) t[it] else -1 } else -2
        val v3 = if (i + 3 < n) clean[i + 3].code.let { if (it < 128) t[it] else -1 } else -2
        if (v0 < 0 || v1 < 0 || v2 == -1 || v3 == -1) return null
        val tri = (v0 shl 18) or (v1 shl 12) or ((if (v2 >= 0) v2 else 0) shl 6) or (if (v3 >= 0) v3 else 0)
        out[o++] = ((tri ushr 16) and 0xFF).toByte()
        if (v2 >= 0 && o < out.size) out[o++] = ((tri ushr 8) and 0xFF).toByte()
        if (v3 >= 0 && o < out.size) out[o++] = (tri and 0xFF).toByte()
        i += 4
    }
    return out
}
