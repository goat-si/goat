package si.goat.mobile.ui.workspace

import androidx.compose.runtime.saveable.Saver
import si.goat.mobile.core.ArtifactRecord

/** RN features/workspace/LibraryTabScreen.tsx:511-531. */
internal data class ArtifactRoute(val environmentId: String, val machine: String, val record: ArtifactRecord, val actions: Boolean)

internal val ArtifactRouteSaver: Saver<ArtifactRoute?, List<Any>> = Saver(
    save = { route -> route?.let { value ->
        val record = value.record
        listOf(value.environmentId, value.machine, record.id, record.title, record.kind, record.latestVersion,
            record.updatedAtMs, record.pinnedCount ?: -1, record.starred, record.versionCount, value.actions)
    } },
    restore = { values ->
        ArtifactRoute(values[0] as String, values[1] as String,
            ArtifactRecord(values[2] as String, values[3] as String, values[4] as String,
                values[5] as Int, values[6] as Long, (values[7] as Int).takeIf { it >= 0 },
                values[8] as Boolean, values[9] as Int), values[10] as Boolean)
    },
)
