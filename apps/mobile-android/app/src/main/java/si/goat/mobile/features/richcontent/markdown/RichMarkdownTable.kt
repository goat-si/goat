package si.goat.mobile.features.richcontent.markdown

import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.DisableSelection
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.richcontent.RichContentSharing
import si.goat.mobile.features.richcontent.code.CodeBlockFrame
import si.goat.mobile.features.richcontent.code.CodeBlockHeaderButton
import si.goat.mobile.features.richcontent.marks.InlineMarkScanner
import si.goat.mobile.features.richcontent.selection.SelectionBlock
import si.goat.mobile.navigation.open

@Composable
internal fun RichTableView(table: RichBlock.Table, style: TextStyle) {
    if (table.columnCount == 0) return
    CodeBlockFrame(label = "", actions = { DisableSelection { TableCopyButton(table) } }) {
        TableGrid(table, style)
    }
}

/** "CSV" is the format's name in every language. */
private const val CSV_LABEL = "CSV"

/** Copies the whole table as a Markdown table or as CSV. */
@Composable
private fun TableCopyButton(table: RichBlock.Table) {
    val context = LocalContext.current
    val haptic = LocalHapticFeedback.current
    val colors = GoatTheme.colors
    var open by remember { mutableStateOf(false) }
    fun copy(text: String, label: String) {
        open = false
        RichContentSharing.copyText(context, text, label)
        haptic.performHapticFeedback(HapticFeedbackType.TextHandleMove)
    }
    Box {
        CodeBlockHeaderButton(
            icon = Icons.Outlined.ContentCopy,
            label = stringResource(R.string.action_copy),
            onClick = { open = true },
        )
        DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
            val markdownLabel = stringResource(R.string.artifacts_kind_markdown)
            DropdownMenuItem(text = { Text(markdownLabel) }, onClick = { copy(InlineMarkScanner.strip(tableToMarkdown(table)), markdownLabel) })
            DropdownMenuItem(
                text = { Text(CSV_LABEL) },
                onClick = {
                    val inlineColors = InlineMarkdownColors(colors.link, colors.foreground, colors.groupedCard)
                    copy(tableToCsv(table) { row, column, source -> tableCellText(table, row, column, source, inlineColors) }, CSV_LABEL)
                },
            )
        }
    }
}

/** A cell's text without Markdown: as the document parse read it, or read here when it came from the JVM parser. */
internal fun tableCellText(table: RichBlock.Table, row: Int, column: Int, source: String, colors: InlineMarkdownColors): String =
    table.inlineRows.getOrNull(row)?.getOrNull(column)?.let { InlineMarkScanner.strip(it.text) } ?: inlineMarkdown(source, colors).text

@Composable
private fun TableGrid(table: RichBlock.Table, style: TextStyle) {
    val colors = GoatTheme.colors
    val columns = table.columnCount
    val allRows = remember(table.header, table.rows) { listOf(table.header) + table.rows }
    val rowCount = allRows.size
    // The blocks of a person's message are parsed one by one, so two tables can start at the same place.
    val tableId = remember(table) { 31 * table.sourceOffset + table.hashCode() }
    Box(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()), propagateMinConstraints = true) {
        Layout(
            content = {
                // 1. Row background surfaces (indices 0 until rowCount)
                for (rowIndex in 0 until rowCount) {
                    Box(Modifier.background(if (rowIndex == 0) colors.groupedCard else colors.card))
                }
                // 2. Row horizontal dividers (indices rowCount until 2 * rowCount - 1)
                for (rowIndex in 0 until (rowCount - 1)) {
                    Box(Modifier.background(colors.divider))
                }
                // 3. Synchronized table cells in row-major order
                allRows.forEachIndexed { rowIndex, row ->
                    for (column in 0 until columns) {
                        val alignment = table.alignments.getOrElse(column) { TableColumnAlignment.START }
                        val textAlign = when (alignment) {
                            TableColumnAlignment.START -> TextAlign.Start
                            TableColumnAlignment.CENTER -> TextAlign.Center
                            TableColumnAlignment.END -> TextAlign.End
                        }
                        val cellAlignment = when (alignment) {
                            TableColumnAlignment.START -> Alignment.CenterStart
                            TableColumnAlignment.CENTER -> Alignment.Center
                            TableColumnAlignment.END -> Alignment.CenterEnd
                        }
                        Box(
                            modifier = Modifier.padding(horizontal = 10.dp, vertical = 8.dp),
                            contentAlignment = cellAlignment,
                        ) {
                            MarkdownText(
                                text = row.getOrElse(column) { "" },
                                style = style.copy(
                                    fontWeight = if (rowIndex == 0) FontWeight.SemiBold else style.fontWeight,
                                    textAlign = textAlign,
                                ),
                                modifier = Modifier.fillMaxWidth(),
                                tableCell = true,
                                inline = table.inlineRows.getOrNull(rowIndex)?.getOrNull(column),
                                block = SelectionBlock.Cell(tableId, rowIndex, column),
                            )
                        }
                    }
                }
            },
        ) { measurables, constraints ->
            val minColPx = 96.dp.roundToPx()
            val maxColPx = 240.dp.roundToPx()
            val dividerPx = GoatTokens.BorderWidth.roundToPx().coerceAtLeast(1)
            val dividerOffset = rowCount
            val cellOffset = rowCount + (rowCount - 1).coerceAtLeast(0)

            val colWidths = IntArray(columns) { col ->
                var maxWidth = minColPx
                for (rowIndex in 0 until rowCount) {
                    val intrinsic = measurables[cellOffset + rowIndex * columns + col]
                        .maxIntrinsicWidth(Int.MAX_VALUE)
                    if (intrinsic > maxWidth) maxWidth = intrinsic
                }
                maxWidth.coerceIn(minColPx, maxColPx)
            }

            // A table narrower than the screen shares the rest out, so its rows reach both edges of the card.
            val spare = constraints.minWidth - colWidths.sum()
            if (spare > 0) {
                for (col in 0 until columns) colWidths[col] += spare / columns + if (col < spare % columns) 1 else 0
            }
            val totalWidth = colWidths.sum()
            val cellPlaceables = Array(rowCount) { rowIndex ->
                Array(columns) { col ->
                    measurables[cellOffset + rowIndex * columns + col].measure(
                        Constraints(
                            minWidth = colWidths[col],
                            maxWidth = colWidths[col],
                            minHeight = 0,
                            maxHeight = Constraints.Infinity,
                        ),
                    )
                }
            }
            val rowHeights = IntArray(rowCount) { rowIndex ->
                cellPlaceables[rowIndex].maxOfOrNull { it.height } ?: 0
            }
            val bgPlaceables = Array(rowCount) { rowIndex ->
                measurables[rowIndex].measure(Constraints.fixed(totalWidth, rowHeights[rowIndex]))
            }
            val dividerPlaceables = Array((rowCount - 1).coerceAtLeast(0)) { idx ->
                measurables[dividerOffset + idx].measure(Constraints.fixed(totalWidth, dividerPx))
            }
            val totalHeight = rowHeights.sum() + dividerPlaceables.size * dividerPx

            layout(totalWidth, totalHeight) {
                var y = 0
                for (rowIndex in 0 until rowCount) {
                    val rowHeight = rowHeights[rowIndex]
                    bgPlaceables[rowIndex].placeRelative(0, y)
                    var x = 0
                    for (col in 0 until columns) {
                        val cell = cellPlaceables[rowIndex][col]
                        val cellY = y + ((rowHeight - cell.height) / 2).coerceAtLeast(0)
                        cell.placeRelative(x, cellY)
                        x += colWidths[col]
                    }
                    y += rowHeight
                    if (rowIndex < dividerPlaceables.size) {
                        dividerPlaceables[rowIndex].placeRelative(0, y)
                        y += dividerPx
                    }
                }
            }
        }
    }
}
