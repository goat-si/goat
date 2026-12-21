package si.goat.mobile.gallery

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Delete
import androidx.compose.material.icons.rounded.Folder
import androidx.compose.material.icons.rounded.Inbox
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.MoreHoriz
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material.icons.rounded.Tune
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatAccountAvatarButton
import si.goat.mobile.designsystem.components.GoatCapsuleDock
import si.goat.mobile.designsystem.components.GoatCard
import si.goat.mobile.designsystem.components.GoatChip
import si.goat.mobile.designsystem.components.GoatComposerAttachButton
import si.goat.mobile.designsystem.components.GoatComposerCapsule
import si.goat.mobile.designsystem.components.GoatComposerFieldText
import si.goat.mobile.designsystem.components.GoatComposerSendButton
import si.goat.mobile.designsystem.components.GoatDockComposer
import si.goat.mobile.designsystem.components.GoatDockItem
import si.goat.mobile.designsystem.components.GoatEmptyState
import si.goat.mobile.designsystem.components.GoatErrorState
import si.goat.mobile.designsystem.components.GoatFeedbackBanner
import si.goat.mobile.designsystem.components.GoatFilterPill
import si.goat.mobile.designsystem.components.GoatFloatingDockLayout
import si.goat.mobile.designsystem.components.GoatFloatingSurface
import si.goat.mobile.designsystem.components.GoatHairline
import si.goat.mobile.designsystem.components.GoatHeaderCircleButton
import si.goat.mobile.designsystem.components.GoatHeaderTitle
import si.goat.mobile.designsystem.components.GoatIconButton
import si.goat.mobile.designsystem.components.GoatInsetSection
import si.goat.mobile.designsystem.components.GoatListRow
import si.goat.mobile.designsystem.components.GoatLoadingSkeleton
import si.goat.mobile.designsystem.components.GoatPillButton
import si.goat.mobile.designsystem.components.GoatPrimaryButton
import si.goat.mobile.designsystem.components.GoatSearchField
import si.goat.mobile.designsystem.components.GoatSecondaryButton
import si.goat.mobile.designsystem.components.GoatSegmentedControl
import si.goat.mobile.designsystem.components.GoatSemanticBadge
import si.goat.mobile.designsystem.components.GoatSheetSurface
import si.goat.mobile.designsystem.components.GoatSwitch
import si.goat.mobile.designsystem.components.GoatSwitchRow
import si.goat.mobile.designsystem.components.GoatTabHeader
import si.goat.mobile.designsystem.components.GoatTextField
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.designsystem.theme.iconMuted

/** One gallery tile: a name for the PNG and the composable it renders. */
internal class GallerySection(val name: String, val content: @Composable () -> Unit)

internal fun dockItems(attention: Boolean = true): List<GoatDockItem> = listOf(
    GoatDockItem("bots", "Bots", { tint -> TabGlyph(R.drawable.ic_goat_bots, tint) }),
    GoatDockItem("threads", "Threads", { tint -> TabGlyph(R.drawable.ic_goat_threads, tint) }),
    GoatDockItem(
        key = "inbox",
        label = "Inbox",
        icon = { tint -> TabGlyph(R.drawable.ic_goat_inbox, tint) },
        showsAttentionDot = attention,
        accessibilityLabel = if (attention) "Inbox, 3 waiting" else "Inbox",
    ),
    GoatDockItem("library", "Library", { tint -> TabGlyph(R.drawable.ic_goat_library, tint) }),
)

@Composable
private fun TabGlyph(res: Int, tint: Color) {
    Icon(painter = painterResource(res), contentDescription = null, tint = tint, modifier = Modifier.size(20.dp))
}

@Composable
private fun Label(text: String) {
    Text(
        text = text,
        style = GoatType.Caption,
        color = GoatTheme.colors.iconMuted,
        modifier = Modifier.padding(start = 4.dp, top = 4.dp, bottom = 2.dp),
    )
}

@Composable
private fun Tile(content: @Composable () -> Unit) {
    Column(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 14.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) { content() }
}

/** Stripes behind floating chrome so the translucent tint and the drop shadow are visible. */
@Composable
private fun BusyBackdrop(content: @Composable () -> Unit) {
    val colors = GoatTheme.colors
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .background(
                Brush.linearGradient(listOf(colors.card, colors.groupedCard, colors.focus.copy(alpha = 0.35f))),
                RoundedCornerShape(16.dp),
            )
            .padding(vertical = 18.dp, horizontal = 0.dp),
    ) { content() }
}

internal val gallerySections: List<GallerySection> = listOf(
    GallerySection("01-header") {
        Column {
            GoatTabHeader(
                leading = { GoatAccountAvatarButton("JK", "Account and connections", {}) },
                trailing = { GoatHeaderCircleButton(Icons.Rounded.Search, "Filter threads", {}) },
                windowInsets = androidx.compose.foundation.layout.WindowInsets(0, 0, 0, 0),
            ) { GoatHeaderTitle("Library") }
            GoatTabHeader(
                leading = { GoatAccountAvatarButton("G", "Account and connections", {}) },
                trailing = { GoatHeaderCircleButton(R.drawable.ic_goat_new_thread, "New thread", {}) },
                windowInsets = androidx.compose.foundation.layout.WindowInsets(0, 0, 0, 0),
            ) { GoatHeaderTitle("Inbox") }
        }
    },
    GallerySection("02-dock") {
        Tile {
            Label("Dock, Threads selected, composer row")
            BusyBackdrop {
                GoatCapsuleDock(
                    items = dockItems(),
                    selectedKey = "threads",
                    onSelect = {},
                    composer = GoatDockComposer("New thread", {}),
                    modifier = Modifier.padding(horizontal = GoatLayout.DockHorizontalInset).fillMaxWidth(),
                )
            }
            Label("Dock, Inbox selected, no composer")
            BusyBackdrop {
                GoatCapsuleDock(
                    items = dockItems(),
                    selectedKey = "inbox",
                    onSelect = {},
                    modifier = Modifier.padding(horizontal = GoatLayout.DockHorizontalInset).fillMaxWidth(),
                )
            }
            Label("Dock, Settings open (no selection)")
            BusyBackdrop {
                GoatCapsuleDock(
                    items = dockItems(attention = false),
                    selectedKey = null,
                    onSelect = {},
                    modifier = Modifier.padding(horizontal = GoatLayout.DockHorizontalInset).fillMaxWidth(),
                )
            }
        }
    },
    GallerySection("03-floating-surface") {
        Tile {
            Label("Floating surface over content")
            BusyBackdrop {
                Row(
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp),
                    horizontalArrangement = Arrangement.spacedBy(14.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    GoatFloatingSurface(modifier = Modifier.size(38.dp)) {
                        Icon(
                            Icons.Rounded.MoreHoriz,
                            contentDescription = null,
                            tint = GoatTheme.colors.foreground,
                            modifier = Modifier.align(Alignment.Center).size(18.dp),
                        )
                    }
                    GoatFloatingSurface(
                        modifier = Modifier.height(44.dp).padding(0.dp),
                        shape = RoundedCornerShape(22.dp),
                    ) {
                        Text(
                            "Floating pill",
                            style = GoatType.Pill,
                            color = GoatTheme.colors.foreground,
                            modifier = Modifier.align(Alignment.Center).padding(horizontal = 18.dp),
                        )
                    }
                    GoatChip(label = "Mac Studio · 2/3", glass = true, trailingIcon = Icons.Rounded.KeyboardArrowDown, onClick = {})
                }
            }
        }
    },
    GallerySection("04-cards-rows") {
        Tile {
            GoatCard {
                Text("Card", style = GoatType.SectionTitle, color = GoatTheme.colors.foreground)
                Text(
                    "Flat opaque card with a 1dp hairline border and 16dp radius.",
                    style = GoatType.Caption,
                    color = GoatTheme.colors.foregroundMuted,
                )
            }
            GoatInsetSection(title = "Appearance", footer = "Follows the system unless you pick one.") {
                GoatListRow(title = "System", subtitle = "Match the device", selected = true, showDivider = true, onClick = {})
                GoatListRow(title = "Light", showDivider = true, onClick = {})
                GoatListRow(
                    title = "Projects",
                    leading = { Icon(Icons.Rounded.Folder, null, tint = GoatTheme.colors.iconMuted) },
                    trailing = { Text("12", style = GoatType.Badge, color = GoatTheme.colors.foregroundMuted) },
                    onClick = {},
                )
            }
        }
    },
    GallerySection("05-chips-pills") {
        Tile {
            Label("Chips")
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                GoatChip(label = "All", selected = true, onClick = {})
                GoatChip(label = "Running", onClick = {})
                GoatChip(label = "Main", trailingIcon = Icons.Rounded.KeyboardArrowDown, onClick = {})
                GoatChip(label = "Off", enabled = false, onClick = {})
            }
            Label("Filter pills")
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                GoatFilterPill(label = "Needs you", selected = true, onClick = {}, count = 3)
                GoatFilterPill(label = "All", selected = false, onClick = {}, count = 12)
                GoatFilterPill(label = "Done", selected = false, onClick = {})
            }
            Label("Badges")
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                val c = GoatTheme.colors
                GoatSemanticBadge("Open", c.prOpenSurface, c.prOpen, dotColor = c.prOpen)
                GoatSemanticBadge("Merged", c.prMergedSurface, c.prMerged)
                GoatSemanticBadge("Draft", c.prDraftSurface, c.prDraft)
            }
        }
    },
    GallerySection("06-buttons") {
        Tile {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                GoatPrimaryButton(text = "Approve", onClick = {})
                GoatSecondaryButton(text = "Details", onClick = {})
                GoatSecondaryButton(text = "Delete", destructive = true, icon = Icons.Rounded.Delete, onClick = {})
            }
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                GoatPrimaryButton(text = "Disabled", enabled = false, onClick = {})
                GoatSecondaryButton(text = "Disabled", enabled = false, onClick = {})
                GoatPillButton(text = "Retry", icon = Icons.Rounded.Refresh, onClick = {})
            }
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                GoatIconButton(Icons.Rounded.Tune, "Filters", {})
                GoatIconButton(Icons.Rounded.Add, "Add", {}, bordered = false)
                GoatIconButton(Icons.Rounded.Delete, "Delete", {}, destructive = true)
                GoatPrimaryButton(text = "Full width", onClick = {}, fullWidth = true, modifier = Modifier.weight(1f))
            }
        }
    },
    GallerySection("07-segmented-search") {
        Tile {
            GoatSegmentedControl(options = listOf("Files", "Memory", "Artifacts"), selectedIndex = 1, onSelect = {})
            GoatSearchField(query = "", placeholder = "Filter files by name", onQueryChange = {})
            GoatSearchField(query = "design", placeholder = "Filter files by name", onQueryChange = {})
            GoatFeedbackBanner(message = "Offline. Messages wait in the outbox.", isWarning = true, actionLabel = "Retry", onAction = {}, onDismiss = {})
        }
    },
    GallerySection("08-sheet") {
        Column(Modifier.fillMaxWidth().background(Color.Black.copy(alpha = 0.32f)).padding(top = 28.dp)) {
            GoatSheetSurface(title = "Choose model", onClose = {}) {
                GoatListRow(title = "Claude Opus", subtitle = "Anthropic", selected = true, showDivider = true, onClick = {})
                GoatListRow(title = "GPT", subtitle = "OpenAI", showDivider = true, onClick = {})
                GoatListRow(title = "Gemini", subtitle = "Google", onClick = {})
                Box(Modifier.height(16.dp))
            }
        }
    },
    GallerySection("09-composer") {
        Tile {
            Label("Composer, empty")
            GoatComposerCapsule(
                leading = { GoatComposerAttachButton(onClick = {}) },
                field = { GoatComposerFieldText(value = "", onValueChange = {}, placeholder = "Message") },
                action = { GoatComposerSendButton(canSend = false, isRunning = false, onSend = {}, onStop = {}) },
            )
            Label("Composer, draft")
            GoatComposerCapsule(
                leading = { GoatComposerAttachButton(onClick = {}) },
                field = { GoatComposerFieldText(value = "Ship the Android look", onValueChange = {}, placeholder = "Message") },
                action = { GoatComposerSendButton(canSend = true, isRunning = false, onSend = {}, onStop = {}) },
            )
            Label("Composer, expanded, draft while a run streams (Send)")
            GoatComposerCapsule(
                expanded = true,
                leading = { GoatComposerAttachButton(onClick = {}) },
                field = {
                    GoatComposerFieldText(
                        value = "Two lines of draft text so the capsule\nswitches to its expanded layout",
                        onValueChange = {},
                        placeholder = "Message",
                    )
                },
                rail = { GoatChip(label = "Opus · High", onClick = {}) },
                action = { GoatComposerSendButton(canSend = true, isRunning = true, onSend = {}, onStop = {}) },
            )
            Label("Composer, expanded with a staged attachment")
            GoatComposerCapsule(
                expanded = true,
                leading = { GoatComposerAttachButton(onClick = {}) },
                field = { GoatComposerFieldText(value = "", onValueChange = {}, placeholder = "Add a message") },
                rail = { GoatChip(label = "Opus · High", onClick = {}) },
                action = { GoatComposerSendButton(canSend = true, isRunning = false, onSend = {}, onStop = {}) },
                accessory = {
                    Row(modifier = Modifier.padding(start = 12.dp, top = 8.dp)) {
                        GoatChip(label = "screenshot.png", onClick = {}, trailingIcon = Icons.Rounded.Close)
                    }
                },
            )
            Label("Composer, running with no draft (Stop)")
            GoatComposerCapsule(
                leading = { GoatComposerAttachButton(onClick = {}) },
                field = { GoatComposerFieldText(value = "", onValueChange = {}, placeholder = "Message") },
                action = { GoatComposerSendButton(canSend = false, isRunning = true, onSend = {}, onStop = {}) },
            )
        }
    },
    GallerySection("10-inputs") {
        Tile {
            Label("Text fields")
            GoatTextField(value = "", onValueChange = {}, placeholder = "Branch name")
            GoatTextField(value = "ABCD-1234", onValueChange = {}, placeholder = "Pairing code", monospace = true)
            GoatTextField(value = "hunter2", onValueChange = {}, placeholder = "Passphrase", secure = true)
            GoatTextField(value = "main", onValueChange = {}, placeholder = "Branch name", errorMessage = "Branch exists")
            GoatTextField(
                value = "Notes body on two lines\nso the well grows",
                onValueChange = {},
                placeholder = "Write a note",
                singleLine = false,
                minLines = 3,
            )
            Label("Switches")
            Row(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
                GoatSwitch(checked = true, onCheckedChange = {}, contentDescription = "Amend")
                GoatSwitch(checked = false, onCheckedChange = {}, contentDescription = "Force")
                GoatSwitch(checked = true, onCheckedChange = {}, enabled = false, contentDescription = "Locked")
            }
            GoatInsetSection(title = "Notifications") {
                GoatSwitchRow(title = "Needs you", subtitle = "Approvals and questions", checked = true, onCheckedChange = {})
                GoatHairline(startInset = 16.dp)
                GoatSwitchRow(title = "Finished runs", checked = false, onCheckedChange = {})
            }
        }
    },
    GallerySection("11-states") {
        Tile {
            GoatLoadingSkeleton(label = "Loading threads", rowCount = 1)
            GoatErrorState(
                title = "Could not load the thread",
                message = "The host did not answer. Check the connection and try again.",
                onRetry = {},
                secondaryLabel = "Hosts",
                onSecondary = {},
            )
            GoatEmptyState(
                icon = Icons.Rounded.Inbox,
                title = "Nothing needs you",
                subtitle = "Approvals and questions from your threads show up here.",
                actionLabel = "Open threads",
                onAction = {},
            )
        }
    },
    GallerySection("12-narrow-and-dock-layout") {
        Tile {
            Label("Five segments in 200dp scroll instead of shrinking")
            Box(modifier = Modifier.width(200.dp)) {
                GoatSegmentedControl(listOf("Files", "Memory", "Notes", "Media", "Usage"), selectedIndex = 0, onSelect = {})
            }
            Label("Dock in 180dp keeps 48dp tabs")
            Box(modifier = Modifier.width(180.dp)) {
                GoatCapsuleDock(items = dockItems(), selectedKey = "threads", onSelect = {})
            }
            Label("Floating dock layout: rows scroll beneath the dock")
            Box(modifier = Modifier.fillMaxWidth().height(300.dp)) {
                GoatFloatingDockLayout(
                    dock = {
                        GoatCapsuleDock(
                            items = dockItems(),
                            selectedKey = "inbox",
                            onSelect = {},
                            composer = GoatDockComposer("New thread", {}),
                        )
                    },
                ) { padding ->
                    Column(modifier = Modifier.verticalScroll(rememberScrollState()).padding(padding)) {
                        listOf("Ship the Android look", "Review lane A2", "Pair the Mac mini", "Fix the dock").forEach {
                            GoatListRow(title = it, subtitle = "2 min ago", showDivider = true, onClick = {})
                        }
                    }
                }
            }
        }
    },
)
