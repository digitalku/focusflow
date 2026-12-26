package com.digitalku.focusflow.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.FormatListBulleted
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.outlined.Home
import androidx.compose.material.icons.outlined.Inbox
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.AssistChip
import androidx.compose.material3.DatePicker
import androidx.compose.material3.DatePickerDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberDatePickerState
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.digitalku.focusflow.AppModel
import com.digitalku.focusflow.core.OutlineLine
import com.digitalku.focusflow.core.Ref
import com.digitalku.focusflow.core.Repeat
import com.digitalku.focusflow.core.TagLine
import com.digitalku.focusflow.core.TagRef
import java.time.DayOfWeek
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneOffset
import java.time.temporal.TemporalAdjusters
import kotlinx.serialization.json.put

@Composable
private fun PickLine(
    icon: ImageVector?, text: String, depth: Int = 0, enabled: Boolean = true,
    checked: Boolean = false, dot: androidx.compose.ui.graphics.Color? = null, onClick: () -> Unit,
) {
    Row(
        Modifier.fillMaxWidth().clickable(enabled, onClick = onClick).heightIn(min = 48.dp)
            .padding(start = (24 + 20 * depth).dp, end = 24.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (icon != null) Icon(icon, null, Modifier.size(20.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
        if (dot != null) Box(Modifier.size(12.dp).background(dot, CircleShape))
        Spacer(Modifier.width(14.dp))
        Text(
            text, Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis,
            color = if (enabled) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant,
        )
        if (checked) Icon(Icons.Default.Check, "Selected", tint = MaterialTheme.colorScheme.primary)
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun PickSheet(title: String, onClose: () -> Unit, query: String, onQuery: (String) -> Unit, content: @Composable () -> Unit) {
    ModalBottomSheet(onClose, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(Modifier.fillMaxHeight(0.85f)) {
            Text(title, Modifier.padding(horizontal = 24.dp), style = MaterialTheme.typography.titleLarge)
            OutlinedTextField(
                query, onQuery, Modifier.fillMaxWidth().padding(horizontal = 24.dp, vertical = 10.dp),
                singleLine = true, placeholder = { Text("Search") },
            )
            content()
        }
    }
}

/** Where an action goes: the Inbox (null) or a project. */
@Composable
fun ParentPicker(model: AppModel, onClose: () -> Unit, exclude: String? = null, onPick: (Ref?) -> Unit) {
    val lines = read(model) { model.core.get<List<OutlineLine>>("outline") }.orEmpty().filter { it.id != exclude }
    var query by remember { mutableStateOf("") }
    PickSheet("Move to", onClose, query, { query = it }) {
        LazyColumn {
            if (query.isBlank()) item { PickLine(Icons.Outlined.Inbox, "Inbox") { onPick(null) } }
            val found = if (query.isBlank()) lines
            else lines.filter { !it.folder && it.name.contains(query.trim(), ignoreCase = true) }
            items(found, key = { it.id }) { l ->
                PickLine(
                    if (l.folder) Icons.Outlined.Folder else Icons.AutoMirrored.Outlined.FormatListBulleted, l.name,
                    if (query.isBlank()) l.depth else 0, enabled = !l.folder,
                ) { onPick(Ref(l.id, l.name, isProject = true)) }
            }
        }
    }
}

/** Where a project goes: the top level (null) or a folder. */
@Composable
fun FolderPicker(model: AppModel, onClose: () -> Unit, onPick: (Ref?) -> Unit) {
    val lines = read(model) { model.core.get<List<OutlineLine>>("outline") }.orEmpty().filter { it.folder }
    var query by remember { mutableStateOf("") }
    PickSheet("Folder", onClose, query, { query = it }) {
        LazyColumn {
            item { PickLine(Icons.Outlined.Home, "Top level") { onPick(null) } }
            items(lines.filter { it.name.contains(query.trim(), ignoreCase = true) }, key = { it.id }) { l ->
                PickLine(Icons.Outlined.Folder, l.name, l.depth) { onPick(Ref(l.id, l.name)) }
            }
        }
    }
}

/** Tick tags; a name that is not there yet can be added. */
@Composable
fun TagPicker(model: AppModel, selected: Set<String>, onClose: () -> Unit, onToggle: (TagRef, Boolean) -> Unit) {
    val lines = read(model) { model.core.get<List<TagLine>>("tags") }.orEmpty()
    var query by remember { mutableStateOf("") }
    val name = query.trim()
    PickSheet("Tags", onClose, query, { query = it }) {
        LazyColumn {
            items(lines.filter { it.name.contains(name, ignoreCase = true) }, key = { it.id }) { l ->
                PickLine(
                    null, l.name, if (name.isEmpty()) l.depth else 0, checked = l.id in selected,
                    dot = tagColor(l.color) ?: MaterialTheme.colorScheme.outline,
                ) { onToggle(TagRef(l.id, l.name, l.color), l.id !in selected) }
            }
            if (name.isNotEmpty() && lines.none { it.name.equals(name, ignoreCase = true) }) {
                item {
                    PickLine(Icons.Default.Add, "New tag “$name”") {
                        model.act("add_tag", then = { r -> r.id?.let { onToggle(TagRef(it, name), true) } }) {
                            put("name", name)
                        }
                        query = ""
                    }
                }
            }
        }
    }
}

/** A date with the usual picks on top. Gives `2026-12-18`, or null to clear. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun DateDialog(title: String, current: String?, onClose: () -> Unit, onPick: (String?) -> Unit) {
    val today = LocalDate.now()
    val state = rememberDatePickerState(
        initialSelectedDateMillis = (current?.let(LocalDate::parse) ?: today)
            .atStartOfDay(ZoneOffset.UTC).toInstant().toEpochMilli(),
    )
    DatePickerDialog(
        onDismissRequest = onClose,
        confirmButton = {
            TextButton({
                state.selectedDateMillis?.let {
                    onPick(Instant.ofEpochMilli(it).atZone(ZoneOffset.UTC).toLocalDate().toString())
                }
            }) { Text("Set") }
        },
        dismissButton = {
            if (current != null) TextButton({ onPick(null) }) { Text("Clear") }
            TextButton(onClose) { Text("Cancel") }
        },
    ) {
        DatePicker(
            state,
            title = {
                Column(Modifier.padding(start = 24.dp, end = 12.dp, top = 16.dp)) {
                    Text(title, style = MaterialTheme.typography.labelLarge)
                    Row(
                        Modifier.horizontalScroll(rememberScrollState()).padding(top = 6.dp),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        val picks = listOf(
                            "Today" to today,
                            "Tomorrow" to today.plusDays(1),
                            "Monday" to today.with(TemporalAdjusters.next(DayOfWeek.MONDAY)),
                            "In a week" to today.plusWeeks(1),
                        )
                        for ((label, date) in picks) AssistChip({ onPick(date.toString()) }, { Text(label) })
                    }
                }
            },
            headline = null,
            showModeToggle = false,
        )
    }
}

@Composable
fun RepeatDialog(current: Repeat?, onClose: () -> Unit, onPick: (Repeat?) -> Unit) {
    var every by remember { mutableStateOf((current?.interval ?: 1).toString()) }
    var unit by remember { mutableStateOf(current?.unit ?: "week") }
    var from by remember { mutableStateOf(current?.from ?: "schedule") }
    val n = every.toIntOrNull()?.takeIf { it in 1..999 }
    AlertDialog(
        onDismissRequest = onClose,
        title = { Text("Repeat") },
        text = {
            Column {
                OutlinedTextField(
                    every, { every = it.filter(Char::isDigit).take(3) }, Modifier.fillMaxWidth(),
                    label = { Text("Every") }, singleLine = true, isError = n == null,
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                )
                Choice("", listOf("day" to "Days", "week" to "Weeks", "month" to "Months"), unit) { unit = it }
                Choice(
                    "Next start counts from", listOf("schedule" to "Schedule", "completion" to "Completion"), from,
                ) { from = it }
            }
        },
        confirmButton = {
            TextButton({ n?.let { onPick(Repeat(unit, it, from)) } }, enabled = n != null) { Text("Set") }
        },
        dismissButton = {
            Row {
                if (current != null) TextButton({ onPick(null) }) { Text("Stop repeating") }
                TextButton(onClose) { Text("Cancel") }
            }
        },
    )
}
