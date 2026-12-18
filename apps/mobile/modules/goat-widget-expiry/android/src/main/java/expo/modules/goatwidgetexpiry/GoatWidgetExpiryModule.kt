package expo.modules.goatwidgetexpiry

import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import si.goat.mobile.widgetexpiry.WidgetExpiryReceiver
import si.goat.mobile.widgetexpiry.WidgetPresenceGate
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.cancel
import java.util.concurrent.Executors

class GoatWidgetExpiryModule : Module() {
  // SharedPreferences and AlarmManager (a binder call) stay off the JS thread; one thread keeps each widget's schedules
  // in the order JS sent them.
  private val executor = Executors.newSingleThreadExecutor()
  private val moduleScope = CoroutineScope(SupervisorJob() + executor.asCoroutineDispatcher())
  private val presenceGate = WidgetPresenceGate()

  override fun definition() = ModuleDefinition {
    Name("GoatWidgetExpiry")
    Function("schedule") { name: String, deadlines: List<Double> ->
      val context = appContext.reactContext ?: return@Function
      val values = deadlines.map { it.toLong() }.toLongArray()
      // After OnDestroy (a reload) the executor takes no work; the next module instance schedules again.
      if (executor.isShutdown) return@Function
      val appContext = context.applicationContext
      executor.execute {
        WidgetExpiryReceiver.schedule(
          appContext,
          name,
          if (presenceGate.isInstalled(name) { WidgetPresenceGate.hasInstalledWidgets(appContext, it) }) {
            values
          } else {
            LongArray(0)
          },
        )
      }
    }
    AsyncFunction("hasInstalledWidgets") { name: String ->
      val context = appContext.reactContext ?: return@AsyncFunction true
      val appContext = context.applicationContext
      presenceGate.invalidate(name)
      presenceGate.isInstalled(name) { WidgetPresenceGate.hasInstalledWidgets(appContext, it) }
    }.runOnQueue(moduleScope)
    OnDestroy {
      executor.shutdown()
      moduleScope.cancel()
    }
  }
}
