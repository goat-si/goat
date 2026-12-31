package si.goat.mobile.designsystem.components

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Cancel
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.iconMuted

/**
 * The button at the end of every search field (MOB-CRAFT-05). With text, a filled X calls [onClear] and the field keeps the keyboard.
 * Focused and empty, a plain X leaves the search, so nothing offers to clear an empty field: [onExit] closes a search that opens and
 * closes, and a field that is always on screen only gives up the keyboard.
 */
@Composable
fun GoatSearchClearButton(
    query: String,
    focused: Boolean,
    onClear: () -> Unit,
    modifier: Modifier = Modifier,
    clearLabel: String = stringResource(R.string.fleet_clear),
    onExit: (() -> Unit)? = null,
) {
    if (query.isEmpty() && !focused) return
    val focusManager = LocalFocusManager.current
    val label = if (query.isEmpty()) stringResource(R.string.threads_cancel_search) else clearLabel
    Box(
        modifier = modifier
            // It acts on its field, also where it stands beside it.
            .ownsKeyboard()
            .size(GoatLayout.MinTouchTarget)
            .clip(CircleShape)
            .clickable(role = Role.Button) {
                if (query.isNotEmpty()) {
                    onClear()
                } else {
                    focusManager.clearFocus()
                    onExit?.invoke()
                }
            }
            .semantics { contentDescription = label },
        contentAlignment = Alignment.Center,
    ) {
        Icon(
            if (query.isEmpty()) Icons.Rounded.Close else Icons.Rounded.Cancel,
            contentDescription = null, tint = GoatTheme.colors.iconMuted, modifier = Modifier.size(18.dp),
        )
    }
}
