package expo.modules.goatnativecontrols

import android.content.Intent
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.text.format.DateFormat
import android.view.Window
import android.view.WindowManager
import androidx.core.content.FileProvider
import androidx.core.view.WindowCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.ProcessLifecycleOwner
import expo.modules.kotlin.Promise
import expo.modules.kotlin.functions.Queues
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import java.io.File
import java.net.URI

class GoatNativeControlsModule : Module() {
  // PRD Part 12 P12-15: the process lifecycle drives NativeSuspension, which closes the conversation cache whenever the
  // app leaves the foreground. ProcessLifecycleOwner calls on the main thread and replays the current state to a new
  // observer; NativeSuspension only records the state there and runs the participants on its own thread.
  private val mainHandler = Handler(Looper.getMainLooper())
  private val suspensionObserver = LifecycleEventObserver { _, event ->
    when (event) {
      Lifecycle.Event.ON_START -> NativeSuspension.shared.willEnterForeground()
      Lifecycle.Event.ON_RESUME -> NativeSuspension.shared.didBecomeActive()
      Lifecycle.Event.ON_PAUSE -> NativeSuspension.shared.willResignActive()
      Lifecycle.Event.ON_STOP -> NativeSuspension.shared.didEnterBackground()
      else -> Unit
    }
  }
  @Volatile private var destroyed = false
  private var filePreviewPromise: Promise? = null
  private val secureWindow = SecureWindowFlag()

  @Suppress("TooGenericExceptionCaught") // Clear the pending promise before rethrowing.
  override fun definition() = ModuleDefinition {
    Name("GoatNativeControls")

    OnCreate {
      mainHandler.post { if (!destroyed) ProcessLifecycleOwner.get().lifecycle.addObserver(suspensionObserver) }
    }
    OnDestroy {
      destroyed = true
      mainHandler.post { ProcessLifecycleOwner.get().lifecycle.removeObserver(suspensionObserver) }
    }

    AsyncFunction("setSecureWindow") { active: Boolean, promise: Promise ->
      val activity = appContext.currentActivity
      if (activity?.window == null) {
        promise.reject("ERR_NO_ACTIVITY", "The app is not active.", null)
        return@AsyncFunction
      }
      if (active) secureWindow.set(activity) else secureWindow.clearAfterMaskedFrame(activity)
      promise.resolve(null)
    }.runOnQueue(Queues.MAIN)

    // A clear that waited out a pause restarts once React Native mounts again.
    OnActivityEntersForeground { appContext.currentActivity?.let(secureWindow::onResumed) }

    // A pasted pairing link that paired comes off the clipboard if it is still there (ConsumedClipboard).
    AsyncFunction("clearClipboardIfText") { expected: String ->
      val context = appContext.reactContext ?: return@AsyncFunction false
      ConsumedClipboard.clearIfText(context, expected)
    }.runOnQueue(Queues.MAIN)

    // React Native sets this once, at launch, from the system theme rather than the app's.
    AsyncFunction("setNavigationBarStyle") { light: Boolean ->
      val window = appContext.currentActivity?.window ?: return@AsyncFunction
      applyNavigationBarStyle(window, light)
    }.runOnQueue(Queues.MAIN)

    Function("is24HourFormat") {
      val context = appContext.reactContext ?: error("The app is not active.")
      DateFormat.is24HourFormat(context)
    }

    AsyncFunction("openFile") { uri: String, mimeType: String, promise: Promise ->
      check(filePreviewPromise == null) { "A document viewer is already open." }
      val activity = appContext.currentActivity ?: error("The app is not active.")
      val file = File(URI(uri)).canonicalFile
      require(file.isFile) { "The file is no longer available." }
      val contentUri = FileProvider.getUriForFile(
        activity,
        "${activity.packageName}.FileSystemFileProvider",
        file
      )
      val intent = Intent(Intent.ACTION_VIEW).apply {
        setDataAndType(contentUri, mimeType)
        addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
      }
      filePreviewPromise = promise
      try {
        activity.startActivityForResult(intent, 7343)
      } catch (error: Exception) {
        filePreviewPromise = null
        throw error
      }
    }

    OnActivityResult { _, (requestCode) ->
      if (requestCode == 7343) {
        filePreviewPromise?.resolve(null)
        filePreviewPromise = null
      }
    }

    Function("getShowcasePairingUrl") {
      appContext.currentActivity?.intent?.getStringExtra("showcasePairingUrl")
    }

    Function("getShowcaseScene") {
      val storedScene = appContext.reactContext
        ?.filesDir
        ?.resolve("goat-showcase-scene")
        ?.takeIf { it.isFile }
        ?.readText()
        ?.trim()
        ?.takeIf { it.isNotEmpty() }
      storedScene ?: appContext.currentActivity?.intent?.getStringExtra("showcaseScene")
    }

    // The palette is fixed for the whole capture, so it only ever arrives as a
    // launch extra — unlike the scene, which the runner rewrites in place.
    Function("getShowcaseTheme") {
      appContext.currentActivity?.intent?.getStringExtra("showcaseTheme")
    }

    Function("prepareShowcaseCapture") {
      // Android app data is cleared by the host runner before launch.
    }

    Function("markShowcaseReady") { scene: String ->
      appContext.reactContext
        ?.filesDir
        ?.resolve("goat-showcase-ready")
        ?.writeText(scene)
    }
  }
}

internal const val RECESSED_LIGHT_NAV_BAR_COLOR = 0xFFF1F2F4.toInt()
internal const val RECESSED_DARK_NAV_BAR_COLOR = 0xFF0B0B0D.toInt()

internal data class NavigationBarStyleSpec(
  val enforceContrast: Boolean?,
  /** Maps directly to `WindowInsetsControllerCompat.isAppearanceLightNavigationBars` (true = light bar with dark icons). */
  val lightNavigationBar: Boolean,
  val backgroundColor: Int?,
)

internal fun resolveNavigationBarStyle(light: Boolean, sdkInt: Int): NavigationBarStyleSpec =
  when {
    sdkInt >= Build.VERSION_CODES.Q -> NavigationBarStyleSpec(
      enforceContrast = false,
      lightNavigationBar = light,
      backgroundColor = null,
    )
    sdkInt >= Build.VERSION_CODES.O -> NavigationBarStyleSpec(
      enforceContrast = null,
      lightNavigationBar = light,
      backgroundColor = if (light) RECESSED_LIGHT_NAV_BAR_COLOR else RECESSED_DARK_NAV_BAR_COLOR,
    )
    else -> NavigationBarStyleSpec(
      // API 24-25 cannot render dark system nav icons; keep a dark Recessed Precision bar so always-light icons stay legible.
      enforceContrast = null,
      lightNavigationBar = false,
      backgroundColor = RECESSED_DARK_NAV_BAR_COLOR,
    )
  }

internal fun applyNavigationBarStyle(
  window: Window,
  light: Boolean,
  sdkInt: Int = Build.VERSION.SDK_INT,
) {
  val spec = resolveNavigationBarStyle(light, sdkInt)
  if (spec.enforceContrast != null && sdkInt >= Build.VERSION_CODES.Q) {
    window.isNavigationBarContrastEnforced = spec.enforceContrast
  }
  if (spec.backgroundColor != null) {
    @Suppress("DEPRECATION")
    window.clearFlags(WindowManager.LayoutParams.FLAG_TRANSLUCENT_NAVIGATION)
    window.addFlags(WindowManager.LayoutParams.FLAG_DRAWS_SYSTEM_BAR_BACKGROUNDS)
    @Suppress("DEPRECATION")
    window.navigationBarColor = spec.backgroundColor
  }
  val controller = WindowCompat.getInsetsController(window, window.decorView)
  controller.isAppearanceLightNavigationBars = spec.lightNavigationBar
}
