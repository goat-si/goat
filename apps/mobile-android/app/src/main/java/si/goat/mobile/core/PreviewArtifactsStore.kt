package si.goat.mobile.core

/** Demo-only fixtures and actions for RN features/artifacts/artifactsClient.ts:68-164. */
internal class PreviewArtifactsStore : GoatArtifactsClient {
    private val fixtures = listOf(
        Triple("report", "Release report", "markdown"),
        Triple("page", "Overview", "html"),
        Triple("diagram", "Architecture", "svg"),
        Triple("flow", "Workflow", "mermaid"),
        Triple("chart", "Results", "chart_json"),
        Triple("code", "Example.kt", "code"),
    ).mapIndexed { index, (id, title, kind) ->
        val text = when (kind) {
            "html" -> "<h1>Overview</h1><p>Release notes</p>"
            "svg" -> "<svg xmlns='http://www.w3.org/2000/svg' width='120' height='60'><circle cx='30' cy='30' r='20'/></svg>"
            "mermaid" -> "graph LR\n  A --> B"
            "chart_json" -> "{\"title\":\"Results\",\"data\":[1,2,3]}"
            "code" -> "fun main() = println(\"Hello\")"
            else -> "# Release report\n\nNotes from the latest release."
        }
        val versions = if (index == 0) listOf(ArtifactVersion(2, false, text), ArtifactVersion(1, true, "# Earlier release\n\nPrevious notes.")) else listOf(ArtifactVersion(1, false, text))
        id to ArtifactDetail(ArtifactRecord(id, title, kind, versions.first().version, 1000L - index, if (index == 0) 1 else 0, versionCount = versions.size), versions)
    }.toMap()
    private val machines = mutableMapOf<String, MutableMap<String, ArtifactDetail>>()
    private fun entries(environmentId: String) = machines.getOrPut(environmentId) { fixtures.toMutableMap() }
    private fun detail(environmentId: String, id: String): ArtifactDetail = entries(environmentId)[id] ?: error("Artifact not found")
    private fun save(environmentId: String, value: ArtifactDetail): ArtifactDetail { entries(environmentId)[value.artifact.id] = value; return value }
    override suspend fun listArtifacts(environmentId: String) = entries(environmentId).values.map { it.artifact }
    override suspend fun getArtifact(environmentId: String, id: String) = detail(environmentId, id)
    override suspend fun readArtifactText(environmentId: String, id: String, version: Int) = detail(environmentId, id).versions.first { it.version == version }.text
    override suspend fun setArtifactPinned(environmentId: String, id: String, version: Int, pinned: Boolean): ArtifactDetail {
        val old = detail(environmentId, id)
        require(old.versions.any { it.version == version })
        val versions = old.versions.map { if (it.version == version) it.copy(pinned = pinned) else it }
        if (versions.count { it.pinned } > ARTIFACT_MAX_PINNED_VERSIONS) throw ArtifactPinLimitException()
        return save(environmentId, old.copy(artifact = old.artifact.copy(pinnedCount = versions.count { it.pinned }), versions = versions))
    }
    override suspend fun renameArtifact(environmentId: String, id: String, title: String): ArtifactDetail {
        val trimmed = title.trim()
        require(trimmed.isNotEmpty() && trimmed.codePointCount(0, trimmed.length) <= 200 && trimmed.none { it.code in 0..31 || it.code in 127..159 })
        val old = detail(environmentId, id)
        return save(environmentId, old.copy(artifact = old.artifact.copy(title = title.trim())))
    }
    override suspend fun setArtifactStarred(environmentId: String, id: String, starred: Boolean): ArtifactDetail {
        val old = detail(environmentId, id)
        return save(environmentId, old.copy(artifact = old.artifact.copy(starred = starred)))
    }
    override suspend fun deleteArtifact(environmentId: String, id: String, expectedVersion: Int) {
        require(detail(environmentId, id).artifact.latestVersion == expectedVersion)
        entries(environmentId).remove(id)
    }
    override suspend fun restoreArtifact(environmentId: String, id: String, version: Int, expectedVersion: Int): ArtifactDetail {
        val old = detail(environmentId, id)
        require(old.artifact.latestVersion == expectedVersion)
        val source = old.versions.first { it.version == version }
        val next = source.copy(version = expectedVersion + 1, pinned = false)
        return save(environmentId, old.copy(artifact = old.artifact.copy(latestVersion = next.version, versionCount = old.versions.size + 1), versions = listOf(next) + old.versions))
    }
}
