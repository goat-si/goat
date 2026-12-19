package si.goat.mobile.features.cloudprojects.addproject

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.rounded.Cloud
import androidx.compose.material.icons.rounded.Computer
import androidx.compose.material.icons.rounded.DesktopMac
import androidx.compose.material.icons.rounded.Dns
import androidx.compose.material.icons.rounded.LaptopMac
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.AddProjectEnvironmentOption
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * Shared Add Project layout & row primitives matching RN Android variant:
 * - apps/mobile/src/features/projects/AddProjectListParts.tsx:14-157
 * - apps/mobile/src/features/projects/AddProjectScreen.tsx:193-212
 */
internal val AddProjectSectionRadius: Dp = 28.dp
internal val AddProjectFieldRadius: Dp = 24.dp

data class AddProjectAlertState(
    val title: String,
    val message: String,
)

/** RN: apps/mobile/src/features/projects/AddProjectListParts.tsx:14-26 (Android branch). */
@Composable
internal fun AddProjectSectionTitle(text: String, modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    Text(
        text = text,
        style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.Medium),
        color = colors.foregroundMuted,
        modifier = modifier
            .padding(horizontal = 16.dp)
            .semantics { heading() },
    )
}

/**
 * RN: apps/mobile/src/features/projects/AddProjectListParts.tsx:28-47.
 * Recessed Precision screen well + iOS-aligned circle back header + 16dp vertical scroll container.
 */
@Composable
internal fun AddProjectShell(
    title: String,
    onBack: () -> Unit,
    modifier: Modifier = Modifier,
    content: @Composable ColumnScope.() -> Unit,
) {
    val colors = GoatTheme.colors
    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen),
    ) {
        AddProjectHeader(title = title, onBack = onBack)
        Column(
            modifier = Modifier
                .fillMaxSize()
                .verticalScroll(rememberScrollState())
                .imePadding()
                .navigationBarsPadding()
                .padding(start = 16.dp, end = 16.dp, top = 16.dp, bottom = 36.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
            content = content,
        )
    }
}

@Composable
private fun AddProjectHeader(title: String, onBack: () -> Unit) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.screen)
            .windowInsetsPadding(WindowInsets.statusBars)
            .height(GoatTokens.HeaderRowHeight)
            .padding(horizontal = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(
            modifier = Modifier
                .size(GoatTokens.MinTouchTarget)
                .semantics(mergeDescendants = true) { contentDescription = "Back" }
                .clickable(role = Role.Button, onClick = onBack),
            contentAlignment = Alignment.Center,
        ) {
            Box(
                modifier = Modifier
                    .size(36.dp)
                    .clip(CircleShape)
                    .background(colors.groupedCard),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = Icons.AutoMirrored.Rounded.ArrowBack,
                    contentDescription = null,
                    tint = colors.foreground,
                    modifier = Modifier.size(20.dp),
                )
            }
        }
        Text(
            text = title,
            style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.Bold),
            color = colors.foreground,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            textAlign = TextAlign.Center,
            modifier = Modifier
                .weight(1f)
                .padding(horizontal = 8.dp)
                .semantics { heading() },
        )
        Box(modifier = Modifier.widthIn(min = GoatTokens.MinTouchTarget))
    }
}

/** RN: apps/mobile/src/features/projects/AddProjectListParts.tsx:49-61 (`rounded-[28px] bg-grouped-card`). */
@Composable
internal fun AddProjectListSection(
    modifier: Modifier = Modifier,
    content: @Composable ColumnScope.() -> Unit,
) {
    val colors = GoatTheme.colors
    Column(
        modifier = modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(AddProjectSectionRadius))
            .background(colors.groupedCard),
        content = content,
    )
}

/**
 * RN: apps/mobile/src/features/projects/AddProjectListParts.tsx:63-129.
 * Uses `Role.RadioButton` when [selected] is non-null, `Role.Button` otherwise.
 */
@Composable
internal fun AddProjectListRow(
    title: String,
    icon: @Composable () -> Unit,
    modifier: Modifier = Modifier,
    subtitle: String? = null,
    disabled: Boolean = false,
    selected: Boolean? = null,
    isFirst: Boolean = false,
    showChevron: Boolean = true,
    trailing: (@Composable () -> Unit)? = null,
    onClick: (() -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    if (!isFirst) {
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .padding(start = 56.dp)
                .height(GoatTokens.BorderWidth)
                .background(colors.divider),
        )
    }
    val interactive = !disabled && onClick != null
    val role = if (selected != null) Role.RadioButton else Role.Button
    Row(
        modifier = modifier
            .fillMaxWidth()
            .heightIn(min = 56.dp)
            .alpha(if (disabled) 0.45f else 1f)
            .semantics {
                if (selected != null) this.selected = selected
            }
            .then(
                if (interactive && onClick != null) {
                    Modifier.clickable(role = role, onClick = onClick)
                } else {
                    Modifier
                },
            )
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Box(
            modifier = Modifier.size(28.dp),
            contentAlignment = Alignment.Center,
        ) {
            icon()
        }
        Column(
            modifier = Modifier.weight(1f),
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            Text(
                text = title,
                style = MaterialTheme.typography.titleMedium,
                color = colors.foreground,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
            if (!subtitle.isNullOrBlank()) {
                Text(
                    text = subtitle,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        when {
            trailing != null -> trailing()
            showChevron && !disabled -> Icon(
                imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                contentDescription = null,
                tint = colors.foregroundTertiary,
                modifier = Modifier.size(20.dp),
            )
        }
    }
}

/** RN: apps/mobile/src/features/projects/AddProjectListParts.tsx:131-138. */
@Composable
internal fun AddProjectPrimaryButton(
    label: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    disabled: Boolean = false,
    loading: Boolean = false,
) {
    val colors = GoatTheme.colors
    Button(
        onClick = onClick,
        enabled = !disabled && !loading,
        shape = RoundedCornerShape(AddProjectFieldRadius),
        colors = ButtonDefaults.buttonColors(
            containerColor = colors.primary,
            contentColor = colors.onPrimary,
            disabledContainerColor = colors.primary.copy(alpha = 0.35f),
            disabledContentColor = colors.onPrimary.copy(alpha = 0.7f),
        ),
        modifier = modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget),
    ) {
        if (loading) {
            CircularProgressIndicator(
                color = colors.onPrimary,
                strokeWidth = 2.dp,
                modifier = Modifier.size(18.dp),
            )
        } else {
            Text(
                text = label,
                style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold),
            )
        }
    }
}

/** RN: apps/mobile/src/features/projects/AddProjectListParts.tsx:140-157. */
@Composable
internal fun AddProjectPathInput(
    value: String,
    onValueChange: (String) -> Unit,
    onSubmit: () -> Unit,
    modifier: Modifier = Modifier,
    placeholder: String = "~/projects/my-app",
    imeAction: ImeAction = ImeAction.Done,
    enabled: Boolean = true,
    normalizePaste: Boolean = true,
) {
    val colors = GoatTheme.colors
    OutlinedTextField(
        value = value,
        onValueChange = { next ->
            onValueChange(if (normalizePaste) resolvePastedPath(value, next) else next)
        },
        enabled = enabled,
        singleLine = true,
        placeholder = {
            Text(
                text = placeholder,
                color = colors.foregroundTertiary,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        },
        keyboardOptions = KeyboardOptions(
            capitalization = KeyboardCapitalization.None,
            autoCorrectEnabled = false,
            imeAction = imeAction,
        ),
        keyboardActions = KeyboardActions(
            onDone = { onSubmit() },
            onNext = { onSubmit() },
        ),
        shape = RoundedCornerShape(AddProjectFieldRadius),
        colors = OutlinedTextFieldDefaults.colors(
            focusedBorderColor = colors.focus,
            unfocusedBorderColor = colors.border,
            focusedContainerColor = colors.card,
            unfocusedContainerColor = colors.card,
            focusedTextColor = colors.foreground,
            unfocusedTextColor = colors.foreground,
        ),
        modifier = modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget),
    )
}

@Composable
internal fun AddProjectErrorBanner(message: String, modifier: Modifier = Modifier) {
    GoatFeedbackBanner(message = message, isDanger = true, modifier = modifier)
}

/**
 * RN: apps/mobile/src/features/projects/AddProjectScreen.tsx:193-212.
 * Gates the "Connect hub" / "Change hub" button on `navigator.canOpen(ConnectionsNew)` per rule (c).
 */
@Composable
internal fun EmptyEnvironmentState(
    environments: List<AddProjectEnvironmentOption>,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val navigator = LocalGoatNavigator.current
    val connectHubLabel = connectHubEntryLabel(environments)
    val canOpenConnectionsNew = navigator.canOpen(GoatRouteName.ConnectionsNew)

    Column(
        modifier = modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(GoatTokens.CardRadius))
            .background(colors.groupedCard)
            .padding(horizontal = 20.dp, vertical = 32.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text(
            text = "Environment unavailable",
            style = MaterialTheme.typography.titleLarge,
            color = colors.foreground,
            textAlign = TextAlign.Center,
        )
        Text(
            text = "Start or reconnect an environment before adding a project.",
            style = MaterialTheme.typography.bodyMedium,
            color = colors.foregroundMuted,
            textAlign = TextAlign.Center,
        )
        if (canOpenConnectionsNew) {
            AddProjectPrimaryButton(
                label = connectHubLabel,
                onClick = { navigator.replace(GoatRoute.ConnectionsNew()) },
                modifier = Modifier.padding(top = 4.dp),
            )
        }
    }
}

@Composable
internal fun EnvironmentMachineIcon(machineKind: String, modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    val vector: ImageVector = when (machineKind.lowercase()) {
        "laptop" -> Icons.Rounded.LaptopMac
        "desktop" -> Icons.Rounded.DesktopMac
        "cloud" -> Icons.Rounded.Cloud
        "server" -> Icons.Rounded.Dns
        else -> Icons.Rounded.Computer
    }
    Icon(
        imageVector = vector,
        contentDescription = null,
        tint = colors.foreground,
        modifier = modifier.size(24.dp),
    )
}

@Composable
internal fun AddProjectAlertDialog(
    alert: AddProjectAlertState?,
    onDismiss: () -> Unit,
) {
    if (alert == null) return
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = onDismiss,
        title = {
            Text(
                text = alert.title,
                color = colors.foreground,
                style = MaterialTheme.typography.titleMedium,
            )
        },
        text = {
            Text(
                text = alert.message,
                color = colors.foreground,
                style = MaterialTheme.typography.bodyMedium,
            )
        },
        confirmButton = {
            TextButton(
                onClick = onDismiss,
                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
            ) {
                Text(
                    text = "OK",
                    color = colors.foreground,
                    style = MaterialTheme.typography.labelLarge,
                )
            }
        },
        containerColor = colors.card,
    )
}
