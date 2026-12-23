package si.goat.mobile.features.secrets

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.designsystem.components.GoatPrimaryButton
import si.goat.mobile.designsystem.components.GoatSecondaryButton
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme

private val SafetyNumberStyle = TextStyle(
    fontSize = 28.sp,
    lineHeight = 38.sp,
    fontWeight = FontWeight.SemiBold,
    fontFeatureSettings = "tnum",
    letterSpacing = 1.sp,
)

/** Compares the 6-digit number with the one on the host, for a direct connection that does not go through Pen. */
@Composable
fun DirectHostSasPinSheet(state: DirectSasVerificationState, onConfirm: () -> SasPinResult, onDismiss: () -> Unit) {
    val text = rememberSecretVaultText()
    SecretModalSheet(title = text.sasTitle, onDismiss = onDismiss) {
        DirectHostSasPinContent(state, onConfirm, onDismiss)
    }
}

@Composable
internal fun DirectHostSasPinContent(
    state: DirectSasVerificationState,
    onConfirm: () -> SasPinResult,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val text = rememberSecretVaultText()
    val colors = GoatTheme.colors
    val machine = displayLabel(state.machineName) ?: state.hostId
    val digits = state.digits
    var problem by remember(state) { mutableStateOf<SasPinResult?>(null) }
    Column(
        modifier = modifier
            .fillMaxWidth()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = GoatLayout.ScreenHorizontalPadding)
            .padding(bottom = 20.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        if (digits == null) {
            Text(text.sasUnavailable, style = GoatTheme.type.body, color = colors.danger)
        } else {
            Text(text.sasBody(machine), style = GoatTheme.type.body, color = colors.foregroundMuted)
            Text(
                text = digits.take(3) + " " + digits.drop(3),
                style = SafetyNumberStyle,
                color = colors.foreground,
                modifier = Modifier
                    .align(Alignment.CenterHorizontally)
                    .padding(vertical = 8.dp)
                    .semantics { contentDescription = digits.toList().joinToString(" ") },
            )
        }
        val message = when (problem) {
            SasPinResult.KEY_CHANGED -> text.sasKeyChanged(machine)
            SasPinResult.STORAGE_FAILED -> text.sasSaveFailed
            SasPinResult.UNAVAILABLE -> text.sasUnavailable
            SasPinResult.PINNED, null -> null
        }
        if (message != null) {
            Text(
                message,
                style = GoatTheme.type.body,
                color = colors.danger,
                modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
            )
        }
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            GoatPrimaryButton(
                text = text.sasMatch,
                enabled = digits != null && problem != SasPinResult.KEY_CHANGED,
                fullWidth = true,
                onClick = { onConfirm().let { if (it == SasPinResult.PINNED) onDismiss() else problem = it } },
            )
            GoatSecondaryButton(text = text.sasDiffer, fullWidth = true, onClick = onDismiss)
        }
    }
}
