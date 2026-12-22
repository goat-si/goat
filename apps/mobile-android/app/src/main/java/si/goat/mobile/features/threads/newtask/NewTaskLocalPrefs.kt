package si.goat.mobile.features.threads.newtask

import android.content.Context
import android.content.SharedPreferences
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.features.settings.SettingsLocalPrefsStore
import si.goat.mobile.features.settings.pages.SettingsControlIds

/**
 * What this phone itself remembers for New Task: the "Use last project" switch of Settings, the last project, and the
 * machine it last started work on, per computer (RN state/lastExecutionMachine.ts). None is ever written to a computer.
 */
internal object NewTaskLocalPrefs {
    private const val FILE = "goat_new_task_prefs"
    private const val LAST_MACHINE = "lastMachine:"
    private const val LAST_PROJECT_ENVIRONMENT = "lastProjectEnvironment"
    private const val LAST_PROJECT = "lastProject"
    private val lock = Any()
    private var settings: SharedPreferences? = null
    private var own: SharedPreferences? = null
    private var useLast = true
    private val _version = MutableStateFlow(0L)

    /** Changes whenever one of the values below did. */
    val version: StateFlow<Long> = _version.asStateFlow()

    // Android keeps only a weak reference to a preference listener, so this object holds it.
    private var listener: SharedPreferences.OnSharedPreferenceChangeListener? = null

    /** The app's draft runtime calls this at launch, before a screen can start a task. */
    fun attach(context: Context) = synchronized(lock) {
        val app = context.applicationContext ?: context
        val prefs = app.getSharedPreferences(SettingsLocalPrefsStore.PREFS_NAME, Context.MODE_PRIVATE)
        if (settings === prefs) return@synchronized
        settings?.unregisterOnSharedPreferenceChangeListener(listener)
        settings = prefs
        own = app.getSharedPreferences(FILE, Context.MODE_PRIVATE)
        listener = SharedPreferences.OnSharedPreferenceChangeListener { _, _ -> refresh(app) }.also(prefs::registerOnSharedPreferenceChangeListener)
        refresh(app)
    }

    private fun refresh(app: Context) {
        val saved = SettingsLocalPrefsStore { app }.snapshot().first[SettingsControlIds.THREAD_USE_LAST_PROJECT] ?: true
        synchronized(lock) { useLast = saved }
        changed()
    }

    fun useLastProject(): Boolean = synchronized(lock) { useLast }

    /** RN `lastThreadProject`: the project New thread opens again, also after a restart. */
    fun lastProject(): NewTaskProjectRef? = synchronized(lock) {
        val environment = own?.getString(LAST_PROJECT_ENVIRONMENT, null) ?: return@synchronized null
        own?.getString(LAST_PROJECT, null)?.let { NewTaskProjectRef(environment, it) }
    }

    fun rememberProject(project: NewTaskProjectRef) {
        if (lastProject() == project) return
        synchronized(lock) { own }?.edit()?.putString(LAST_PROJECT_ENVIRONMENT, project.environmentId)?.putString(LAST_PROJECT, project.projectId)?.apply()
        changed()
    }

    fun lastMachine(computer: String): String? = synchronized(lock) { own?.getString(LAST_MACHINE + computer, null) }

    fun rememberMachine(computer: String, machine: String) {
        synchronized(lock) { own }?.edit()?.putString(LAST_MACHINE + computer, machine)?.apply()
        changed()
    }

    private fun changed() = _version.update { it + 1L }
}
