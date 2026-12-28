package si.goat.mobile.features.settings.about

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.automirrored.rounded.OpenInNew
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import kotlinx.coroutines.Dispatchers
import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.SettingsTarget
import si.goat.mobile.features.settings.localizedSettingsText

/**
 * Open source licenses list screen with package search, flat manifest-ordered package list,
 * and detail push (RN features/settings/SettingsOpenSourceLicensesRouteScreen.tsx:84-205).
 */
@Composable
fun SettingsOpenSourceLicensesScreen(
    manifestSource: SettingsLicenseManifestSource,
    actions: SettingsActions,
    modifier: Modifier = Modifier,
) {
    val vm: SettingsLicensesViewModel = viewModel(
        factory = object : ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST")
            override fun <T : ViewModel> create(modelClass: Class<T>): T =
                SettingsLicensesViewModel(manifestSource, Dispatchers.IO) as T
        },
    )
    SettingsOpenSourceLicensesScreen(viewModel = vm, actions = actions, modifier = modifier)
}

@Composable
fun SettingsOpenSourceLicensesScreen(
    viewModel: SettingsLicensesViewModel,
    actions: SettingsActions,
    modifier: Modifier = Modifier,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val colors = GoatTheme.colors
    LaunchedEffect(viewModel) {
        if (viewModel.uiState.value.loadState is SettingsLicensesLoadState.Loading) {
            viewModel.load()
        }
    }

    Column(
        modifier
            .fillMaxSize()
            .windowInsetsPadding(WindowInsets.statusBars)
            .navigationBarsPadding()
            .imePadding(),
    ) {
        LicenseTopBar(title = localizedSettingsText(SettingsLicenseCopy.LIST_TITLE), onBack = actions.back)

        when (state.loadState) {
            SettingsLicensesLoadState.Loading -> {
                Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                    CircularProgressIndicator(
                        color = colors.foreground,
                        strokeWidth = 2.dp,
                        modifier = Modifier.size(28.dp),
                    )
                }
            }
            SettingsLicensesLoadState.Unavailable -> {
                Box(
                    modifier = Modifier
                        .fillMaxSize()
                        .padding(horizontal = 24.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        text = localizedSettingsText(SettingsLicenseCopy.BUILD_UNAVAILABLE),
                        style = MaterialTheme.typography.bodyLarge,
                        color = colors.foregroundMuted,
                        textAlign = TextAlign.Center,
                    )
                }
            }
            is SettingsLicensesLoadState.Loaded -> {
                val entries = state.filteredEntries
                val listState = rememberLazyListState()
                val keyboardController = LocalSoftwareKeyboardController.current
                LaunchedEffect(listState.isScrollInProgress) {
                    if (listState.isScrollInProgress) keyboardController?.hide()
                }
                LazyColumn(
                    state = listState,
                    modifier = Modifier.fillMaxSize(),
                    contentPadding = PaddingValues(bottom = 24.dp),
                ) {
                    item(key = "license-search") {
                        Box(modifier = Modifier.padding(start = 20.dp, end = 20.dp, top = 16.dp, bottom = 20.dp)) {
                            LicenseSearchField(
                                query = state.query,
                                onQueryChange = viewModel::setQuery,
                            )
                        }
                    }
                    if (entries.isEmpty()) {
                        item(key = "license-no-match") {
                            Box(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(horizontal = 24.dp, vertical = 48.dp),
                                contentAlignment = Alignment.Center,
                            ) {
                                Text(
                                    text = localizedSettingsText(SettingsLicenseCopy.NO_MATCH),
                                    style = MaterialTheme.typography.bodyLarge,
                                    color = colors.foregroundMuted,
                                    textAlign = TextAlign.Center,
                                )
                            }
                        }
                    } else {
                        items(entries, key = { it.entryKey }) { entry ->
                            val target = SettingsTarget.License(entry.entryKey)
                            val canOpen = actions.canOpen(target)
                            Column(modifier = Modifier.fillMaxWidth().background(colors.card)) {
                                LicensePackageRow(
                                    entry = entry,
                                    clickable = canOpen,
                                    onClick = { if (canOpen) actions.open(target) },
                                )
                                HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.border)
                            }
                        }
                    }
                }
            }
        }
    }
}

/**
 * Full license notice detail screen (RN SettingsOpenSourceLicenseRouteScreen,
 * SettingsOpenSourceLicensesRouteScreen.tsx:209-274).
 */
@Composable
fun SettingsLicenseScreen(
    entryKey: String,
    manifestSource: SettingsLicenseManifestSource,
    actions: SettingsActions,
    modifier: Modifier = Modifier,
) {
    val vm: SettingsLicensesViewModel = viewModel(
        key = "license-detail-$entryKey",
        factory = object : ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST")
            override fun <T : ViewModel> create(modelClass: Class<T>): T =
                SettingsLicensesViewModel(manifestSource, Dispatchers.IO) as T
        },
    )
    SettingsLicenseScreen(entryKey = entryKey, viewModel = vm, actions = actions, modifier = modifier)
}

@Composable
fun SettingsLicenseScreen(
    entryKey: String,
    viewModel: SettingsLicensesViewModel,
    actions: SettingsActions,
    modifier: Modifier = Modifier,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val colors = GoatTheme.colors
    LaunchedEffect(viewModel) {
        if (viewModel.uiState.value.loadState is SettingsLicensesLoadState.Loading) {
            viewModel.load()
        }
    }

    Column(
        modifier
            .fillMaxSize()
            .windowInsetsPadding(WindowInsets.statusBars)
            .navigationBarsPadding()
            .imePadding(),
    ) {
        LicenseTopBar(title = localizedSettingsText(SettingsLicenseCopy.DETAIL_TITLE), onBack = actions.back)

        when (state.loadState) {
            SettingsLicensesLoadState.Loading -> {
                Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                    CircularProgressIndicator(
                        color = colors.foreground,
                        strokeWidth = 2.dp,
                        modifier = Modifier.size(28.dp),
                    )
                }
            }
            SettingsLicensesLoadState.Unavailable,
            is SettingsLicensesLoadState.Loaded,
            -> {
                val entry = state.entryFor(entryKey)
                if (entry == null) {
                    Box(
                        modifier = Modifier
                            .fillMaxSize()
                            .padding(horizontal = 24.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            text = localizedSettingsText(SettingsLicenseCopy.NOTICE_UNAVAILABLE),
                            style = MaterialTheme.typography.bodyLarge,
                            color = colors.foregroundMuted,
                            textAlign = TextAlign.Center,
                        )
                    }
                } else {
                    Column(
                        modifier = Modifier
                            .fillMaxSize()
                            .verticalScroll(rememberScrollState())
                            .padding(start = 20.dp, end = 20.dp, top = 16.dp, bottom = 36.dp),
                        verticalArrangement = Arrangement.spacedBy(20.dp),
                    ) {
                        Column(
                            modifier = Modifier.padding(horizontal = 4.dp),
                            verticalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Text(
                                text = entry.name,
                                style = MaterialTheme.typography.headlineSmall.copy(fontSize = 24.sp, fontWeight = FontWeight.SemiBold),
                                color = colors.foreground,
                            )
                            if (entry.detailSubtitle.isNotEmpty()) {
                                Text(
                                    text = entry.copy(
                                        bundles = entry.bundles.map { localizedSettingsText(SettingsLicenseCatalog.localizedBundle(it)) },
                                    ).detailSubtitle,
                                    style = MaterialTheme.typography.bodyLarge,
                                    color = colors.foregroundMuted,
                                )
                            }
                            entry.safeSourceUrl?.let { sourceUrl ->
                                val sourceLabel = localizedSettingsText(SettingsLicenseCopy.PROJECT_SOURCE)
                                val sourceHint = localizedSettingsText(SettingsLicenseCopy.PROJECT_SOURCE_HINT)
                                Row(
                                    modifier = Modifier
                                        .heightIn(min = GoatTokens.MinTouchTarget)
                                        .semantics(mergeDescendants = true) {
                                            contentDescription = "$sourceLabel, $sourceHint"
                                        }
                                        .clickable(role = Role.Button) {
                                            runCatching { actions.open(SettingsTarget.Url(sourceUrl)) }
                                        }
                                        .padding(vertical = 8.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                                ) {
                                    Text(
                                        text = localizedSettingsText(SettingsLicenseCopy.PROJECT_SOURCE),
                                        style = MaterialTheme.typography.bodyLarge.copy(fontWeight = FontWeight.Medium),
                                        color = colors.foreground,
                                    )
                                    Icon(
                                        imageVector = Icons.AutoMirrored.Rounded.OpenInNew,
                                        contentDescription = null,
                                        tint = colors.foreground,
                                        modifier = Modifier.size(16.dp),
                                    )
                                }
                            }
                        }

                        Surface(
                            color = colors.card,
                            shape = RoundedCornerShape(GoatRadius.InsetSection),
                            modifier = Modifier
                                .fillMaxWidth()
                                .border(GoatLayout.BorderWidth, colors.border, RoundedCornerShape(GoatRadius.InsetSection)),
                        ) {
                            GoatSelectionContainer {
                                Text(
                                    text = entry.noticeText,
                                    style = GoatTokens.MonoStyle.copy(fontSize = 14.sp, lineHeight = 20.sp),
                                    color = colors.foreground,
                                    modifier = Modifier.padding(16.dp),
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
private fun LicenseTopBar(title: String, onBack: () -> Unit) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.HeaderRowHeight)
            .padding(end = 16.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        IconButton(onClick = onBack) {
            Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = localizedSettingsText("Back"), tint = colors.foreground)
        }
        Text(
            text = title,
            style = MaterialTheme.typography.titleLarge,
            color = colors.foreground,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

@Composable
private fun LicenseSearchField(
    query: String,
    onQueryChange: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    val focusRequester = remember { FocusRequester() }
    val searchA11y = localizedSettingsText(SettingsLicenseCopy.SEARCH_A11Y)
    OutlinedTextField(
        value = query,
        onValueChange = onQueryChange,
        placeholder = {
            Text(
                text = localizedSettingsText(SettingsLicenseCopy.SEARCH_PLACEHOLDER),
                color = colors.foregroundTertiary,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        },
        singleLine = true,
        leadingIcon = {
            Icon(
                imageVector = Icons.Rounded.Search,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier.size(18.dp),
            )
        },
        trailingIcon = if (query.isNotEmpty()) {
            {
                IconButton(
                    onClick = {
                        onQueryChange("")
                        runCatching { focusRequester.requestFocus() }
                    },
                    modifier = Modifier.size(GoatTokens.MinTouchTarget),
                ) {
                    Icon(
                        imageVector = Icons.Rounded.Close,
                        contentDescription = localizedSettingsText(SettingsLicenseCopy.CLEAR_SEARCH_A11Y),
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(18.dp),
                    )
                }
            }
        } else {
            null
        },
        shape = RoundedCornerShape(GoatRadius.SearchField),
        colors = OutlinedTextFieldDefaults.colors(
            focusedBorderColor = colors.focus,
            unfocusedBorderColor = colors.border,
            focusedContainerColor = colors.card,
            unfocusedContainerColor = colors.card,
            focusedTextColor = colors.foreground,
            unfocusedTextColor = colors.foreground,
        ),
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .focusRequester(focusRequester)
            .semantics { contentDescription = searchA11y },
    )
}

@Composable
private fun LicensePackageRow(
    entry: SettingsLicenseEntry,
    clickable: Boolean,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    val rowA11y = if (entry.rowDescription.isNotEmpty()) {
        "${entry.name}, ${entry.rowDescription}"
    } else {
        entry.name
    }
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 56.dp)
            .semantics(mergeDescendants = true) { contentDescription = rowA11y }
            .then(if (clickable) Modifier.clickable(role = Role.Button, onClick = onClick) else Modifier)
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(
                text = entry.name,
                style = MaterialTheme.typography.bodyLarge,
                color = colors.foreground,
            )
            if (entry.rowDescription.isNotEmpty()) {
                Text(
                    text = entry.rowDescription,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
            }
        }
        if (clickable) {
            Spacer(Modifier.width(8.dp))
            Icon(
                imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                contentDescription = null,
                tint = colors.foregroundTertiary,
            )
        }
    }
}
