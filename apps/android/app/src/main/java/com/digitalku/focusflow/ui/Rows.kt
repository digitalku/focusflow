package com.digitalku.focusflow.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.ExpandLess
import androidx.compose.material.icons.filled.ExpandMore
import androidx.compose.material.icons.filled.Flag
import androidx.compose.material.icons.filled.HourglassEmpty
import androidx.compose.material.icons.filled.Repeat
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.digitalku.focusflow.core.RowData

@Composable
fun SectionTitle(text: String, color: Color = MaterialTheme.colorScheme.primary) {
    Text(
        text,
        Modifier.padding(start = 16.dp, end = 16.dp, top = 20.dp, bottom = 6.dp).semantics { heading() },
        style = MaterialTheme.typography.titleSmall,
        color = color,
    )
}

/** The round check of a task. Its colour says what presses: overdue, due soon, waiting. */
@Composable
fun CheckCircle(row: RowData, onToggle: () -> Unit) {
    val signals = LocalSignals.current
    val scheme = MaterialTheme.colorScheme
    val ring = when {
        row.done -> scheme.outline
        row.overdue -> signals.overdue
        row.waiting -> signals.waiting
        row.dueSoon -> signals.soon
        else -> scheme.outline
    }
    Box(
        Modifier
            .size(48.dp)
            .toggleable(row.done, role = Role.Checkbox, onValueChange = { onToggle() })
            .semantics { contentDescription = "Complete ${row.title}" },
        contentAlignment = Alignment.Center,
    ) {
        val shape = CircleShape
        Box(
            Modifier
                .size(22.dp)
                .then(
                    if (row.status == "completed") Modifier.background(scheme.primary, shape)
                    else Modifier.border(BorderStroke(2.dp, ring), shape),
                ),
            contentAlignment = Alignment.Center,
        ) {
            when {
                row.status == "completed" ->
                    Icon(Icons.Default.Check, null, Modifier.size(16.dp), tint = scheme.onPrimary)
                row.status == "dropped" -> Icon(Icons.Default.Close, null, Modifier.size(14.dp), tint = ring)
                row.waiting -> Icon(Icons.Default.HourglassEmpty, null, Modifier.size(13.dp), tint = ring)
            }
        }
    }
}

@Composable
fun TaskRow(
    row: RowData,
    onToggle: () -> Unit,
    onOpen: () -> Unit,
    onMenu: (() -> Unit)? = null,
    showProject: Boolean = true,
    selected: Boolean = false,
    folded: Boolean = false,
    onFold: (() -> Unit)? = null,
) {
    val signals = LocalSignals.current
    val dim = row.done || row.status in setOf("deferred", "blocked", "on_hold")
    Row(
        Modifier
            .fillMaxWidth()
            .background(if (selected) MaterialTheme.colorScheme.secondaryContainer else Color.Transparent)
            .combinedClickable(onClick = onOpen, onLongClick = onMenu)
            .padding(start = (4 + 24 * row.depth.coerceAtMost(6)).dp, end = 4.dp)
            .heightIn(min = 52.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        CheckCircle(row, onToggle)
        Column(Modifier.weight(1f).padding(vertical = 8.dp).alpha(if (dim) 0.6f else 1f)) {
            Text(
                row.title.ifEmpty { "Untitled" },
                style = MaterialTheme.typography.bodyLarge,
                textDecoration = if (row.done) TextDecoration.LineThrough else null,
                maxLines = 3,
                overflow = TextOverflow.Ellipsis,
            )
            if (row.note.isNotBlank()) {
                Text(
                    row.note,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            val project = if (row.isProject) "Project" else (row.project ?: "Inbox")
                .takeIf { showProject && row.depth == 0 }
            val hasMeta = row.due != null || row.start != null || row.repeats || row.onHold ||
                row.waiting || row.tags.isNotEmpty() || project != null
            if (hasMeta) {
                FlowRow(
                    Modifier.padding(top = 3.dp),
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                    verticalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    row.due?.let {
                        val color = when {
                            row.overdue -> signals.overdue
                            row.dueSoon -> signals.soon
                            else -> MaterialTheme.colorScheme.onSurfaceVariant
                        }
                        Meta("Due ${shortDate(it)}", color)
                    }
                    row.start?.let { Meta("Starts ${shortDate(it)}") }
                    if (row.waiting) Meta("Waiting", signals.waiting)
                    if (row.onHold) Meta("On hold")
                    if (row.repeats) Meta("Repeats", icon = Icons.Default.Repeat)
                    if (project != null) Meta(project, icon = Icons.Outlined.Folder)
                    for (t in row.tags) Meta(t.name, dot = tagColor(t.color) ?: MaterialTheme.colorScheme.outline)
                }
            }
        }
        if (row.flagged) {
            Icon(Icons.Default.Flag, "Flagged", Modifier.padding(horizontal = 8.dp).size(18.dp), tint = signals.flag)
        }
        if (onFold != null && row.hasChildren) {
            IconButton(onFold) {
                Icon(
                    if (folded) Icons.Default.ExpandMore else Icons.Default.ExpandLess,
                    if (folded) "Show what is inside" else "Hide what is inside",
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

@Composable
private fun Meta(
    text: String,
    color: Color = MaterialTheme.colorScheme.onSurfaceVariant,
    icon: ImageVector? = null,
    dot: Color? = null,
) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        if (icon != null) {
            Icon(icon, null, Modifier.size(13.dp), tint = color)
            Spacer(Modifier.width(3.dp))
        }
        if (dot != null) {
            Box(Modifier.size(8.dp).clip(CircleShape).background(dot))
            Spacer(Modifier.width(4.dp))
        }
        Text(text, style = MaterialTheme.typography.labelMedium, color = color, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

@Composable
fun Empty(title: String, hint: String) {
    Column(
        Modifier.fillMaxWidth().padding(horizontal = 40.dp, vertical = 96.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Text(title, style = MaterialTheme.typography.titleMedium)
        Text(
            hint,
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = androidx.compose.ui.text.style.TextAlign.Center,
        )
    }
}
