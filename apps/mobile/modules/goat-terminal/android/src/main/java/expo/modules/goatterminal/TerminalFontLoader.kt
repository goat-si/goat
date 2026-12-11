package expo.modules.goatterminal

import android.content.Context
import android.graphics.Typeface
import android.os.Handler
import android.os.Looper
import android.os.Process
import android.util.Log
import java.util.concurrent.Executor
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.ThreadPoolExecutor
import java.util.concurrent.TimeUnit

/** The four faces the terminal draws with. */
internal class TerminalTypefaces(
  val regular: Typeface,
  val bold: Typeface,
  val italic: Typeface,
  val boldItalic: Typeface,
) {
  companion object {
    /** System monospace; its bold face keeps the regular base weight, so bold italic asks for BOLD_ITALIC. */
    fun monospace(): TerminalTypefaces {
      val bold = Typeface.create(Typeface.MONOSPACE, Typeface.BOLD)
      return TerminalTypefaces(
        regular = Typeface.MONOSPACE,
        bold = bold,
        italic = Typeface.create(Typeface.MONOSPACE, Typeface.ITALIC),
        boldItalic = Typeface.create(Typeface.MONOSPACE, Typeface.BOLD_ITALIC),
      )
    }

    /**
     * Faces from the regular and bold font files. The bold file already has weight 700, and BOLD would add 300 more
     * and fake-bold it again, so its italic is derived with ITALIC only.
     */
    fun fromFiles(regular: Typeface, bold: Typeface) = TerminalTypefaces(
      regular = regular,
      bold = bold,
      italic = Typeface.create(regular, Typeface.ITALIC),
      boldItalic = Typeface.create(bold, Typeface.ITALIC),
    )
  }
}

/**
 * Loads the bundled Meslo terminal fonts (about 5 MB of .ttf) on one background thread. The first terminal opens with
 * the system monospace faces and switches when the fonts are ready; later terminals get them at once.
 */
internal object TerminalFontLoader {
  private const val TAG = "TerminalFontLoader"
  private const val REGULAR_FONT = "fonts/MesloLGS-NF-Regular.ttf"
  private const val BOLD_FONT = "fonts/MesloLGS-NF-Bold.ttf"
  private const val IDLE_THREAD_SECONDS = 5L

  @Volatile private var core: TerminalFontLoaderCore<TerminalTypefaces>? = null

  /** UI thread. Returns the faces to draw with now; onLoaded runs on the UI thread if better ones arrive later. */
  fun request(context: Context, onLoaded: (TerminalTypefaces) -> Unit): TerminalTypefaces =
    core(context).request(onLoaded)

  fun removeListener(onLoaded: (TerminalTypefaces) -> Unit) {
    core?.removeListener(onLoaded)
  }

  private fun core(context: Context): TerminalFontLoaderCore<TerminalTypefaces> {
    core?.let { return it }
    synchronized(this) {
      core?.let { return it }
      val assets = (context.applicationContext ?: context).assets
      val mainHandler = Handler(Looper.getMainLooper())
      val created = TerminalFontLoaderCore(
        fallback = TerminalTypefaces.monospace(),
        background = backgroundExecutor(),
        main = Executor { mainHandler.post(it) },
        load = {
          TerminalTypefaces.fromFiles(
            Typeface.createFromAsset(assets, REGULAR_FONT),
            Typeface.createFromAsset(assets, BOLD_FONT),
          )
        },
        onFailure = { Log.w(TAG, "bundled terminal font unavailable, using monospace", it) },
      )
      core = created
      return created
    }
  }

  // One thread at most, gone again a few seconds after the load.
  private fun backgroundExecutor(): Executor = ThreadPoolExecutor(
    0,
    1,
    IDLE_THREAD_SECONDS,
    TimeUnit.SECONDS,
    LinkedBlockingQueue(),
  ) { runnable ->
    Thread(
      {
        Process.setThreadPriority(Process.THREAD_PRIORITY_BACKGROUND)
        runnable.run()
      },
      "goat-terminal-fonts",
    ).apply { isDaemon = true }
  }
}
