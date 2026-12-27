package si.goat.mobile.features.threads.list

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.SwapVert
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.core.ffi.RustThreadOrder
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/** What the person chose for the look of the thread list, and how to change it. */
internal class ThreadsViewChoices(
    val order: RustThreadOrder,
    val onOrder: (RustThreadOrder) -> Unit,
    val byProject: Boolean = false,
    /** Null while this app cannot list threads by project. */
    val onByProject: ((Boolean) -> Unit)? = null,
    /** False until the saved choices were read. */
    val isReady: Boolean = true,
)

/** The button at the end of the filters that opens the choices. */
@Composable
internal fun ThreadsViewMenuButton(choices: ThreadsViewChoices, modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    var isOpen by remember { mutableStateOf(false) }
    val label = stringResource(R.string.threads_view_menu)
    Box(modifier) {
        Box(
            Modifier.size(GoatTokens.MinTouchTarget).clickable(role = Role.Button) { isOpen = true }
                .semantics(mergeDescendants = true) { contentDescription = label },
            contentAlignment = Alignment.Center,
        ) {
            Icon(Icons.Outlined.SwapVert, contentDescription = null, tint = colors.foregroundMuted, modifier = Modifier.size(20.dp))
        }
        DropdownMenu(expanded = isOpen, onDismissRequest = { isOpen = false }, containerColor = colors.card) {
            ThreadsViewMenuItems(choices) { isOpen = false }
        }
    }
}

/** The same choices inside any menu. */
@Composable
internal fun ThreadsViewMenuItems(choices: ThreadsViewChoices, onPicked: () -> Unit) {
    choices.onByProject?.let { onByProject ->
        MenuTitle(stringResource(R.string.threads_group_by))
        for ((byProject, title) in listOf(false to R.string.threads_group_default, true to R.string.threads_group_project)) {
            MenuChoice(stringResource(title), isChosen = choices.byProject == byProject, choices.isReady) {
                onPicked()
                onByProject(byProject)
            }
        }
        HorizontalDivider(color = GoatTheme.colors.border)
    }
    MenuTitle(stringResource(R.string.threads_sort_by))
    for ((order, title) in listOf(RustThreadOrder.LAST_ACTIVITY to R.string.threads_sort_activity, RustThreadOrder.CREATED to R.string.threads_sort_created)) {
        MenuChoice(stringResource(title), isChosen = choices.order == order, choices.isReady) {
            onPicked()
            choices.onOrder(order)
        }
    }
}

@Composable
private fun MenuTitle(text: String) = Text(
    text, Modifier.padding(horizontal = 12.dp, vertical = 6.dp).semantics { heading() },
    style = MaterialTheme.typography.labelMedium, color = GoatTheme.colors.foregroundTertiary,
)

@Composable
private fun MenuChoice(text: String, isChosen: Boolean, isEnabled: Boolean, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    DropdownMenuItem(
        text = { Text(text, color = colors.foreground) },
        trailingIcon = if (isChosen) { { Icon(Icons.Outlined.Check, contentDescription = null, tint = colors.foreground, modifier = Modifier.size(18.dp)) } } else null,
        onClick = onClick,
        enabled = isEnabled,
        modifier = Modifier.semantics { selected = isChosen },
    )
}
