package si.goat.mobile.core

/** RN packages/goat2-client/src/artifactPins.ts:6. */
const val ARTIFACT_MAX_PINNED_VERSIONS = 25

class ArtifactPinLimitException : IllegalStateException("pinned_version_limit_exceeded")
class ArtifactAccessDeniedException : IllegalStateException("artifact_access_denied")

/** RN features/artifacts/artifactsModel.ts:7-35. */
data class ArtifactRecord(
    val id: String,
    val title: String,
    val kind: String,
    val latestVersion: Int,
    val updatedAtMs: Long,
    val pinnedCount: Int? = null,
    val starred: Boolean = false,
    val versionCount: Int = 1,
)

data class ArtifactVersion(val version: Int, val pinned: Boolean, val text: String)
data class ArtifactDetail(val artifact: ArtifactRecord, val versions: List<ArtifactVersion>)

/** RN features/artifacts/artifactsClient.ts:68-164. Surface failures and map access denial to [ArtifactAccessDeniedException]. */
interface GoatArtifactsClient {
    suspend fun listArtifacts(environmentId: String): List<ArtifactRecord>
    suspend fun getArtifact(environmentId: String, id: String): ArtifactDetail
    suspend fun readArtifactText(environmentId: String, id: String, version: Int): String
    suspend fun setArtifactPinned(environmentId: String, id: String, version: Int, pinned: Boolean): ArtifactDetail
    suspend fun renameArtifact(environmentId: String, id: String, title: String): ArtifactDetail
    suspend fun setArtifactStarred(environmentId: String, id: String, starred: Boolean): ArtifactDetail
    suspend fun deleteArtifact(environmentId: String, id: String, expectedVersion: Int)
    suspend fun restoreArtifact(environmentId: String, id: String, version: Int, expectedVersion: Int): ArtifactDetail
}
