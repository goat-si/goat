package si.goat.mobile.navigation.chrome

import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatTheme

/**
 * The shell's popover backdrop. The floating chrome itself (dock, header, circle buttons, the account menu's
 * card) comes from lane A4's shared components in `ui/components` (GoatCapsuleDock, GoatTabHeader,
 * GoatFloatingSurface), so A4 restyles it in one place.
 */
object WorkspaceChrome {
    /** RN `bg-backdrop`: black at 0.22 light / 0.48 dark. */
    fun backdrop(colors: GoatColorTokens): Color = Color.Black.copy(alpha = if (colors.isDark) 0.48f else 0.22f)
}

/** A full-window dimmed backdrop that closes what it sits under; announced as a button with [label]. */
@Composable
fun GoatChromeBackdrop(label: String, onDismiss: () -> Unit, modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    Box(
        modifier = modifier
            .fillMaxSize()
            .background(WorkspaceChrome.backdrop(colors))
            .semantics {
                contentDescription = label
                role = Role.Button
                onClick { onDismiss(); true }
            }
            .pointerInput(onDismiss) { detectTapGestures(onTap = { onDismiss() }) },
    )
}
