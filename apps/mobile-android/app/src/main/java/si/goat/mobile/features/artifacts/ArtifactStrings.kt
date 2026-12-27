package si.goat.mobile.features.artifacts

import android.content.res.Resources
import si.goat.mobile.R

/**
 * Localized copy provider for non-composable artifact models and mutations.
 * Production code uses [ResourcesArtifactStrings]; JVM tests can supply a Robolectric
 * [ResourcesArtifactStrings] or a fake implementation.
 */
interface ArtifactStrings {
    fun kindHtml(): String
    fun kindMarkdown(): String
    fun kindSvg(): String
    fun kindMermaid(): String
    fun kindChart(): String
    fun kindCode(): String
    fun sourceLive(): String
    fun sourceCached(): String
    fun sourceCachedAt(formattedTime: String): String
    fun sourceUnavailable(): String
    fun rowSubtitle(version: Int, kindLabel: String, sourceLabel: String): String
    fun versionOf(version: Int, versionCount: Int): String
    fun latest(): String
    fun versionSummary(versionOf: String, machineLabel: String): String
    fun versionSummaryLatest(versionOf: String, latest: String, machineLabel: String): String
    fun versionDetail(version: Int, change: String, formattedDate: String): String
    fun versionChange(change: ArtifactVersionChange): String
    fun deleteConfirm(title: String, versionCount: Int): String
    fun pinLimitError(maxPinned: Int): String
    fun pinLimitNote(maxPinned: Int): String
    fun pinOfflineNote(machineLabel: String): String
    fun pinChangeFailed(): String
    fun renameFailed(): String
    fun starChangeFailed(): String
    fun deletedNotice(): String
    fun deleteFailed(): String
    fun versionsLoadFailed(): String
    fun versionConflict(): String
    fun restoreFailed(): String
}

class ResourcesArtifactStrings(private val res: Resources) : ArtifactStrings {
    override fun kindHtml(): String = res.getString(R.string.artifacts_kind_html)
    override fun kindMarkdown(): String = res.getString(R.string.artifacts_kind_markdown)
    override fun kindSvg(): String = res.getString(R.string.artifacts_kind_svg)
    override fun kindMermaid(): String = res.getString(R.string.artifacts_kind_mermaid)
    override fun kindChart(): String = res.getString(R.string.artifacts_kind_chart)
    override fun kindCode(): String = res.getString(R.string.artifacts_kind_code)
    override fun sourceLive(): String = res.getString(R.string.rich_badge_live)
    override fun sourceCached(): String = res.getString(R.string.artifacts_source_cached)
    override fun sourceCachedAt(formattedTime: String): String =
        res.getString(R.string.usage_cached_copy_time, formattedTime)

    override fun sourceUnavailable(): String = res.getString(R.string.artifacts_source_unavailable)
    override fun rowSubtitle(version: Int, kindLabel: String, sourceLabel: String): String =
        res.getString(R.string.artifacts_row_subtitle, version, kindLabel, sourceLabel)

    override fun versionOf(version: Int, versionCount: Int): String =
        res.getString(R.string.artifacts_version_of, version, versionCount)

    override fun latest(): String = res.getString(R.string.threads_latest)
    override fun versionSummary(versionOf: String, machineLabel: String): String =
        res.getString(R.string.artifacts_version_summary, versionOf, machineLabel)

    override fun versionSummaryLatest(versionOf: String, latest: String, machineLabel: String): String =
        res.getString(R.string.artifacts_version_summary_latest, versionOf, latest, machineLabel)

    override fun versionDetail(version: Int, change: String, formattedDate: String): String =
        res.getString(R.string.artifacts_version_detail, version, change, formattedDate)

    override fun versionChange(change: ArtifactVersionChange): String = res.getString(
        when (change) {
            ArtifactVersionChange.CREATE -> R.string.artifacts_change_create
            ArtifactVersionChange.PATCH -> R.string.artifacts_change_patch
            ArtifactVersionChange.REPLACE -> R.string.artifacts_change_replace
            ArtifactVersionChange.RESTORE -> R.string.artifacts_change_restore
            ArtifactVersionChange.UPDATE -> R.string.artifacts_change_update
            ArtifactVersionChange.RENAME -> R.string.artifacts_change_rename
            ArtifactVersionChange.OTHER -> R.string.artifacts_change_other
        },
    )

    override fun deleteConfirm(title: String, versionCount: Int): String =
        res.getString(R.string.diagnostics_delete_versions_confirm, title, versionCount)

    override fun pinLimitError(maxPinned: Int): String =
        res.getString(R.string.artifacts_pin_limit_error, maxPinned)

    override fun pinLimitNote(maxPinned: Int): String =
        res.getString(R.string.artifacts_pin_limit_note, maxPinned)

    override fun pinOfflineNote(machineLabel: String): String =
        res.getString(R.string.artifacts_pin_offline_note, machineLabel)

    override fun pinChangeFailed(): String = res.getString(R.string.artifacts_pin_change_failed)
    override fun renameFailed(): String = res.getString(R.string.artifacts_rename_failed)
    override fun starChangeFailed(): String = res.getString(R.string.artifacts_star_change_failed)
    override fun deletedNotice(): String = res.getString(R.string.artifacts_deleted_notice)
    override fun deleteFailed(): String = res.getString(R.string.artifacts_delete_failed)
    override fun versionsLoadFailed(): String = res.getString(R.string.artifacts_versions_load_failed)
    override fun versionConflict(): String = res.getString(R.string.artifacts_version_conflict)
    override fun restoreFailed(): String = res.getString(R.string.artifacts_restore_failed)
}
