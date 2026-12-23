package si.goat.mobile.features.artifacts

import si.goat.mobile.core.media.ArtifactDetail
import si.goat.mobile.core.media.ArtifactRecord

/** RN `ListState` (ArtifactsBrowser.tsx:76-79). */
sealed interface ArtifactListState {
    data object Loading : ArtifactListState
    data class Error(val message: String) : ArtifactListState
    data class Ready(
        val records: List<ArtifactRecord>,
        val source: ArtifactSource,
    ) : ArtifactListState
}

/** RN `TextState` (ArtifactsBrowser.tsx:81-84). */
sealed interface ArtifactTextState {
    data object Loading : ArtifactTextState
    data class Ready(
        val text: String,
        val source: ArtifactSource,
    ) : ArtifactTextState
    data class Unavailable(val message: String?) : ArtifactTextState
}

/** RN `ViewerState` (ArtifactsBrowser.tsx:86-94). */
data class ArtifactViewerState(
    val artifact: ArtifactRecord,
    val detail: ArtifactDetail?,
    val detailSource: ArtifactSource,
    val version: Int?,
    val text: ArtifactTextState,
    val pinMessage: String?,
    val pinBusy: Boolean,
)

/** Active bottom sheet in the viewer (ArtifactsBrowser.tsx:246). */
enum class ArtifactSheet {
    MORE,
    VERSIONS,
    SHARE,
}

/** Combined state owned by [ArtifactsController] (mirrors RN `ScopedArtifacts` state hooks). */
data class ArtifactsUiState(
    val list: ArtifactListState,
    val viewer: ArtifactViewerState? = null,
    val kindFilter: String = "all",
    val pinnedIds: Set<String> = emptySet(),
    val sheet: ArtifactSheet? = null,
    val showSource: Boolean = false,
    val renameOpen: Boolean = false,
    val renameValue: String = "",
    val renameError: Boolean = false,
    val confirmDelete: Boolean = false,
    val actionBusy: Boolean = false,
    val actionError: String? = null,
    val denied: Boolean = false,
    val draft: ArtifactDraft? = null,
)
