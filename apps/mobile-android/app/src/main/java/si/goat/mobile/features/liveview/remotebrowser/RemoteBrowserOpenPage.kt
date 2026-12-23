package si.goat.mobile.features.liveview.remotebrowser

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Language
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.liveview.overlay.resolve

/** Stands where the page would be while the thread has no open tab (web RemoteBrowserLiveView.tsx showEmptyOpenForm). */
@Composable
internal fun RemoteBrowserOpenPageForm(state: RemoteBrowserUiState, viewModel: RemoteBrowserViewModel) {
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier.widthIn(max = 360.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Icon(Icons.Rounded.Language, contentDescription = null, tint = colors.foregroundMuted, modifier = Modifier.size(26.dp))
        Text(
            stringResource(R.string.b25_a4_open_page), fontSize = 17.sp, lineHeight = 22.sp, fontWeight = FontWeight.SemiBold,
            color = colors.foreground, modifier = Modifier.semantics { heading() },
        )
        Text(
            stringResource(R.string.b25_a4_open_page_detail), fontSize = 15.sp, lineHeight = 20.sp, color = colors.foregroundMuted,
            textAlign = TextAlign.Center,
        )
        PageAddressField(state, viewModel)
        if (state.addressOpening) {
            CircularProgressIndicator(color = colors.foregroundMuted, strokeWidth = 2.dp, modifier = Modifier.size(24.dp))
        } else {
            DockSecondaryCapsuleButton(stringResource(R.string.b25_a4_open), enabled = state.canSubmitPage, onClick = viewModel::openPage)
        }
    }
}

/** Asks for the address of a new tab. The tab on screen stays as it is. */
@Composable
internal fun RemoteBrowserNewTabDialog(state: RemoteBrowserUiState, viewModel: RemoteBrowserViewModel) {
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = viewModel::dismissNewTab,
        containerColor = colors.card,
        title = { Text(stringResource(R.string.b25_a4_new_tab), color = colors.foreground) },
        text = { PageAddressField(state, viewModel) },
        confirmButton = {
            TextButton(onClick = viewModel::openPage, enabled = state.canSubmitPage) {
                Text(stringResource(R.string.b25_a4_open), color = if (state.canSubmitPage) colors.foreground else colors.foregroundMuted)
            }
        },
        dismissButton = {
            TextButton(onClick = viewModel::dismissNewTab) { Text(stringResource(R.string.bot_roster_cancel), color = colors.foreground) }
        },
    )
}

@Composable
private fun PageAddressField(state: RemoteBrowserUiState, viewModel: RemoteBrowserViewModel) {
    val colors = GoatTheme.colors
    val problem = state.pageError ?: state.errorMessage
    Column(modifier = Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        RecessedCapsuleField(
            value = state.pageAddress, onValueChange = viewModel::updatePageAddress,
            placeholder = stringResource(R.string.w11f_remote_enter_url), accessibilityLabel = stringResource(R.string.w11f_remote_address),
            enabled = !state.addressOpening, isError = problem != null,
            keyboardOptions = KeyboardOptions(
                capitalization = KeyboardCapitalization.None, autoCorrectEnabled = false,
                keyboardType = KeyboardType.Uri, imeAction = ImeAction.Go,
            ),
            keyboardActions = KeyboardActions(onGo = { viewModel.openPage() }),
            modifier = Modifier.fillMaxWidth(),
        )
        problem?.let { Text(it.resolve(), fontSize = 13.sp, lineHeight = 18.sp, color = colors.danger) }
    }
}
