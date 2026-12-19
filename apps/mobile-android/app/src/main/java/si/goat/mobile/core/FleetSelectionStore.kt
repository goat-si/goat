package si.goat.mobile.core

import android.content.SharedPreferences
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

interface FleetKeyValueStore {
    fun get(key: String): String?
    fun put(key: String, value: String)
}

class InMemoryFleetKeyValueStore : FleetKeyValueStore {
    private val values = mutableMapOf<String, String>()
    override fun get(key: String): String? = values[key]
    override fun put(key: String, value: String) { values[key] = value }
}

class FleetPreferences(private val preferences: SharedPreferences) : FleetKeyValueStore {
    override fun get(key: String): String? = preferences.getString(key, null)
    override fun put(key: String, value: String) { preferences.edit().putString(key, value).apply() }
}

data class FleetSelectionState(
    val selectedMachineId: String? = null,
    val pinnedIds: List<String> = emptyList(),
    val recentIds: List<String> = emptyList(),
    val selectionRevision: Long = 0,
)

/** Machine selection and preferences: RN features/fleet/fleetModel.ts:523-812. */
class FleetSelectionStore(private val storage: FleetKeyValueStore) {
    private val _state = MutableStateFlow(read())
    val stateFlow: StateFlow<FleetSelectionState> = _state.asStateFlow()

    val state: FleetSelectionState
        get() = _state.value

    /** RN features/fleet/fleetModel.ts:739-769. */
    fun select(id: String?) {
        val current = _state.value
        val recent = if (id == null) current.recentIds else (listOf(id) + current.recentIds.filterNot { it == id }).take(5)
        _state.value = current.copy(
            selectedMachineId = id,
            recentIds = recent,
            selectionRevision = current.selectionRevision + if (id != current.selectedMachineId) 1 else 0,
        )
        save()
    }

    /** RN features/fleet/fleetModel.ts:792-803. */
    fun recordRecent(id: String) {
        val current = _state.value
        _state.value = current.copy(recentIds = (listOf(id) + current.recentIds.filterNot { it == id }).take(5))
        save()
    }

    /** RN features/fleet/fleetModel.ts:771-790. */
    fun togglePin(id: String) {
        val current = _state.value
        val pins = if (id in current.pinnedIds) current.pinnedIds - id else (listOf(id) + current.pinnedIds).take(5)
        _state.value = current.copy(pinnedIds = pins)
        save()
    }

    private fun read(): FleetSelectionState {
        val raw = storage.get(KEY) ?: return FleetSelectionState()
        val map = parseJsonObject(raw) ?: return FleetSelectionState()
        fun ids(name: String): List<String> {
            val list = map[name] as? List<*> ?: return emptyList()
            return list.mapNotNull { it as? String }.filter { it.isNotEmpty() }.distinct().take(5)
        }
        val selected = (map["selectedEnvironmentId"] as? String)?.takeIf { it.isNotEmpty() }
        val revision = (map["selectionRevision"] as? Number)?.toLong() ?: 0L
        return FleetSelectionState(selected, ids("pinnedIds"), ids("recentIds"), revision)
    }

    private fun save() {
        val current = _state.value
        val selectedJson = current.selectedMachineId?.let(::encodeJsonString) ?: "null"
        val pinnedJson = current.pinnedIds.joinToString(",", "[", "]") { encodeJsonString(it) }
        val recentJson = current.recentIds.joinToString(",", "[", "]") { encodeJsonString(it) }
        val json = """{"selectedEnvironmentId":$selectedJson,"pinnedIds":$pinnedJson,"recentIds":$recentJson,"selectionRevision":${current.selectionRevision}}"""
        storage.put(KEY, json)
    }

    companion object {
        const val KEY = "goat.fleet.ui.v1"
        const val PREFS_NAME = "goat_fleet_ui"
    }
}

internal fun encodeJsonString(value: String): String = buildString(value.length + 2) {
    append('"')
    for (ch in value) {
        when (ch) {
            '\\' -> append("\\\\")
            '"' -> append("\\\"")
            '\n' -> append("\\n")
            '\r' -> append("\\r")
            '\t' -> append("\\t")
            else -> if (ch.code < 0x20) append("\\u%04x".format(ch.code)) else append(ch)
        }
    }
    append('"')
}

/** Minimal pure-Kotlin JSON object parser so preference stores work in plain JVM tests and Android alike. */
internal fun parseJsonObject(raw: String): Map<String, Any?>? {
    var pos = 0
    fun skipWs() { while (pos < raw.length && raw[pos].isWhitespace()) pos++ }
    fun parseString(): String? {
        skipWs()
        if (pos >= raw.length || raw[pos] != '"') return null
        pos++
        val out = StringBuilder()
        while (pos < raw.length) {
            val ch = raw[pos++]
            if (ch == '"') return out.toString()
            if (ch == '\\') {
                if (pos >= raw.length) return null
                when (val esc = raw[pos++]) {
                    '"', '\\', '/' -> out.append(esc)
                    'n' -> out.append('\n')
                    'r' -> out.append('\r')
                    't' -> out.append('\t')
                    'b' -> out.append('\b')
                    'f' -> out.append('\u000C')
                    'u' -> {
                        if (pos + 4 > raw.length) return null
                        val hex = raw.substring(pos, pos + 4).toIntOrNull(16) ?: return null
                        out.append(hex.toChar())
                        pos += 4
                    }
                    else -> return null
                }
            } else {
                out.append(ch)
            }
        }
        return null
    }
    fun parseValue(): Pair<Boolean, Any?> {
        skipWs()
        if (pos >= raw.length) return false to null
        return when (raw[pos]) {
            '"' -> parseString()?.let { true to it } ?: (false to null)
            '[' -> {
                pos++
                val items = mutableListOf<Any?>()
                skipWs()
                if (pos < raw.length && raw[pos] == ']') { pos++; return true to items }
                while (pos < raw.length) {
                    val (ok, v) = parseValue()
                    if (!ok) return false to null
                    items.add(v)
                    skipWs()
                    if (pos < raw.length && raw[pos] == ',') { pos++; continue }
                    if (pos < raw.length && raw[pos] == ']') { pos++; return true to items }
                    return false to null
                }
                false to null
            }
            '{' -> {
                pos++
                val obj = linkedMapOf<String, Any?>()
                skipWs()
                if (pos < raw.length && raw[pos] == '}') { pos++; return true to obj }
                while (pos < raw.length) {
                    val key = parseString() ?: return false to null
                    skipWs()
                    if (pos >= raw.length || raw[pos] != ':') return false to null
                    pos++
                    val (ok, v) = parseValue()
                    if (!ok) return false to null
                    obj[key] = v
                    skipWs()
                    if (pos < raw.length && raw[pos] == ',') { pos++; continue }
                    if (pos < raw.length && raw[pos] == '}') { pos++; return true to obj }
                    return false to null
                }
                false to null
            }
            't' -> if (raw.startsWith("true", pos)) { pos += 4; true to true } else false to null
            'f' -> if (raw.startsWith("false", pos)) { pos += 5; true to false } else false to null
            'n' -> if (raw.startsWith("null", pos)) { pos += 4; true to null } else false to null
            else -> {
                val start = pos
                if (raw[pos] == '-') pos++
                while (pos < raw.length && (raw[pos].isDigit() || raw[pos] in ".eE+-")) pos++
                val token = raw.substring(start, pos)
                val num: Number = token.toLongOrNull() ?: token.toDoubleOrNull() ?: return false to null
                true to num
            }
        }
    }
    val (ok, value) = parseValue()
    skipWs()
    @Suppress("UNCHECKED_CAST")
    return if (ok && pos == raw.length && value is Map<*, *>) value as Map<String, Any?> else null
}
