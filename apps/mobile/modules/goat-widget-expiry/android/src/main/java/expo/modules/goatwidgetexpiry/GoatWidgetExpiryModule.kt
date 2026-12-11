package expo.modules.goatwidgetexpiry

import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import java.util.concurrent.Executors

class GoatWidgetExpiryModule : Module() {
  // SharedPreferences and AlarmManager (a binder call) stay off the JS thread; one thread keeps each widget's schedules
  // in the order JS sent them.
  private val executor = Executors.newSingleThreadExecutor()

  override fun definition() = ModuleDefinition {
    Name("GoatWidgetExpiry")
    Function("schedule") { name: String, deadlines: List<Double> ->
      val context = appContext.reactContext ?: return@Function
      val values = deadlines.map { it.toLong() }.toLongArray()
      // After OnDestroy (a reload) the executor takes no work; the next module instance schedules again.
      if (executor.isShutdown) return@Function
      executor.execute {
        WidgetExpiryReceiver.schedule(context.applicationContext, name, values)
      }
    }
    OnDestroy { executor.shutdown() }
  }
}
