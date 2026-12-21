package si.goat.mobile.preview

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Paint
import java.io.ByteArrayOutputStream
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import si.goat.mobile.core.media.ArtifactDeleted
import si.goat.mobile.core.media.ArtifactDetail
import si.goat.mobile.core.media.ArtifactKeyValueStore
import si.goat.mobile.core.media.ArtifactListRead
import si.goat.mobile.core.media.ArtifactText
import si.goat.mobile.core.media.ArtifactWrite
import si.goat.mobile.core.media.EnvironmentLinkPhase
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallError
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.HostMediaPayload
import si.goat.mobile.core.media.TurnArtifactTarget

/**
 * Demo answers for [GoatRichContentHost] in the preview client only: artifacts with versions on the preview
 * machines, chips under the demo thread's last reply, a generated image and a text attachment. Writes
 * (pin, rename, star, delete, restore) change this in-memory copy so the screens show their results.
 */
class PreviewRichContentHost(
    private val clock: () -> Long = { DEMO_NOW_MS },
) : GoatRichContentHost {
    private val artifacts = linkedMapOf<String, ArtifactDetail>().apply { PreviewArtifactFixtures.details().forEach { put(it.artifact.artifactId, it) } }
    private val texts = PreviewArtifactFixtures.texts().toMutableMap()
    private val caches = mutableMapOf<String, MemoryKeyValueStore>()
    private val links = mutableMapOf<String, MutableStateFlow<EnvironmentLinkPhase>>()

    override fun observeEnvironmentLink(environmentId: String): StateFlow<EnvironmentLinkPhase> =
        links.getOrPut(environmentId) {
            MutableStateFlow(if (environmentId in PREVIEW_MACHINES) EnvironmentLinkPhase.CONNECTED else EnvironmentLinkPhase.DISCONNECTED)
        }.asStateFlow()

    /** Lets a demo or test take a preview machine offline. */
    fun setEnvironmentLink(environmentId: String, phase: EnvironmentLinkPhase) {
        links.getOrPut(environmentId) { MutableStateFlow(phase) }.value = phase
    }

    override suspend fun openArtifactCache(environmentId: String): HostCallResult<ArtifactKeyValueStore> =
        HostCallResult.Success(caches.getOrPut(environmentId) { MemoryKeyValueStore() })

    override suspend fun listArtifacts(environmentId: String): HostCallResult<ArtifactListRead> = machine(environmentId) {
        ArtifactListRead(artifacts.values.map { it.artifact }, complete = true)
    }

    override suspend fun getArtifact(environmentId: String, artifactId: String): HostCallResult<ArtifactDetail> =
        machine(environmentId) { artifacts[artifactId] } 

    override suspend fun readArtifactText(environmentId: String, artifactId: String, version: Int): HostCallResult<ArtifactText> =
        machine(environmentId) {
            val detail = artifacts[artifactId] ?: return@machine null
            val record = detail.versions.firstOrNull { it.version == version } ?: return@machine null
            ArtifactText(detail.artifact, record, texts[record.versionId].orEmpty())
        }

    override suspend fun setArtifactPinned(environmentId: String, artifactId: String, version: Int, pinned: Boolean): HostCallResult<ArtifactDetail> =
        machine(environmentId) {
            val detail = artifacts[artifactId] ?: return@machine null
            val pinnedNow = detail.versions.count { it.pinned }
            if (pinned && pinnedNow >= PreviewArtifactFixtures.MAX_PINNED) {
                return HostCallResult.Failure(HostCallError(code = "pinned_version_limit_exceeded"))
            }
            val versions = detail.versions.map { if (it.version == version) it.copy(pinned = pinned) else it }
            update(detail.copy(artifact = detail.artifact.copy(pinnedCount = versions.count { it.pinned }), versions = versions))
        }

    override suspend fun renameArtifact(environmentId: String, artifactId: String, title: String): HostCallResult<ArtifactDetail> =
        machine(environmentId) {
            val detail = artifacts[artifactId] ?: return@machine null
            update(detail.copy(artifact = detail.artifact.copy(title = title, updatedAtMs = clock())))
        }

    override suspend fun setArtifactStarred(environmentId: String, artifactId: String, starred: Boolean): HostCallResult<ArtifactDetail> =
        machine(environmentId) {
            val detail = artifacts[artifactId] ?: return@machine null
            update(detail.copy(artifact = detail.artifact.copy(starred = starred)))
        }

    override suspend fun deleteArtifact(environmentId: String, artifactId: String, expectedVersion: Int): HostCallResult<ArtifactDeleted> =
        machine(environmentId) {
            val detail = artifacts[artifactId] ?: return@machine null
            if (detail.artifact.latestVersion != expectedVersion) return HostCallResult.Failure(HostCallError(code = "version_conflict"))
            artifacts.remove(artifactId)
            ArtifactDeleted(detail.artifact, replayed = false)
        }

    override suspend fun restoreArtifactVersion(
        environmentId: String,
        artifactId: String,
        version: Int,
        expectedVersion: Int,
    ): HostCallResult<ArtifactWrite> = machine(environmentId) {
        val detail = artifacts[artifactId] ?: return@machine null
        if (detail.artifact.latestVersion != expectedVersion) return HostCallResult.Failure(HostCallError(code = "version_conflict"))
        val source = detail.versions.firstOrNull { it.version == version } ?: return@machine null
        val next = source.copy(
            version = detail.artifact.latestVersion + 1,
            versionId = "${artifactId}_v${detail.artifact.latestVersion + 1}",
            pinned = false,
            change = "Restored v$version",
            createdAtMs = clock(),
        )
        texts[next.versionId] = texts[source.versionId].orEmpty()
        val record = detail.artifact.copy(
            latestVersion = next.version,
            latestVersionId = next.versionId,
            updatedAtMs = clock(),
            versionCount = detail.versions.size + 1,
        )
        update(ArtifactDetail(record, listOf(next) + detail.versions))
        ArtifactWrite(record, next, replayed = false)
    }

    override suspend fun loadTurnArtifacts(environmentId: String, threadId: String): HostCallResult<Map<String, List<TurnArtifactTarget>>> =
        HostCallResult.Success(
            if (threadId == PreviewArtifactFixtures.DEMO_THREAD_ID) {
                mapOf(
                    PreviewArtifactFixtures.DEMO_REPLY_ID to listOf(
                        TurnArtifactTarget("art_demoreport", "art_demoreport", "Release readiness report", 3),
                        TurnArtifactTarget("art_demoflow", "art_demoflow", "Pairing flow", 1),
                    ),
                )
            } else {
                emptyMap()
            },
        )

    override suspend fun loadThreadImage(environmentId: String, threadId: String?, source: String): HostCallResult<HostMediaPayload> =
        HostCallResult.Success(HostMediaPayload(source.substringAfterLast('/').ifBlank { "image.png" }, "image/png", demoPng()))

    override suspend fun loadThreadAttachment(environmentId: String, threadId: String?, attachmentId: String): HostCallResult<HostMediaPayload> =
        if (attachmentId.startsWith("img")) {
            HostCallResult.Success(HostMediaPayload("$attachmentId.png", "image/png", demoPng()))
        } else {
            HostCallResult.Success(HostMediaPayload("build-notes.md", "text/markdown", PreviewArtifactFixtures.ATTACHMENT_TEXT.toByteArray()))
        }

    private inline fun <T> machine(environmentId: String, read: () -> T?): HostCallResult<T> {
        if (observeEnvironmentLink(environmentId).value != EnvironmentLinkPhase.CONNECTED) {
            return HostCallResult.Failure(HostCallError(code = HostCallError.NOT_CONNECTED))
        }
        val value = read() ?: return HostCallResult.Failure(HostCallError(code = "artifact_not_found", message = "Artifact not found."))
        return HostCallResult.Success(value)
    }

    private fun update(detail: ArtifactDetail): ArtifactDetail {
        artifacts[detail.artifact.artifactId] = detail
        return detail
    }

    private fun demoPng(): ByteArray {
        val bitmap = Bitmap.createBitmap(480, 300, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(bitmap)
        canvas.drawColor(0xFFE8EAEE.toInt())
        val paint = Paint(Paint.ANTI_ALIAS_FLAG)
        val bars = listOf(0.35f, 0.62f, 0.48f, 0.81f, 0.7f)
        bars.forEachIndexed { index, value ->
            paint.color = if (index == 3) 0xFF115EA6.toInt() else 0xFF555E6B.toInt()
            val left = 40f + index * 84f
            canvas.drawRoundRect(left, 260f - value * 220f, left + 56f, 260f, 8f, 8f, paint)
        }
        return ByteArrayOutputStream().use { out ->
            bitmap.compress(Bitmap.CompressFormat.PNG, 100, out)
            out.toByteArray()
        }
    }

    private class MemoryKeyValueStore : ArtifactKeyValueStore {
        private val values = linkedMapOf<String, String>()
        override fun read(key: String): String? = values[key]
        override fun write(key: String, value: String) { values[key] = value }
        override fun remove(key: String) { values.remove(key) }
        override fun keys(prefix: String): List<String> = values.keys.filter { it.startsWith(prefix) }
    }

    companion object {
        /** 2026-12-18 09:30 UTC, so captures are stable. */
        const val DEMO_NOW_MS: Long = 1_797_586_200_000L
        private val PREVIEW_MACHINES = setOf("host-mac-lan", "host-cc03-ts", "host-cloud-pen")
    }
}
