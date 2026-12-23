package si.goat.mobile.features.settings.pages

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.StarOutline
import androidx.compose.material.icons.rounded.Star
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.SettingsModelFavoritesController
import si.goat.mobile.features.settings.SettingsScope
import java.util.Locale
import si.goat.mobile.features.settings.localizedSettingsText

internal object SettingsModelFavoritesCopy {
    private fun isKo(locale: Locale = Locale.getDefault()): Boolean =
        locale.language.equals("ko", ignoreCase = true)

    fun sectionTitle(locale: Locale = Locale.getDefault()): String =
        if (isKo(locale)) "즐겨찾는 모델" else "Favorite models"

    fun footer(locale: Locale = Locale.getDefault()): String =
        if (isKo(locale)) {
            "페어링된 컴퓨터와 동기화되어 웹, 데스크톱, 모바일에서 즐겨찾는 모델이 동일하게 유지됩니다."
        } else {
            "Synced with your paired computer so favorite models stay consistent across web, desktop, and mobile."
        }

    fun emptyText(locale: Locale = Locale.getDefault()): String =
        if (isKo(locale)) "이 컴퓨터에 저장된 즐겨찾는 모델이 아직 없습니다." else "No favorite models saved on this computer yet."

    fun readOnlyNotice(locale: Locale = Locale.getDefault()): String =
        if (isKo(locale)) {
            "이 휴대폰에서는 즐겨찾는 모델을 볼 수 있지만 변경할 수 없습니다."
        } else {
            "This phone can view favorite models on this computer but cannot change them."
        }

    fun starredLabel(starred: Boolean, locale: Locale = Locale.getDefault()): String = when {
        starred && isKo(locale) -> "즐겨찾기됨"
        starred -> "Starred"
        isKo(locale) -> "즐겨찾기 해제됨"
        else -> "Not starred"
    }
}

/**
 * Host-synced favorite models section mounted inside `Settings > Thread behavior` (`PR #6344`,
 * matching iOS `SettingsModelFavoritesSection` @ `5ba3d66d99`).
 */
@Composable
internal fun SettingsModelFavoritesSection(
    controller: SettingsModelFavoritesController,
    scope: SettingsScope,
    modifier: Modifier = Modifier,
) {
    val state by controller.state.collectAsStateWithLifecycle()
    val colors = GoatTheme.colors
    LaunchedEffect(controller, scope.selectedEnvironmentIds) {
        controller.load()
    }
    val snapshot = state.snapshot ?: return
    val options = controller.displayOptions(snapshot)
    val interactive = snapshot.canWrite && !state.isSaving

    Column(modifier = modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(
            text = localizedSettingsText(SettingsModelFavoritesCopy.sectionTitle(Locale.ENGLISH)),
            style = MaterialTheme.typography.labelLarge,
            color = colors.foregroundMuted,
            modifier = Modifier.padding(horizontal = 8.dp),
        )
        state.errorMessage?.let { error ->
            Text(
                text = localizedSettingsText(error),
                modifier = Modifier
                    .padding(horizontal = 8.dp)
                    .semantics { liveRegion = LiveRegionMode.Polite },
                style = MaterialTheme.typography.bodySmall,
                color = colors.danger,
            )
        }
        Surface(color = colors.card, shape = RoundedCornerShape(GoatRadius.InsetSection)) {
            Column(Modifier.fillMaxWidth()) {
                if (!snapshot.canWrite) {
                    Text(
                        text = localizedSettingsText(SettingsModelFavoritesCopy.readOnlyNotice(Locale.ENGLISH)),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        modifier = Modifier.padding(horizontal = 16.dp, vertical = 12.dp),
                    )
                    if (options.isNotEmpty()) {
                        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                    }
                }
                if (options.isEmpty()) {
                    Text(
                        text = localizedSettingsText(SettingsModelFavoritesCopy.emptyText(Locale.ENGLISH)),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                        modifier = Modifier.padding(horizontal = 16.dp, vertical = 14.dp),
                    )
                } else {
                    options.forEachIndexed { index, option ->
                        if (index > 0) {
                            HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                        }
                        val starred = controller.isFavorite(option.provider, option.model)
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(min = GoatTokens.MinTouchTarget)
                                .alpha(if (interactive) 1f else 0.5f)
                                .clickable(enabled = interactive, role = Role.Button) {
                                    controller.toggleFavorite(option.provider, option.model)
                                }
                                .padding(horizontal = 16.dp, vertical = 10.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            Column(
                                modifier = Modifier.weight(1f),
                                verticalArrangement = Arrangement.spacedBy(2.dp),
                            ) {
                                Text(
                                    text = option.displayName,
                                    style = MaterialTheme.typography.bodyLarge,
                                    color = colors.foreground,
                                )
                                Text(
                                    text = option.providerLabel,
                                    style = MaterialTheme.typography.bodySmall,
                                    color = colors.foregroundMuted,
                                )
                            }
                            Icon(
                                imageVector = if (starred) Icons.Rounded.Star else Icons.Outlined.StarOutline,
                                contentDescription = localizedSettingsText(SettingsModelFavoritesCopy.starredLabel(starred, Locale.ENGLISH)),
                                tint = if (starred) colors.primary else colors.foregroundTertiary,
                                modifier = Modifier.size(20.dp),
                            )
                        }
                    }
                }
            }
        }
        Text(
            text = localizedSettingsText(SettingsModelFavoritesCopy.footer(Locale.ENGLISH)),
            style = MaterialTheme.typography.bodySmall,
            color = colors.foregroundMuted,
        )
    }
}
