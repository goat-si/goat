package si.goat.mobile.features.settingssuite

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.ui.theme.GoatTheme

@Composable
fun SettingsSubScreen(viewModel: SettingsSuiteViewModel, route: SettingsRoute, modifier: Modifier = Modifier, onOpenExternalUrl: (String) -> Unit = {}, onOpenDiagnostics: () -> Unit = {}, onPairMachine: () -> Unit = {}) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val colors = GoatTheme.colors
    BackHandler { viewModel.back() }
    Column(modifier.fillMaxSize().windowInsetsPadding(WindowInsets.statusBars).navigationBarsPadding().imePadding()) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            IconButton(onClick = viewModel::back) { Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = "Back") }
            Text(route.title, style = MaterialTheme.typography.titleLarge, color = colors.foreground)
        }
        state.actionErrorMessage?.let { message ->
            Surface(color = colors.dangerSurface) { Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Text(message, Modifier.weight(1f).padding(16.dp), color = colors.danger)
                IconButton(onClick = viewModel::dismissBanners) { Icon(Icons.Rounded.Close, contentDescription = "Dismiss") }
            } }
        }
        state.statusBannerMessage?.let { message ->
            Surface(color = colors.groupedCard) { Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Text(message, Modifier.weight(1f).padding(16.dp), color = colors.foreground)
                IconButton(onClick = viewModel::dismissBanners) { Icon(Icons.Rounded.Close, contentDescription = "Dismiss") }
            } }
        }
        if (route == SettingsRoute.ACCOUNT_DELETE) SettingsAccountDeleteForm(viewModel, state)
        else state.currentPage?.let { SettingsPageContent(it, viewModel, onOpenExternalUrl, onOpenDiagnostics, onPairMachine) }
    }
    state.pendingConfirmation?.let { SettingsConfirmationDialog(viewModel, it) }
}

@Composable
internal fun SettingsConfirmationDialog(viewModel: SettingsSuiteViewModel, confirmation: SettingsConfirmation) {
    val colors = GoatTheme.colors
    AlertDialog(onDismissRequest = viewModel::cancelConfirmation, title = { Text(confirmation.title) }, text = { Text(confirmation.message) },
        confirmButton = { TextButton(onClick = { viewModel.confirm(confirmation) }) { Text(confirmation.confirmLabel, color = if (confirmation.destructive) colors.danger else colors.foreground) } },
        dismissButton = { TextButton(onClick = viewModel::cancelConfirmation) { Text(confirmation.cancelLabel) } }, containerColor = colors.card)
}
