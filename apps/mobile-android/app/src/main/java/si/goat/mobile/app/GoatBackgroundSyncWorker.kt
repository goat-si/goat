package si.goat.mobile.app

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.app.job.JobInfo
import android.app.job.JobParameters
import android.app.job.JobScheduler
import android.app.job.JobService
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import androidx.core.content.ContextCompat
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import si.goat.mobile.R
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.push.PhoneAlertPoster
import si.goat.mobile.features.usage.widget.AgentActivityWidgetProvider
import si.goat.mobile.features.usage.widget.SubscriptionUsageWidgetProvider

/** Outcome of one bounded periodic background sync pass (`U-P0-14`). */
enum class BackgroundSyncOutcome {
    SUCCESS,
    RETRY,
    TIMED_OUT,
    SKIPPED,
}

/**
 * Bounded periodic background sync worker built on Android's native [JobService] + [JobScheduler]
 * and `kotlinx.coroutines` (`U-P0-14`) so it requires zero extra Gradle dependencies beyond the
 * declared `kotlinx-coroutines-android` runtime while remaining battery- and Doze-friendly.
 */
class GoatBackgroundSyncWorker : JobService() {

    private class ActiveRun(
        val job: Job,
        val stoppedBySystem: AtomicBoolean = AtomicBoolean(false),
    )

    private val workerScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val activeRun = AtomicReference<ActiveRun?>(null)
    internal var jobFinishedCallback: ((JobParameters, Boolean) -> Unit)? = null

    override fun onStartJob(params: JobParameters?): Boolean {
        if (params == null) return false
        val appContext = applicationContext
        activeRun.getAndSet(null)?.let { previous ->
            previous.stoppedBySystem.set(true)
            previous.job.cancel()
        }
        val stopped = AtomicBoolean(false)
        lateinit var currentRun: ActiveRun
        val launched = workerScope.launch(start = CoroutineStart.LAZY) {
            var needsReschedule = false
            try {
                val outcome = executeBoundedSync(
                    context = appContext,
                    deadlineMs = GoatBackgroundSyncScheduler.SYNC_DEADLINE_MS,
                    nowEpochMs = System.currentTimeMillis(),
                )
                needsReschedule = outcome == BackgroundSyncOutcome.RETRY ||
                    outcome == BackgroundSyncOutcome.TIMED_OUT
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Throwable) {
                GoatCoreLog.w("GoatBackgroundSyncWorker sync failed: ${error::class.simpleName}")
                needsReschedule = true
            } finally {
                activeRun.compareAndSet(currentRun, null)
                if (!stopped.get()) {
                    runCatching {
                        val callback = jobFinishedCallback
                        if (callback != null) callback(params, needsReschedule) else jobFinished(params, needsReschedule)
                    }
                }
            }
        }
        currentRun = ActiveRun(launched, stopped)
        activeRun.set(currentRun)
        launched.start()
        return true
    }

    override fun onStopJob(params: JobParameters?): Boolean {
        val running = activeRun.getAndSet(null) ?: return false
        running.stoppedBySystem.set(true)
        val wasActive = running.job.isActive
        running.job.cancel()
        return wasActive
    }

    override fun onDestroy() {
        activeRun.getAndSet(null)?.let { running ->
            running.stoppedBySystem.set(true)
            running.job.cancel()
        }
        workerScope.cancel()
        super.onDestroy()
    }

    companion object {
        /** Overridable background sync delegate for deterministic unit testing. */
        @Volatile
        internal var syncHandler: (suspend (Context, Long) -> BackgroundSyncOutcome)? = null

        internal suspend fun executeBoundedSync(
            context: Context,
            deadlineMs: Long = GoatBackgroundSyncScheduler.SYNC_DEADLINE_MS,
            nowEpochMs: Long = System.currentTimeMillis(),
            dispatcher: CoroutineDispatcher = Dispatchers.IO,
        ): BackgroundSyncOutcome {
            val boundedMs = deadlineMs.coerceIn(100L, GoatBackgroundSyncScheduler.MAX_SYNC_DEADLINE_MS)
            val result = withTimeoutOrNull(boundedMs) {
                kotlinx.coroutines.withContext(dispatcher) {
                    val custom = syncHandler
                    if (custom != null) {
                        custom(context, nowEpochMs)
                    } else {
                        runDefaultBackgroundSync(context, nowEpochMs)
                    }
                }
            }
            return result ?: BackgroundSyncOutcome.TIMED_OUT
        }

        internal fun runDefaultBackgroundSync(
            context: Context,
            nowEpochMs: Long = System.currentTimeMillis(),
        ): BackgroundSyncOutcome {
            val appContext = context.applicationContext
            runCatching { PhoneAlertPoster.ensureNotificationChannels(appContext) }
            runCatching { SubscriptionUsageWidgetProvider.requestUpdate(appContext, nowEpochMs) }
            // Also reconciles/cancels stale ongoing Live Update notifications even with zero widgets installed.
            runCatching { AgentActivityWidgetProvider.requestUpdate(appContext, nowEpochMs) }
            val app = appContext as? GoatNativeApplication
            if (app != null && !app.isCutoverAllowedSync) {
                return BackgroundSyncOutcome.SKIPPED
            }
            return BackgroundSyncOutcome.SUCCESS
        }
    }
}

/**
 * Schedules and manages bounded, idempotent periodic background sync jobs via Android
 * [JobScheduler] (`U-P0-14`). Honors Android's 15-minute minimum periodic interval, requires
 * network connectivity, defers when battery is low on API 26+, and persists across reboots when
 * `RECEIVE_BOOT_COMPLETED` is granted.
 */
object GoatBackgroundSyncScheduler {
    const val JOB_ID_PERIODIC_SYNC: Int = 0x60A7_0014
    const val DEFAULT_PERIODIC_INTERVAL_MS: Long = 15L * 60_000L
    const val DEFAULT_PERIODIC_FLEX_MS: Long = 5L * 60_000L
    const val SYNC_DEADLINE_MS: Long = 15_000L
    const val MAX_SYNC_DEADLINE_MS: Long = 60_000L
    const val MIN_RESCHEDULE_COOLDOWN_MS: Long = 60_000L

    fun schedulePeriodicSync(
        context: Context,
        intervalMs: Long = DEFAULT_PERIODIC_INTERVAL_MS,
        flexMs: Long = DEFAULT_PERIODIC_FLEX_MS,
        forceReschedule: Boolean = false,
    ): Boolean {
        val appContext = context.applicationContext
        val scheduler = runCatching {
            appContext.getSystemService(Context.JOB_SCHEDULER_SERVICE) as? JobScheduler
        }.getOrNull() ?: return false

        val minPeriod = JobInfo.getMinPeriodMillis().coerceAtLeast(DEFAULT_PERIODIC_INTERVAL_MS)
        val clampedInterval = intervalMs.coerceAtLeast(minPeriod)
        val minFlex = JobInfo.getMinFlexMillis().coerceAtLeast(DEFAULT_PERIODIC_FLEX_MS)
        val clampedFlex = flexMs.coerceIn(minFlex, clampedInterval)

        if (!forceReschedule) {
            val existing = runCatching { scheduler.getPendingJob(JOB_ID_PERIODIC_SYNC) }.getOrNull()
            if (existing != null && existing.intervalMillis == clampedInterval) {
                return true
            }
        }

        val component = ComponentName(appContext, GoatBackgroundSyncWorker::class.java)
        val canPersist = ContextCompat.checkSelfPermission(
            appContext,
            Manifest.permission.RECEIVE_BOOT_COMPLETED,
        ) == PackageManager.PERMISSION_GRANTED

        val builder = JobInfo.Builder(JOB_ID_PERIODIC_SYNC, component)
            .setRequiredNetworkType(JobInfo.NETWORK_TYPE_ANY)
            .setPeriodic(clampedInterval, clampedFlex)
            .setPersisted(canPersist)

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            builder.setRequiresBatteryNotLow(true)
        }

        return runCatching { scheduler.schedule(builder.build()) == JobScheduler.RESULT_SUCCESS }
            .getOrDefault(false)
    }

    fun isPeriodicSyncScheduled(context: Context): Boolean {
        val appContext = context.applicationContext
        val scheduler = runCatching {
            appContext.getSystemService(Context.JOB_SCHEDULER_SERVICE) as? JobScheduler
        }.getOrNull() ?: return false
        return runCatching { scheduler.getPendingJob(JOB_ID_PERIODIC_SYNC) != null }.getOrDefault(false)
    }

    fun cancelPeriodicSync(context: Context) {
        val appContext = context.applicationContext
        val scheduler = runCatching {
            appContext.getSystemService(Context.JOB_SCHEDULER_SERVICE) as? JobScheduler
        }.getOrNull() ?: return
        runCatching { scheduler.cancel(JOB_ID_PERIODIC_SYNC) }
    }
}

/**
 * Android 14+ (`foregroundServiceType="microphone"`) foreground service that keeps an active
 * Live Voice V2 session alive across background transitions (`U-P0-9`).
 *
 * Refuses to enter foreground without `RECORD_AUDIO` permission so Android 14+ never throws
 * `SecurityException`, uses `VISIBILITY_PRIVATE` with generic lock-screen text, and shuts down
 * cleanly on [ACTION_STOP].
 */
class LiveVoiceForegroundService : Service() {

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            running.set(false)
            stopForegroundCompat()
            stopSelf()
            return START_NOT_STICKY
        }
        if (!hasRecordAudioPermission(this)) {
            running.set(false)
            stopSelf()
            return START_NOT_STICKY
        }
        val sessionLabel = intent?.getStringExtra(EXTRA_SESSION_LABEL)?.trim()
            ?.takeIf { it.isNotEmpty() }
            ?: "Live Voice session active"
        val notification = buildNotification(this, sessionLabel)
        val started = runCatching {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                startForeground(
                    NOTIFICATION_ID,
                    notification,
                    ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE,
                )
            } else {
                startForeground(NOTIFICATION_ID, notification)
            }
            true
        }.getOrDefault(false)
        if (!started) {
            running.set(false)
            stopSelf()
            return START_NOT_STICKY
        }
        running.set(true)
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        running.set(false)
        stopForegroundCompat()
        super.onDestroy()
    }

    private fun stopForegroundCompat() {
        runCatching {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
                stopForeground(STOP_FOREGROUND_REMOVE)
            } else {
                @Suppress("DEPRECATION")
                stopForeground(true)
            }
        }
    }

    companion object {
        const val CHANNEL_LIVE_VOICE: String = "live_voice_session"
        const val NOTIFICATION_ID: Int = 0x60A7_0901
        const val ACTION_START: String = "si.goat.mobile.action.LIVE_VOICE_FGS_START"
        const val ACTION_STOP: String = "si.goat.mobile.action.LIVE_VOICE_FGS_STOP"
        const val EXTRA_SESSION_LABEL: String = "sessionLabel"
        private const val REQUEST_CODE_OPEN: Int = 0x60A7_0902
        private const val REQUEST_CODE_STOP: Int = 0x60A7_0903

        private val running = AtomicBoolean(false)

        val isRunning: Boolean
            get() = running.get()

        fun hasRecordAudioPermission(context: Context): Boolean =
            runCatching {
                ContextCompat.checkSelfPermission(context, Manifest.permission.RECORD_AUDIO) ==
                    PackageManager.PERMISSION_GRANTED
            }.getOrDefault(false)

        fun start(context: Context, sessionLabel: String? = null): Boolean {
            if (!hasRecordAudioPermission(context)) return false
            val appContext = context.applicationContext
            val intent = Intent(appContext, LiveVoiceForegroundService::class.java).apply {
                action = ACTION_START
                sessionLabel?.trim()?.takeIf(String::isNotEmpty)?.let { putExtra(EXTRA_SESSION_LABEL, it) }
            }
            return runCatching {
                ContextCompat.startForegroundService(appContext, intent)
                true
            }.getOrDefault(false)
        }

        fun stop(context: Context) {
            val appContext = context.applicationContext
            running.set(false)
            runCatching {
                appContext.stopService(Intent(appContext, LiveVoiceForegroundService::class.java))
            }
        }

        internal fun ensureChannel(context: Context) {
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
            val manager = context.getSystemService(NotificationManager::class.java) ?: return
            val channel = NotificationChannel(
                CHANNEL_LIVE_VOICE,
                "Live Voice",
                NotificationManager.IMPORTANCE_LOW,
            ).apply {
                description = "Active microphone audio session for GOAT Live Voice."
                setShowBadge(false)
            }
            manager.createNotificationChannel(channel)
        }

        internal fun buildNotification(context: Context, sessionLabel: String): Notification {
            ensureChannel(context)
            val openIntent = Intent(context, MainActivity::class.java).apply {
                action = Intent.ACTION_MAIN
                addCategory(Intent.CATEGORY_LAUNCHER)
                addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP)
            }
            val openPending = PendingIntent.getActivity(
                context,
                REQUEST_CODE_OPEN,
                openIntent,
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
            )
            val stopIntent = Intent(context, LiveVoiceForegroundService::class.java).apply {
                action = ACTION_STOP
            }
            val stopPending = PendingIntent.getService(
                context,
                REQUEST_CODE_STOP,
                stopIntent,
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
            )
            fun baseBuilder(): Notification.Builder =
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                    Notification.Builder(context, CHANNEL_LIVE_VOICE)
                } else {
                    @Suppress("DEPRECATION")
                    Notification.Builder(context)
                }
            val publicVersion = baseBuilder()
                .setSmallIcon(R.drawable.ic_goat_bots)
                .setContentTitle("GOAT")
                .setContentText("Live Voice session active")
                .setOngoing(true)
                .build()
            return baseBuilder()
                .setSmallIcon(R.drawable.ic_goat_bots)
                .setContentTitle("GOAT Live Voice")
                .setContentText(sessionLabel)
                .setCategory(Notification.CATEGORY_CALL)
                .setVisibility(Notification.VISIBILITY_PRIVATE)
                .setPublicVersion(publicVersion)
                .setOngoing(true)
                .setOnlyAlertOnce(true)
                .setContentIntent(openPending)
                .addAction(
                    Notification.Action.Builder(
                        null,
                        context.getString(R.string.composer_stop),
                        stopPending,
                    ).build(),
                )
                .build()
        }
    }
}
