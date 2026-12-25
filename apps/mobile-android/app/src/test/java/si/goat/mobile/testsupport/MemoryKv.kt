package si.goat.mobile.testsupport

import si.goat.mobile.core.media.ArtifactKeyValueStore

internal class MemoryKv : ArtifactKeyValueStore {
    private val map = linkedMapOf<String, String>()
    override fun read(key: String): String? = map[key]
    override fun write(key: String, value: String) { map[key] = value }
    override fun remove(key: String) { map.remove(key) }
    override fun keys(prefix: String): List<String> = map.keys.filter { it.startsWith(prefix) }
}
