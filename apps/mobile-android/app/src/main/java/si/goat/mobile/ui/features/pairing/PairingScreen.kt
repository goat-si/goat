package si.goat.mobile.ui.features.pairing

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.outlined.QrCodeScanner
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import si.goat.mobile.BuildConfig
import si.goat.mobile.R
import si.goat.mobile.core.CoreActionResult
import si.goat.mobile.core.PairingState
import si.goat.mobile.core.PenChannel
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@Composable
fun PairingScreen(
    penChannel: PenChannel,
    pairingState: PairingState,
    onSubmitLink: suspend (String) -> CoreActionResult,
    onNavigateBack: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val scope = rememberCoroutineScope()
    // Kept in memory only (never rememberSaveable) so pairing links/codes never serialize to Bundles.
    var linkInput by remember { mutableStateOf("") }
    var feedback by remember { mutableStateOf<String?>(null) }

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .windowInsetsPadding(WindowInsets.statusBars)
            .imePadding(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .height(GoatTokens.HeaderRowHeight)
                .padding(horizontal = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(
                onClick = onNavigateBack,
                modifier = Modifier.size(GoatTokens.MinTouchTarget),
            ) {
                Icon(
                    imageVector = Icons.AutoMirrored.Rounded.ArrowBack,
                    contentDescription = stringResource(R.string.action_back),
                    tint = colors.foreground,
                )
            }
            Text(
                text = "Pair a machine",
                style = MaterialTheme.typography.titleLarge,
                color = colors.foreground,
            )
        }

        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

        Column(
            modifier = Modifier
                .fillMaxSize()
                .verticalScroll(rememberScrollState())
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            Surface(
                shape = RoundedCornerShape(GoatTokens.PairingCardRadius),
                color = colors.card,
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Column(
                    modifier = Modifier.padding(20.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.QrCodeScanner,
                        contentDescription = null,
                        tint = colors.foreground,
                        modifier = Modifier.size(28.dp),
                    )
                    Text(
                        text = "Connect via Pen 2 pairing link",
                        style = MaterialTheme.typography.titleLarge,
                        color = colors.foreground,
                    )
                    Text(
                        text = "Paste a GOAT 2 pairing URL or manual code from your host machine. Camera QR scanning binds in M3-B alongside PenPairingService.",
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                    )

                    OutlinedTextField(
                        value = linkInput,
                        onValueChange = {
                            linkInput = it
                            feedback = null
                        },
                        label = { Text("Pairing link or code") },
                        singleLine = true,
                        colors = OutlinedTextFieldDefaults.colors(
                            focusedBorderColor = colors.focus,
                            unfocusedBorderColor = colors.border,
                            focusedTextColor = colors.foreground,
                            unfocusedTextColor = colors.foreground,
                            focusedLabelColor = colors.focus,
                            unfocusedLabelColor = colors.foregroundMuted,
                        ),
                        modifier = Modifier.fillMaxWidth(),
                    )

                    Button(
                        onClick = {
                            scope.launch {
                                feedback = when (val result = onSubmitLink(linkInput)) {
                                    CoreActionResult.Accepted -> "Pairing request submitted."
                                    is CoreActionResult.Unavailable -> result.reason
                                    is CoreActionResult.Rejected -> result.message
                                }
                            }
                        },
                        shape = RoundedCornerShape(GoatTokens.CardRadius),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.primary,
                            contentColor = colors.onPrimary,
                        ),
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(GoatTokens.MinTouchTarget),
                    ) {
                        Text(text = "Continue")
                    }

                    val statusText = feedback ?: when (pairingState) {
                        is PairingState.Unbound -> pairingState.reason
                        is PairingState.Failed -> pairingState.message
                        is PairingState.Submitting -> "Pairing with ${pairingState.sourceLabel}..."
                        is PairingState.Paired -> "Paired with ${pairingState.environmentName}."
                        PairingState.Ready -> null
                    }
                    if (statusText != null) {
                        Surface(
                            shape = RoundedCornerShape(12.dp),
                            color = colors.groupedCard,
                            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Text(
                                text = statusText,
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.foregroundMuted,
                                modifier = Modifier.padding(12.dp),
                            )
                        }
                    }
                }
            }

            Surface(
                shape = RoundedCornerShape(GoatTokens.CardRadius),
                color = colors.groupedCard,
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Column(
                    modifier = Modifier.padding(16.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Text(
                        text = "Build identity",
                        style = MaterialTheme.typography.titleMedium,
                        color = colors.foreground,
                    )
                    MetadataRow(label = "Package", value = BuildConfig.APPLICATION_ID)
                    MetadataRow(label = "Channel", value = BuildConfig.GOAT_APP_CHANNEL)
                    MetadataRow(label = "Pen relay", value = penChannel.wireName)
                }
            }

            Spacer(modifier = Modifier.height(8.dp))
        }
    }
}

@Composable
private fun MetadataRow(
    label: String,
    value: String,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.bodySmall,
            color = colors.foregroundMuted,
        )
        Text(
            text = value,
            style = GoatTokens.TabularNumericStyle,
            color = colors.foreground,
        )
    }
}
