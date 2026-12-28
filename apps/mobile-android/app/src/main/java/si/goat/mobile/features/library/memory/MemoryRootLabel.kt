package si.goat.mobile.features.library.memory

import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.saveable.Saver
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.snapshots.SnapshotStateMap

private val HOME_FOLDER = Regex("""^(?:/Users/[^/]+|/home/[^/]+|/root|[A-Za-z]:\\Users\\[^\\]+)(?=[/\\]|$)""")

/** The memory folder as a person writes it: "~" for the home folder of the computer. */
internal fun memoryRootLabel(path: String): String = path.trim().replaceFirst(HOME_FOLDER, "~")

internal val memoryRootsSaver: Saver<SnapshotStateMap<String, String>, Any> = listSaver(
    save = { roots -> roots.flatMap { listOf(it.key, it.value) } },
    restore = { saved -> mutableStateMapOf<String, String>().apply { saved.chunked(2).filter { it.size == 2 }.forEach { (id, root) -> put(id, root) } } },
)
