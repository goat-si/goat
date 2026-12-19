package si.goat.mobile.ui.components

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.Icon
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ExpandMore
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/** Shared inset surface for Library cards; RN features/library/HostMemoryBrowser.tsx:270. */
@Composable
fun GoatLibraryCard(modifier: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) {
    Surface(modifier = modifier.fillMaxWidth(), shape = RoundedCornerShape(GoatTokens.ExpandedCardRadius),
        color = GoatTheme.colors.card, contentColor = GoatTheme.colors.foreground, border = BorderStroke(GoatTokens.BorderWidth, GoatTheme.colors.border)) {
        Column(content = content)
    }
}

/** Shared Library row; RN features/workspace/LibraryTabScreen.tsx:559. */
@Composable
fun GoatLibraryRow(title: String, detail: String, modifier: Modifier = Modifier,
                   onClick: (() -> Unit)? = null, trailing: (@Composable () -> Unit)? = null, leading: @Composable () -> Unit) {
    GoatLibraryCard(modifier.then(if (onClick != null) Modifier.clickable(role = Role.Button, onClick = onClick) else Modifier)) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            leading()
            Column(Modifier.weight(1f)) {
                Text(title, style = MaterialTheme.typography.titleSmall, color = GoatTheme.colors.foreground, maxLines = 1)
                Text(detail, style = MaterialTheme.typography.bodySmall, color = GoatTheme.colors.foregroundMuted)
            }
            trailing?.invoke()
        }
    }
}

/** Library selection chip; RN features/workspace/LibraryTabScreen.tsx:413-448. */
@Composable
fun GoatLibraryChip(label: String, modifier: Modifier = Modifier, onClick: (() -> Unit)? = null) {
    Surface(modifier = modifier.then(if (onClick != null) Modifier.clickable(role = Role.Button, onClick = onClick) else Modifier),
        shape = RoundedCornerShape(50), color = GoatTheme.colors.groupedCard) {
        Row(Modifier.padding(horizontal = 12.dp, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(label, style = MaterialTheme.typography.labelLarge, color = GoatTheme.colors.foreground)
            if (onClick != null) Icon(Icons.Rounded.ExpandMore, contentDescription = null, modifier = Modifier.size(16.dp))
        }
    }
}

/** Source presentation from RN features/artifacts/ArtifactsBrowser.tsx:158-174. */
@Composable
fun GoatLibrarySource(text: String, language: String) {
    GoatLibraryCard {
        Column(Modifier.padding(16.dp)) {
            Text(language, style = MaterialTheme.typography.labelMedium, color = GoatTheme.colors.foregroundMuted)
            Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(text.lines().indices.joinToString("\n") { (it + 1).toString() },
                    modifier = Modifier.clearAndSetSemantics {}, fontFamily = androidx.compose.ui.text.font.FontFamily.Monospace, color = GoatTheme.colors.foregroundMuted)
                SelectionContainer { Text(text, fontFamily = androidx.compose.ui.text.font.FontFamily.Monospace, color = GoatTheme.colors.foreground) }
            }
        }
    }
}

/** Section labels from RN features/artifacts/ArtifactsBrowser.tsx:912-920. */
@Composable
fun GoatLibrarySectionHeader(label: String) {
    Text(label, style = MaterialTheme.typography.labelMedium, color = GoatTheme.colors.foregroundMuted)
}

/** RN features/threads/NativeChartCard.tsx:165-176. */
@Composable
fun GoatLibraryChartFallback(text: String) {
    GoatLibraryCard { Text(text, Modifier.padding(16.dp), fontFamily = androidx.compose.ui.text.font.FontFamily.Monospace, color = GoatTheme.colors.foreground) }
}

/** RN features/artifacts/ArtifactsBrowser.tsx:186. */
@Composable
fun GoatLibraryIcon(icon: androidx.compose.ui.graphics.vector.ImageVector) {
    Surface(modifier = Modifier.size(40.dp), shape = RoundedCornerShape(12.dp), color = GoatTheme.colors.groupedCard) {
        Box(contentAlignment = Alignment.Center) { Icon(icon, contentDescription = null, modifier = Modifier.size(17.dp), tint = GoatTheme.colors.foreground) }
    }
}

/** RN features/artifacts/ArtifactsBrowser.tsx:756-807. */
@OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)
@Composable
fun GoatLibrarySheet(onDismiss: () -> Unit, content: @Composable ColumnScope.() -> Unit) {
    androidx.compose.material3.ModalBottomSheet(
        onDismissRequest = onDismiss,
        shape = RoundedCornerShape(topStart = GoatTokens.ExpandedCardRadius, topEnd = GoatTokens.ExpandedCardRadius),
        containerColor = GoatTheme.colors.card,
        contentColor = GoatTheme.colors.foreground,
        content = content,
    )
}
