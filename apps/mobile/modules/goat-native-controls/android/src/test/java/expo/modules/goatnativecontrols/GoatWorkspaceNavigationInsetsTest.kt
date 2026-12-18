package expo.modules.goatnativecontrols

import android.app.Activity
import android.view.View
import android.widget.FrameLayout
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.ui.platform.ComposeView
import androidx.core.graphics.Insets
import androidx.core.view.ViewCompat
import androidx.core.view.ViewGroupCompat
import androidx.core.view.WindowInsetsCompat
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28])
class GoatWorkspaceNavigationInsetsTest {
  @Test
  fun workspaceNavigationComposeViewExplicitlyDisablesWindowInsetConsumption() {
    val activity = Robolectric.buildActivity(Activity::class.java).create().get()
    val composeView = ComposeView(activity)

    // Flip to true first to prove configureWorkspaceNavigationComposeView explicitly sets false
    // rather than relying on Compose Foundation 1.9+'s default.
    composeView.consumeWindowInsets = true
    configureWorkspaceNavigationComposeView(composeView)

    assertFalse(composeView.consumeWindowInsets)
  }

  @Test
  fun installCompatInsetsDispatchPreservesSiblingInsetsOnApi28WhenChildReturnsConsumed() {
    val activity = Robolectric.buildActivity(Activity::class.java).create().get()
    val systemInsets = WindowInsetsCompat.Builder()
      .setInsets(WindowInsetsCompat.Type.systemBars(), Insets.of(0, 48, 0, 96))
      .build()
      .toWindowInsets()!!

    // Control without compat dispatch: first child consuming insets starves sibling on API 28.
    val controlRoot = FrameLayout(activity)
    val controlConsumingChild = View(activity)
    val controlSibling = View(activity)
    var controlSiblingBottom: Int? = null
    ViewCompat.setOnApplyWindowInsetsListener(controlConsumingChild) { _, _ ->
      WindowInsetsCompat.CONSUMED
    }
    ViewCompat.setOnApplyWindowInsetsListener(controlSibling) { _, insets ->
      controlSiblingBottom = insets.getInsets(WindowInsetsCompat.Type.systemBars()).bottom
      insets
    }
    controlRoot.addView(controlConsumingChild)
    controlRoot.addView(controlSibling)
    controlRoot.dispatchApplyWindowInsets(systemInsets)
    assertNull(controlSiblingBottom)

    // Treatment with ViewGroupCompat.installCompatInsetsDispatch: sibling still receives insets.
    val compatRoot = FrameLayout(activity)
    val compatConsumingChild = View(activity)
    val compatSibling = View(activity)
    var compatSiblingBottom: Int? = null
    ViewGroupCompat.installCompatInsetsDispatch(compatRoot)
    ViewCompat.setOnApplyWindowInsetsListener(compatConsumingChild) { _, _ ->
      WindowInsetsCompat.CONSUMED
    }
    ViewCompat.setOnApplyWindowInsetsListener(compatSibling) { _, insets ->
      compatSiblingBottom = insets.getInsets(WindowInsetsCompat.Type.systemBars()).bottom
      insets
    }
    compatRoot.addView(compatConsumingChild)
    compatRoot.addView(compatSibling)
    compatRoot.dispatchApplyWindowInsets(systemInsets)
    assertEquals(96, compatSiblingBottom)
  }
}
