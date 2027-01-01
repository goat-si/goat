package si.goat.mobile.features.settings.secretproviders

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.launch
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.components.GoatModalSheet
import si.goat.mobile.designsystem.components.GoatPrimaryButton
import si.goat.mobile.designsystem.components.GoatSecondaryButton
import si.goat.mobile.designsystem.components.GoatTextField
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.localizedSettingsText
import si.goat.mobile.features.settings.machines.DetailActionRow
import si.goat.mobile.features.settings.machines.DetailSectionCard

/** Settings > a machine > 1Password accounts. */
@Composable
fun SecretProvidersScreen(environmentId: String, coreClient: GoatCoreClient, actions: SettingsActions) {
    val connections by coreClient.pairingHost.connections.collectAsStateWithLifecycle()
    val text = rememberSecretProvidersText()
    val machine = connections.environments.firstOrNull { it.environmentId == environmentId }?.label ?: text.thisComputer
    val client = remember(coreClient, environmentId) { liveSecretProvidersClient(coreClient, environmentId) }
    val controller = remember(client) { client?.let(::SecretProvidersController) }
    LaunchedEffect(controller) { controller?.load() }
    SecretProvidersPage(machine, controller, onBack = actions.back)
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun SecretProvidersPage(machine: String, controller: SecretProvidersController?, onBack: () -> Unit) {
    val text = rememberSecretProvidersText()
    val scope = rememberCoroutineScope()
    var isAdding by remember { mutableStateOf(false) }
    var openId by remember { mutableStateOf<String?>(null) }
    Column(Modifier.fillMaxSize().statusBarsPadding().navigationBarsPadding()) {
        Row(Modifier.fillMaxWidth().heightIn(min = GoatTokens.HeaderRowHeight).padding(end = 16.dp), verticalAlignment = Alignment.CenterVertically) {
            IconButton(onClick = onBack) {
                Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = localizedSettingsText("Back"), tint = GoatTheme.colors.foreground)
            }
            Text(text.title, style = MaterialTheme.typography.titleLarge, color = GoatTheme.colors.foreground)
        }
        SecretProvidersList(
            machine = machine,
            controller = controller,
            onAdd = { controller?.clearProblem(); isAdding = true },
            onOpen = { controller?.clearProblem(); openId = it.id },
            onRetry = { scope.launch { controller?.load() } },
        )
    }
    if (controller == null) return
    val account = openId?.let { id -> controller.accounts?.firstOrNull { it.id == id } }
    if (isAdding || account != null) {
        val close = { isAdding = false; openId = null; controller.clearProblem() }
        GoatModalSheet(
            onDismissRequest = close,
            sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
            title = if (account == null) text.add else text.edit,
            onClose = close,
        ) {
            SecretProviderEditor(machine, controller, account, onDone = close)
        }
    }
    controller.removal?.let { RemovalDialog(it, controller) }
}

@Composable
internal fun SecretProvidersList(
    machine: String,
    controller: SecretProvidersController?,
    onAdd: () -> Unit,
    onOpen: (OnePasswordAccount) -> Unit,
    onRetry: () -> Unit,
) {
    val text = rememberSecretProvidersText()
    val colors = GoatTheme.colors
    val accounts = controller?.accounts
    LazyColumn(
        Modifier.fillMaxSize(),
        contentPadding = PaddingValues(horizontal = 20.dp, vertical = 16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        item {
            when {
                accounts != null -> DetailSectionCard(machine) {
                    if (accounts.isEmpty()) {
                        Text(text.empty(machine), Modifier.padding(16.dp), style = GoatTheme.type.body, color = colors.foregroundMuted)
                        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                    }
                    accounts.forEach { account ->
                        AccountRow(account) { onOpen(account) }
                        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                    }
                    DetailActionRow(text.add, leadingIcon = Icons.Outlined.Add, onClick = onAdd)
                }
                controller?.problem == null && controller != null ->
                    Text(text.loading, Modifier.padding(8.dp), style = GoatTheme.type.body, color = colors.foregroundMuted)
                else -> DetailSectionCard(machine) {
                    val problem = controller?.problem ?: ProvidersProblem.OFFLINE
                    Text(text.problem(problem, machine), Modifier.padding(16.dp), style = GoatTheme.type.body, color = colors.foregroundMuted)
                    if (controller != null) {
                        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                        DetailActionRow(text.retry, onClick = onRetry)
                    }
                }
            }
        }
        if (accounts != null) {
            item { Text(text.intro, Modifier.padding(horizontal = 8.dp), style = GoatTheme.type.caption, color = colors.foregroundMuted) }
        }
    }
}

@Composable
private fun AccountRow(account: OnePasswordAccount, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 60.dp)
            .clickable(role = Role.Button, onClick = onClick)
            .padding(horizontal = 16.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(account.title, style = GoatTheme.type.body, color = colors.foreground)
            Text(listOfNotNull(account.account, account.vault).joinToString(" · "), style = GoatTheme.type.caption, color = colors.foregroundMuted)
        }
        Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, contentDescription = null, tint = colors.foregroundTertiary)
    }
}

/** Adds an account, or changes, tests and removes [account]. */
@Composable
internal fun SecretProviderEditor(machine: String, controller: SecretProvidersController, account: OnePasswordAccount?, onDone: () -> Unit) {
    val text = rememberSecretProvidersText()
    val colors = GoatTheme.colors
    val scope = rememberCoroutineScope()
    val key = account?.id
    var id by remember(key) { mutableStateOf(account?.id.orEmpty()) }
    var address by remember(key) { mutableStateOf(account?.account.orEmpty()) }
    var label by remember(key) { mutableStateOf(account?.label.orEmpty()) }
    var vault by remember(key) { mutableStateOf(account?.vault.orEmpty()) }
    if (account != null) LaunchedEffect(key) { controller.loadUses(account) }
    val draft = OnePasswordAccount(
        id = id.trim(), account = address.trim(),
        label = label.trim().ifEmpty { null }, vault = vault.trim().ifEmpty { null },
    )
    val code = KeyboardOptions(autoCorrectEnabled = false, keyboardType = KeyboardType.Ascii)
    Column(
        Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = GoatLayout.ScreenHorizontalPadding).padding(bottom = 20.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        if (account == null) {
            AccountField(text.idField, id, code) { id = it }
            Text(text.idHint, style = GoatTheme.type.caption, color = colors.foregroundMuted)
        }
        AccountField(text.accountField, address, code) { address = it }
        AccountField(text.labelField, label) { label = it }
        AccountField(text.vaultField, vault) { vault = it }
        controller.problem?.let {
            Text(
                text.problem(it, machine), Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                style = GoatTheme.type.caption, color = colors.danger,
            )
        }
        GoatPrimaryButton(
            text = if (controller.isSaving) text.saving else text.save,
            enabled = !controller.isSaving && draft.id.isNotEmpty() && draft.account.isNotEmpty() && draft != account,
            fullWidth = true,
            onClick = { scope.launch { if (controller.save(draft, isNew = account == null)) onDone() } },
        )
        if (account != null) SavedAccountActions(controller, account)
    }
}

/** The label stays above the field, because three filled fields without one all look alike. */
@Composable
private fun AccountField(label: String, value: String, keyboard: KeyboardOptions = KeyboardOptions.Default, onChange: (String) -> Unit) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(label, Modifier.clearAndSetSemantics {}, style = GoatTheme.type.caption, color = GoatTheme.colors.foregroundMuted)
        GoatTextField(value, onChange, placeholder = "", keyboardOptions = keyboard, contentDescription = label)
    }
}

@Composable
private fun SavedAccountActions(controller: SecretProvidersController, account: OnePasswordAccount) {
    val text = rememberSecretProvidersText()
    val colors = GoatTheme.colors
    val scope = rememberCoroutineScope()
    val isTesting = controller.testingId == account.id
    GoatSecondaryButton(
        text = text.test,
        enabled = controller.testingId == null && !controller.isSaving,
        fullWidth = true,
        onClick = { scope.launch { controller.test(account) } },
    )
    val result = controller.tests[account.id]
    if (isTesting || result != null) {
        Text(
            if (isTesting || result == null) text.testing else text.result(result),
            Modifier.semantics { liveRegion = LiveRegionMode.Polite },
            style = GoatTheme.type.caption,
            color = if (isTesting || result == ProviderTestResult.OK) colors.foregroundMuted else colors.danger,
        )
    }
    controller.uses[account.id]?.let { uses ->
        DetailSectionCard(text.usedBy) {
            Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                if (uses.isEmpty()) Text(text.unused, style = GoatTheme.type.body, color = colors.foregroundMuted)
                uses.forEach { Text(text.use(it), style = GoatTheme.type.body, color = colors.foreground) }
            }
        }
    }
    Surface(color = colors.card, shape = RoundedCornerShape(GoatRadius.InsetSection)) {
        DetailActionRow(text.remove, disabled = controller.isSaving, destructive = true) { controller.askToRemove(account) }
    }
}

@Composable
private fun RemovalDialog(removal: SecretProvidersController.Removal, controller: SecretProvidersController) {
    val text = rememberSecretProvidersText()
    val colors = GoatTheme.colors
    val scope = rememberCoroutineScope()
    AlertDialog(
        onDismissRequest = controller::cancelRemoval,
        containerColor = colors.card,
        title = { Text(text.removeTitle(removal.account.title), style = GoatTheme.type.rowTitle, color = colors.foreground) },
        text = { Text(text.removeMessage(removal.uses), style = GoatTheme.type.body, color = colors.foregroundMuted) },
        dismissButton = {
            TextButton(onClick = controller::cancelRemoval, Modifier.heightIn(min = GoatTokens.MinTouchTarget)) { Text(text.cancel, color = colors.foregroundMuted) }
        },
        confirmButton = {
            TextButton(onClick = { scope.launch { controller.confirmRemoval() } }, Modifier.heightIn(min = GoatTokens.MinTouchTarget), enabled = !controller.isSaving) {
                Text(if (removal.uses.isEmpty()) text.remove else text.removeAnyway, color = colors.danger)
            }
        },
    )
}
