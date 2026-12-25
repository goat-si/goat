package si.goat.mobile.designsystem.components

import androidx.activity.compose.LocalOnBackPressedDispatcherOwner
import androidx.activity.findViewTreeOnBackPressedDispatcherOwner
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.platform.LocalView

/**
 * Lets every BackHandler in [content] hear system Back while a sheet is open.
 *
 * A sheet is a window of its own, and the system gives Back to that window. The page below hands its own Back down to
 * all it shows (GoatBackRouter), so without this a BackHandler in the sheet waits for a Back that never reaches the page.
 */
@Composable
internal fun GoatSheetBack(content: @Composable () -> Unit) {
    val sheetBack = LocalView.current.findViewTreeOnBackPressedDispatcherOwner() ?: LocalOnBackPressedDispatcherOwner.current
    if (sheetBack == null) content() else CompositionLocalProvider(LocalOnBackPressedDispatcherOwner provides sheetBack, content)
}
