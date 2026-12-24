package si.goat.mobile.features.artifacts

import java.util.Locale
import si.goat.mobile.core.ffi.Wave2DirectRichAndMediaUniFfi
import si.goat.mobile.navigation.CompactJson

data class RustArtifactCacheLimits(
    val maxDetailsPerEnv: Int = ARTIFACT_CACHE_MAX_DETAILS,
    val maxTextsPerEnv: Int = ARTIFACT_CACHE_MAX_TEXTS,
    val maxTextBytes: Long = ARTIFACT_CACHE_MAX_TEXT_BYTES.toLong(),
    val maxTotalTextBytesPerEnv: Long = ARTIFACT_CACHE_MAX_TOTAL_TEXT_BYTES.toLong(),
)
data class RustArtifactExportSpec(val filename: String, val extension: String, val mimeType: String, val language: String, val viewerMode: String)
data class RustArtifactEnvelope(val schemaVersion: Int, val epoch: Long, val payloadJson: String)
data class RustArtifactWireFrame(
    val schemaVersion: Int,
    val method: String,
    val clientRequestId: String,
    val payloadJson: String,
    val phoneAllowed: Boolean,
    val requiredScope: String? = null,
)

/** R8-safe zero-reflection interface mirroring `origin/goat2_rust_wave2_base` `ArtifactStoreHandle`. */
interface RustWave2ArtifactStoreHandle : AutoCloseable {
    fun epochForEnvironment(environmentId: String): Long
    fun applyArtifactChangedEvent(environmentId: String, eventJson: String, nowMs: Long): RustArtifactEnvelope
    fun applyListSnapshotJson(environmentId: String, recordsJson: String, complete: Boolean, nowMs: Long): RustArtifactEnvelope
    fun applyDetailSnapshotJson(environmentId: String, detailJson: String, nowMs: Long): RustArtifactEnvelope
    fun putText(environmentId: String, artifactId: String, versionId: String, contentSha256: String, text: String, nowMs: Long): Boolean
    fun getTextEnvelope(environmentId: String, artifactId: String, versionId: String, contentSha256: String): RustArtifactEnvelope?
    fun removeArtifact(environmentId: String, artifactId: String): Long
    fun clearEnvironment(environmentId: String): Long
    fun buildSubscribeArtifactsFrame(subId: String): RustArtifactWireFrame
    fun buildCreateFrame(reqId: String, clientRequestId: String, paramsJson: String): RustArtifactWireFrame
    fun buildUpdateFrame(environmentId: String, reqId: String, clientRequestId: String, paramsJson: String): RustArtifactWireFrame
    fun buildPromoteFrame(reqId: String, clientRequestId: String, paramsJson: String): RustArtifactWireFrame
    override fun close() = Unit
}

private val OWNER_PHONE_WRITES = setOf("artifact_create", "artifact_promote")
private const val OWNER_WRITE_SCOPE = "orchestration:operate"
private val OWNER_WRITE_TYPE = Regex(""""type"\s*:\s*"([a-z_]+)"""")

object RustWave2ArtifactsAdapter {
    private val SOURCE_EXTS = setOf("ts", "tsx", "js", "py", "rs", "go", "json", "swift", "kt", "sh", "md", "css", "html", "yaml", "sql")
    private val EXT_REGEX = Regex("\\.([^./\\\\]+)$")
    private val NON_FILE_CHAR = Regex("[^\\p{L}\\p{N}._-]+")
    private val MULTI_DOT = Regex("\\.{2,}")
    private val VALID_FRAME_TYPES = setOf(
        "subscribe_artifacts", "artifact_list", "artifact_get", "artifact_read_text", "artifact_create",
        "artifact_update", "artifact_promote", "artifact_set_pinned", "artifact_set_starred",
        "artifact_rename", "artifact_restore_version", "artifact_delete",
    )

    @Volatile private var storeFactoryOverride: ((RustArtifactCacheLimits) -> RustWave2ArtifactStoreHandle)? = null
    internal val sharedStore: RustWave2ArtifactStoreHandle by lazy { createStore() }
    internal fun resetForTests() { storeFactoryOverride = null }

    fun defaultCacheLimits(): RustArtifactCacheLimits =
        Wave2DirectRichAndMediaUniFfi.artifactDefaultCacheLimits() ?: RustArtifactCacheLimits()

    fun createStore(limits: RustArtifactCacheLimits = defaultCacheLimits()): RustWave2ArtifactStoreHandle =
        storeFactoryOverride?.invoke(limits)
            ?: Wave2DirectRichAndMediaUniFfi.createArtifactStore(limits)
            ?: InProcessArtifactStoreHandle(limits)

    fun resolveExportSpec(title: String, kind: String): RustArtifactExportSpec {
        Wave2DirectRichAndMediaUniFfi.artifactResolveExportSpec(title, kind)?.let { return it }
        val k = kind.trim().lowercase(Locale.ROOT)
        val detectedExt = EXT_REGEX.find(title)?.groupValues?.getOrNull(1)?.lowercase(Locale.ROOT)
        val lang = if (k == "code" && detectedExt != null && detectedExt in SOURCE_EXTS) detectedExt else k.ifEmpty { "code" }
        val (defExt, mime, viewer) = when (k) {
            "html" -> Triple("html", "text/html", "sandboxed_html")
            "markdown" -> Triple("md", "text/markdown", "markdown")
            "svg" -> Triple("svg", "image/svg+xml", "sandboxed_html")
            "mermaid" -> Triple("mmd", "text/plain", "source")
            "chart_json" -> Triple("json", "application/json", "chart")
            else -> Triple("txt", "text/plain", "source")
        }
        val ext = if (k == "code" && lang != "code") lang else defExt
        val base = title.trim().let { if (it.lowercase(Locale.ROOT).endsWith(".$ext")) it.dropLast(ext.length + 1) else it }
        val clean = MULTI_DOT.replace(NON_FILE_CHAR.replace(base, "_"), "_").trim('_', '.', '-').take(100).trim('_', '.', '-').ifEmpty { "artifact" }
        return RustArtifactExportSpec("$clean.$ext", ext, mime, lang, viewer)
    }

    fun validateWireFrame(frameJson: String, phoneOnly: Boolean): RustArtifactWireFrame {
        // The host lets an owner's phone create and promote (goat2-host-ws phone_policy.rs, OwnerScopes). The Rust core
        // still marks both as desktop-only, so its phone answer is not asked for them.
        val ownerWrite = OWNER_WRITE_TYPE.find(frameJson)?.groupValues?.get(1) in OWNER_PHONE_WRITES
        Wave2DirectRichAndMediaUniFfi.artifactValidateWireFrame(frameJson, phoneOnly && !ownerWrite)?.let {
            return if (ownerWrite) it.copy(phoneAllowed = true, requiredScope = OWNER_WRITE_SCOPE) else it
        }
        val obj = CompactJson.parseObject(frameJson) ?: throw IllegalArgumentException("Invalid artifact frame JSON")
        val method = (obj["type"] as? String)?.trim().orEmpty()
        require(method in VALID_FRAME_TYPES) { "Unsupported artifact wire frame type '$method'" }
        val cid = (obj["clientRequestId"] as? String).orEmpty()
        return RustArtifactWireFrame(1, method, cid, frameJson, true, if (method in OWNER_PHONE_WRITES) OWNER_WRITE_SCOPE else "artifacts")
    }
}

private class InProcessArtifactStoreHandle(private val limits: RustArtifactCacheLimits) : RustWave2ArtifactStoreHandle {
    private val lock = Any()
    private val epochs = HashMap<String, Long>()
    private val latestVersion = HashMap<Pair<String, String>, Int>()
    private val texts = HashMap<String, LinkedHashMap<String, Pair<String, Long>>>()

    private fun bump(env: String): Long = ((epochs[env] ?: 0L) + 1L).also { epochs[env] = it }
    override fun epochForEnvironment(environmentId: String) = synchronized(lock) { epochs[environmentId.trim()] ?: 0L }

    override fun applyArtifactChangedEvent(environmentId: String, eventJson: String, nowMs: Long) = synchronized(lock) {
        val env = environmentId.trim()
        val obj = CompactJson.parseObject(eventJson) ?: throw IllegalArgumentException("Invalid artifact event JSON")
        val art = obj["artifact"] as? Map<*, *>
        val artId = (art?.get("artifactId") as? String)?.trim().orEmpty()
        val deleted = obj["deleted"] as? Boolean ?: false
        if (artId.isNotEmpty()) {
            if (deleted) latestVersion.remove(env to artId)
            else latestVersion[env to artId] = (art?.get("latestVersion") as? Number)?.toInt() ?: 1
        }
        val ep = bump(env)
        RustArtifactEnvelope(1, ep, """{"artifactId":${CompactJson.quote(artId)},"deleted":$deleted,"epoch":$ep}""")
    }

    override fun applyListSnapshotJson(environmentId: String, recordsJson: String, complete: Boolean, nowMs: Long) = synchronized(lock) {
        val ep = bump(environmentId.trim()); RustArtifactEnvelope(1, ep, """{"complete":$complete,"epoch":$ep}""")
    }

    override fun applyDetailSnapshotJson(environmentId: String, detailJson: String, nowMs: Long) = synchronized(lock) {
        RustArtifactEnvelope(1, bump(environmentId.trim()), detailJson)
    }

    override fun putText(environmentId: String, artifactId: String, versionId: String, contentSha256: String, text: String, nowMs: Long) = synchronized(lock) {
        val bytes = text.toByteArray(Charsets.UTF_8).size.toLong()
        if (bytes > limits.maxTextBytes) return@synchronized false
        val map = texts.getOrPut(environmentId.trim()) { LinkedHashMap() }
        val key = "$artifactId:$versionId:$contentSha256"
        map.remove(key); map[key] = text to bytes
        var total = map.values.sumOf { it.second }
        val it = map.entries.iterator()
        while (map.size > 1 && (map.size > limits.maxTextsPerEnv || total > limits.maxTotalTextBytesPerEnv) && it.hasNext()) {
            total -= it.next().value.second; it.remove()
        }
        true
    }

    override fun getTextEnvelope(environmentId: String, artifactId: String, versionId: String, contentSha256: String): RustArtifactEnvelope? = synchronized(lock) {
        val env = environmentId.trim()
        val text = texts[env]?.get("$artifactId:$versionId:$contentSha256")?.first ?: return@synchronized null
        RustArtifactEnvelope(1, epochs[env] ?: 0L, """{"text":${CompactJson.quote(text)}}""")
    }

    override fun removeArtifact(environmentId: String, artifactId: String): Long = synchronized(lock) {
        val env = environmentId.trim(); latestVersion.remove(env to artifactId)
        texts[env]?.keys?.removeAll { it.startsWith("$artifactId:") }
        bump(env)
    }

    override fun clearEnvironment(environmentId: String) = synchronized(lock) {
        val env = environmentId.trim(); texts.remove(env); latestVersion.keys.removeAll { it.first == env }; bump(env)
    }

    private fun flatFrame(method: String, reqId: String, cid: String, paramsJson: String, scope: String = "artifacts"): RustArtifactWireFrame {
        val body = paramsJson.trim().removePrefix("{").removeSuffix("}").trim()
        val tail = if (body.isEmpty()) "" else ",$body"
        val json = """{"type":"$method","reqId":${CompactJson.quote(reqId)},"clientRequestId":${CompactJson.quote(cid)}$tail}"""
        return RustArtifactWireFrame(1, method, cid, json, true, scope)
    }

    override fun buildSubscribeArtifactsFrame(subId: String) =
        RustArtifactWireFrame(1, "subscribe_artifacts", "", """{"type":"subscribe_artifacts","subId":${CompactJson.quote(subId)}}""", true, "artifacts")
    override fun buildCreateFrame(reqId: String, clientRequestId: String, paramsJson: String) = flatFrame("artifact_create", reqId, clientRequestId, paramsJson, OWNER_WRITE_SCOPE)
    override fun buildPromoteFrame(reqId: String, clientRequestId: String, paramsJson: String) = flatFrame("artifact_promote", reqId, clientRequestId, paramsJson, OWNER_WRITE_SCOPE)
    override fun buildUpdateFrame(environmentId: String, reqId: String, clientRequestId: String, paramsJson: String) = synchronized(lock) {
        val obj = CompactJson.parseObject(paramsJson) ?: throw IllegalArgumentException("Invalid paramsJson")
        val artId = (obj["artifactId"] as? String).orEmpty()
        val expected = (obj["expectedVersion"] as? Number)?.toInt()
        val cached = latestVersion[environmentId.trim() to artId]
        if (expected != null && cached != null && cached != expected) throw IllegalStateException("Version conflict on '$artId': expected v$expected, cached v$cached")
        flatFrame("artifact_update", reqId, clientRequestId, paramsJson)
    }
}
