package si.goat.mobile

import si.goat.mobile.testsupport.ThemedScreen
import androidx.compose.runtime.Composable
import kotlinx.coroutines.ExperimentalCoroutinesApi
import si.goat.mobile.core.media.ArtifactDetail
import si.goat.mobile.core.media.ArtifactListRead
import si.goat.mobile.core.media.ArtifactRecord
import si.goat.mobile.core.media.ArtifactText
import si.goat.mobile.core.media.ArtifactVersionRecord
import si.goat.mobile.core.media.ArtifactWrite
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallError
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.features.artifacts.ArtifactParityHost
import si.goat.mobile.features.artifacts.ArtifactSavedToWorkspace

@OptIn(ExperimentalCoroutinesApi::class)
internal object Beta25A4Support {
    data class Created(val environmentId: String, val title: String, val kind: String, val text: String, val threadId: String?)

    /** A machine with one text artifact that refuses to overwrite a version it was not told about. */
    class Host : GoatRichContentHost, ArtifactParityHost {
        val texts = mutableListOf<String>()
        val updates = mutableListOf<Pair<Int, String>>()
        val created = mutableListOf<Created>()
        var loseNextAnswer = false
        var refusal: String? = null
        var updateFailure: String? = null

        fun save(text: String) { texts += text }
        fun record(id: String = "art_1", title: String = "Notes", kind: String = "markdown") = ArtifactRecord(
            artifactId = id, title = title, kind = kind, latestVersion = texts.size.coerceAtLeast(1), latestVersionId = "v${texts.size}", updatedAtMs = 1L, createdAtMs = 1L,
        )
        private fun version(n: Int) = ArtifactVersionRecord("art_1", n, "v$n", "sha$n", 1L, pinned = false, change = "edit", createdAtMs = n.toLong())

        override suspend fun getArtifact(environmentId: String, artifactId: String): HostCallResult<ArtifactDetail> =
            HostCallResult.Success(ArtifactDetail(record(), texts.indices.reversed().map { version(it + 1) }))
        override suspend fun readArtifactText(environmentId: String, artifactId: String, version: Int): HostCallResult<ArtifactText> =
            HostCallResult.Success(ArtifactText(record(), version(version), if (artifactId == "art_1" && texts.isNotEmpty()) texts[version - 1] else created.last().text))
        override suspend fun listArtifacts(environmentId: String): HostCallResult<ArtifactListRead> =
            HostCallResult.Success(ArtifactListRead(created.mapIndexed { i, it -> record("art_${i + 1}", it.title, it.kind) }, complete = true))

        override suspend fun updateArtifact(environmentId: String, artifactId: String, expectedVersion: Int, text: String): HostCallResult<ArtifactWrite> {
            updates += expectedVersion to text
            updateFailure?.let { return HostCallResult.Failure(HostCallError(code = it)) }
            if (expectedVersion != texts.size) return HostCallResult.Failure(HostCallError(code = "version_conflict"))
            save(text)
            if (loseNextAnswer) {
                loseNextAnswer = false
                return HostCallResult.Failure(HostCallError(code = "timeout"))
            }
            return HostCallResult.Success(ArtifactWrite(record(), version(texts.size), replayed = false))
        }

        override suspend fun createArtifact(environmentId: String, title: String, kind: String, text: String, threadId: String?, projectId: String?): HostCallResult<ArtifactWrite> {
            refusal?.let { return HostCallResult.Failure(HostCallError(code = "refused", message = it)) }
            created += Created(environmentId, title, kind, text, threadId)
            if (loseNextAnswer) {
                loseNextAnswer = false
                return HostCallResult.Failure(HostCallError(code = "timeout"))
            }
            return HostCallResult.Success(ArtifactWrite(record("art_${created.size}", title, kind), version(1), replayed = false))
        }

        override suspend fun promoteArtifact(environmentId: String, threadId: String, path: String, title: String?, kind: String?): HostCallResult<ArtifactWrite> =
            error("not used")
        override suspend fun saveArtifactToWorkspace(environmentId: String, artifactId: String, version: Int, threadId: String, path: String, overwrite: Boolean): HostCallResult<ArtifactSavedToWorkspace> =
            error("not used")
    }

    class Ui(content: @Composable () -> Unit) : ThemedScreen(content, singleWindow = true)
}
