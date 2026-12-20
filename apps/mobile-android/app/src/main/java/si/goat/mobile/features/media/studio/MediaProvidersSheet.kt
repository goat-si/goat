package si.goat.mobile.features.media.studio

import androidx.annotation.StringRes
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.core.media.MediaCapabilitiesResponse
import si.goat.mobile.core.media.MediaCliAuthState
import si.goat.mobile.core.media.MediaProviderStatus
import si.goat.mobile.core.media.MediaRouteKind
import si.goat.mobile.designsystem.theme.GoatTheme

/**
 * Providers sheet ported 1:1 from `apps/mobile/src/features/media-gen/MobileMediaProvidersSheet.tsx`.
 */
@Composable
fun MediaProvidersSheet(
    capabilities: MediaCapabilitiesResponse?,
    onToggleProvider: suspend (provider: String, enabled: Boolean) -> String?,
    onSaveKey: suspend (provider: String, apiKey: String) -> String?,
    onDeleteKey: suspend (provider: String) -> String?,
    onClose: () -> Unit,
) {
    val colors = GoatTheme.colors
    val scope = rememberCoroutineScope()
    val draftKeys = remember { mutableStateMapOf<String, String>() }
    var busyProvider by remember { mutableStateOf<String?>(null) }
    var errorText by remember { mutableStateOf<MediaText?>(null) }

    val providers = capabilities?.providers.orEmpty()
    val localProviders = remember(providers) { providers.filter { it.routeKind == MediaRouteKind.BYOS_CLI } }
    val byokProviders = remember(providers) { providers.filter { it.routeKind == MediaRouteKind.BYOK } }

    MediaModalSheet(title = stringResource(R.string.a8_media_providers), onClose = onClose) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(
                text = stringResource(R.string.a8_media_providers_hint),
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
            errorText?.let { err ->
                Surface(
                    shape = RoundedCornerShape(12.dp),
                    color = colors.groupedCard,
                    border = BorderStroke(1.dp, colors.border),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(
                        text = err.resolve(),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foreground,
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                    )
                }
            }
            if (localProviders.isEmpty() && byokProviders.isEmpty()) {
                Text(
                    text = stringResource(R.string.a8_media_no_providers),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(vertical = 16.dp),
                )
            }
            if (localProviders.isNotEmpty()) {
                ProviderSection(
                    title = stringResource(R.string.a8_media_section_subscription_local),
                    providers = localProviders,
                    busyProvider = busyProvider,
                    draftKeys = draftKeys,
                    onToggle = { p ->
                        scope.launch {
                            busyProvider = p.provider
                            errorText = null
                            val err = onToggleProvider(p.provider, !p.enabled)
                            if (err != null) {
                                errorText = sanitizeMobileMediaError(err, MediaText.Res(R.string.a8_media_err_update_provider))
                            }
                            busyProvider = null
                        }
                    },
                    onSaveKey = { _, _ -> },
                    onDeleteKey = { },
                )
            }
            if (byokProviders.isNotEmpty()) {
                ProviderSection(
                    title = stringResource(R.string.a8_media_section_api_keys),
                    providers = byokProviders,
                    busyProvider = busyProvider,
                    draftKeys = draftKeys,
                    onToggle = { p ->
                        scope.launch {
                            busyProvider = p.provider
                            errorText = null
                            val err = onToggleProvider(p.provider, !p.enabled)
                            if (err != null) {
                                errorText = sanitizeMobileMediaError(err, MediaText.Res(R.string.a8_media_err_update_provider))
                            }
                            busyProvider = null
                        }
                    },
                    onSaveKey = { provider, raw ->
                        val trimmed = raw.trim()
                        if (trimmed.isNotEmpty()) {
                            scope.launch {
                                busyProvider = provider
                                errorText = null
                                val err = onSaveKey(provider, trimmed)
                                if (err != null) {
                                    errorText = sanitizeMobileMediaError(err, MediaText.Res(R.string.a8_media_err_save_api_key))
                                } else {
                                    draftKeys[provider] = ""
                                }
                                busyProvider = null
                            }
                        }
                    },
                    onDeleteKey = { provider ->
                        scope.launch {
                            busyProvider = provider
                            errorText = null
                            val err = onDeleteKey(provider)
                            if (err != null) {
                                errorText = sanitizeMobileMediaError(err, MediaText.Res(R.string.a8_media_err_remove_api_key))
                            }
                            busyProvider = null
                        }
                    },
                )
            }
            Spacer(Modifier.height(4.dp))
        }
    }
}

@Composable
private fun ProviderSection(
    title: String,
    providers: List<MediaProviderStatus>,
    busyProvider: String?,
    draftKeys: MutableMap<String, String>,
    onToggle: (MediaProviderStatus) -> Unit,
    onSaveKey: (String, String) -> Unit,
    onDeleteKey: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(
            text = title,
            style = MaterialTheme.typography.bodySmall,
            color = colors.foregroundMuted,
            modifier = Modifier
                .padding(horizontal = 4.dp)
                .semantics { heading() },
        )
        providers.forEach { p ->
            val busy = busyProvider == p.provider
            val keyVal = draftKeys[p.provider].orEmpty()
            Surface(
                shape = RoundedCornerShape(12.dp),
                color = colors.groupedCard,
                border = BorderStroke(1.dp, colors.border),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Column(
                    modifier = Modifier.padding(12.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text(p.displayName, style = MaterialTheme.typography.bodyMedium, color = colors.foreground)
                            Text(
                                stringResource(providerStatusLabelRes(p)),
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.foregroundMuted,
                            )
                        }
                        Switch(
                            checked = p.enabled,
                            enabled = !busy,
                            onCheckedChange = { onToggle(p) },
                            colors = SwitchDefaults.colors(
                                checkedThumbColor = colors.switchActiveThumb,
                                checkedTrackColor = colors.switchActiveTrack,
                                uncheckedThumbColor = colors.switchInactiveThumb,
                                uncheckedTrackColor = colors.switchInactiveTrack,
                                uncheckedBorderColor = colors.border,
                            ),
                            modifier = Modifier.semantics { contentDescription = p.displayName },
                        )
                    }
                    if (p.routeKind == MediaRouteKind.BYOK) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            val placeholder = stringResource(
                                if (p.hasStoredKey) R.string.a8_media_replace_key else R.string.a8_media_enter_api_key,
                            )
                            val apiKeyA11y = stringResource(R.string.a8_media_provider_api_key_a11y, p.displayName)
                            BasicTextField(
                                value = keyVal,
                                onValueChange = { draftKeys[p.provider] = it },
                                enabled = !busy,
                                singleLine = true,
                                visualTransformation = PasswordVisualTransformation(),
                                keyboardOptions = KeyboardOptions(
                                    capitalization = KeyboardCapitalization.None,
                                    autoCorrectEnabled = false,
                                ),
                                textStyle = MaterialTheme.typography.bodyMedium.copy(color = colors.foreground),
                                cursorBrush = SolidColor(colors.focus),
                                modifier = Modifier
                                    .weight(1f)
                                    .semantics { contentDescription = apiKeyA11y },
                                decorationBox = { inner ->
                                    Box(
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .heightIn(min = 42.dp)
                                            .clip(RoundedCornerShape(8.dp))
                                            .background(colors.card)
                                            .border(1.dp, colors.border, RoundedCornerShape(8.dp))
                                            .padding(horizontal = 10.dp, vertical = 10.dp),
                                        contentAlignment = Alignment.CenterStart,
                                    ) {
                                        if (keyVal.isEmpty()) {
                                            Text(placeholder, style = MaterialTheme.typography.bodyMedium, color = colors.foregroundTertiary)
                                        }
                                        inner()
                                    }
                                },
                            )
                            ProviderActionChip(
                                label = stringResource(R.string.a8_media_save),
                                enabled = !busy && keyVal.trim().isNotEmpty(),
                                onClick = { onSaveKey(p.provider, keyVal) },
                            )
                            if (p.hasStoredKey) {
                                ProviderActionChip(
                                    label = stringResource(R.string.a8_media_remove),
                                    enabled = !busy,
                                    onClick = { onDeleteKey(p.provider) },
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun ProviderActionChip(
    label: String,
    enabled: Boolean,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(8.dp),
        color = colors.card.copy(alpha = if (enabled) 1f else 0.45f),
        border = BorderStroke(1.dp, colors.border),
        modifier = Modifier
            .heightIn(min = 42.dp)
            .clip(RoundedCornerShape(8.dp))
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick),
    ) {
        Box(
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
            contentAlignment = Alignment.Center,
        ) {
            Text(
                text = label,
                style = MaterialTheme.typography.labelMedium,
                color = if (enabled) colors.foreground else colors.foregroundTertiary,
            )
        }
    }
}

@StringRes
private fun providerStatusLabelRes(p: MediaProviderStatus): Int {
    if (p.routeKind == MediaRouteKind.BYOK) {
        return when {
            p.hasStoredKey -> R.string.a8_media_status_key_saved
            p.detected -> R.string.a8_media_status_from_env
            else -> R.string.a8_media_status_not_set
        }
    }
    return when (mediaProviderCliAuth(p)) {
        MediaCliAuthState.NOT_INSTALLED -> R.string.a8_media_status_not_installed
        MediaCliAuthState.NOT_SIGNED_IN -> R.string.a8_media_status_not_signed_in
        MediaCliAuthState.SIGNED_IN -> R.string.a8_media_status_signed_in
    }
}
