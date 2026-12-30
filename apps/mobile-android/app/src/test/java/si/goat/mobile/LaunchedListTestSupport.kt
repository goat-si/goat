package si.goat.mobile

import android.content.Context
import android.content.ContextWrapper
import android.content.res.Configuration
import androidx.test.core.app.ApplicationProvider
import java.io.File
import java.nio.file.Files
import java.util.Locale
import org.robolectric.RuntimeEnvironment
import si.goat.mobile.core.ffi.RustGroupSummaryPart
import si.goat.mobile.features.threads.launched.groupSummaryText
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadListV2PartitionResult

/** The line under a coordinator as a person reads it. */
internal fun ThreadListV2Entry.LaunchGroupRow.words(language: String = "en"): String = parts.words(language)

internal fun List<RustGroupSummaryPart>.words(language: String = "en"): String {
    val app = RuntimeEnvironment.getApplication()
    val configuration = Configuration(app.resources.configuration).apply { setLocale(Locale.forLanguageTag(language)) }
    return groupSummaryText(app.createConfigurationContext(configuration).resources, this)
}

/** The threads behind the line of a coordinator, by id. */
internal fun ThreadListV2PartitionResult.startedBy(coordinatorId: String): List<String> = groups[coordinatorId]?.childIds.orEmpty()

/** One vault folder per process: the Rust library keeps the first it gets, and Robolectric gives every test another. */
internal fun oneVaultContext(): Context = object : ContextWrapper(ApplicationProvider.getApplicationContext<Context>()) {
    override fun getNoBackupFilesDir(): File = vaultDir
}

private val vaultDir: File by lazy {
    Files.createTempDirectory("goat2-test-vault").toFile().also { dir -> Runtime.getRuntime().addShutdownHook(Thread { dir.deleteRecursively() }) }
}
