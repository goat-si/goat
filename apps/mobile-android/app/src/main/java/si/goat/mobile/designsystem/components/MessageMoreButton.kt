package si.goat.mobile.designsystem.components

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.MoreHoriz
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme

/**
 * The "..." under a message, with a touch target of its own: right above it are words that can be selected, and they would take a finger
 * that lands beside a smaller button. [menu] opens at the button.
 */
@Composable
fun MessageMoreButton(onClick: () -> Unit, modifier: Modifier = Modifier, menu: @Composable () -> Unit) {
    val label = stringResource(R.string.b23t_message_actions)
    Box(modifier) {
        Box(
            modifier = Modifier
                .size(GoatLayout.MinTouchTarget)
                .clip(RoundedCornerShape(6.dp))
                .clickable(role = Role.Button, onClick = onClick)
                .semantics { contentDescription = label },
            contentAlignment = Alignment.Center,
        ) {
            Icon(Icons.Rounded.MoreHoriz, contentDescription = null, tint = GoatTheme.colors.foregroundMuted, modifier = Modifier.size(16.dp))
        }
        menu()
    }
}
