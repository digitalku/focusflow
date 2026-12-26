package com.digitalku.focusflow.ui

import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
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
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.automirrored.outlined.Label
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Flag
import androidx.compose.material.icons.outlined.Event
import androidx.compose.material.icons.outlined.Flag
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.outlined.PlayCircle
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.TextField
import androidx.compose.material3.TextFieldDefaults
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.digitalku.focusflow.AppModel
import com.digitalku.focusflow.Draft

@Composable
fun plainField() = TextFieldDefaults.colors(
    focusedContainerColor = Color.Transparent,
    unfocusedContainerColor = Color.Transparent,
    focusedIndicatorColor = Color.Transparent,
    unfocusedIndicatorColor = Color.Transparent,
)

/** A new task written in the list itself, where it will be. */
@Composable
fun NewTaskRow(model: AppModel) {
    val r = model.row ?: return
    val d = r.task
    Column(Modifier.fillMaxWidth().padding(start = (4 + 24 * r.depth.coerceAtMost(6)).dp, end = 4.dp, bottom = 4.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(48.dp), contentAlignment = Alignment.Center) {
                Box(Modifier.size(22.dp).border(2.dp, MaterialTheme.colorScheme.outlineVariant, CircleShape))
            }
            Box(
                Modifier.weight(1f).border(2.dp, MaterialTheme.colorScheme.primary, MaterialTheme.shapes.extraSmall),
            ) {
                TitleField(d.title, "New task", MaterialTheme.typography.bodyLarge, model::addRow) { model.row = r.copy(task = d.copy(title = it)) }
            }
            if (d.title.isBlank()) IconButton(model::endRow) { Icon(Icons.Default.Close, "Close") }
            else AddButton(model::addRow)
        }
        DraftFields(model, d, Modifier.padding(start = 40.dp)) {
            model.row = if (it.parent != d.parent) r.moveTo(it.parent) else r.copy(task = it)
        }
    }
}

/** Quick entry: a new task from outside the lists. Stays open after adding one, for the next. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun QuickAdd(model: AppModel, start: Draft) {
    var d by remember(start) { mutableStateOf(start) }
    var added by remember(start) { mutableIntStateOf(0) }
    val add = {
        if (d.title.isNotBlank()) {
            model.add(d)
            d = Draft(parent = d.parent, tags = d.tags)
            added++
        }
    }
    ModalBottomSheet({ model.draft = null }, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(Modifier.padding(start = 8.dp, end = 8.dp, bottom = 12.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.weight(1f)) {
                    TitleField(
                        d.title, if (added == 0) "New task" else "${count(added, "task")} added. Next?",
                        MaterialTheme.typography.titleMedium, add,
                    ) { d = d.copy(title = it) }
                }
                AddButton(add, enabled = d.title.isNotBlank())
            }
            TextField(
                d.note, { d = d.copy(note = it) }, Modifier.fillMaxWidth(),
                placeholder = { Text("Note") }, colors = plainField(), maxLines = 5,
                keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Sentences),
            )
            DraftFields(model, d, Modifier.padding(horizontal = 4.dp)) { d = it }
        }
    }
}

@Composable
private fun AddButton(onClick: () -> Unit, enabled: Boolean = true) = IconButton(onClick, enabled = enabled) {
    Icon(
        Icons.AutoMirrored.Filled.Send, "Add task",
        tint = if (enabled) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.outline,
    )
}

/** The title of a new task. Takes the focus; Enter adds the task. */
@Composable
private fun TitleField(text: String, hint: String, style: TextStyle, onAdd: () -> Unit, onChange: (String) -> Unit) {
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    TextField(
        text,
        {
            // Enter on a hardware keyboard comes as a new line.
            onChange(it.replace('\n', ' '))
            if (it.endsWith('\n')) onAdd()
        },
        Modifier.fillMaxWidth().focusRequester(focus),
        placeholder = { Text(hint, style = style) }, textStyle = style, colors = plainField(), maxLines = 4,
        keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Sentences, imeAction = ImeAction.Done),
        keyboardActions = KeyboardActions(onDone = { onAdd() }),
    )
}

/** Start, due, place, tags and flag of a new task, under its title. */
@Composable
private fun DraftFields(model: AppModel, d: Draft, modifier: Modifier, onChange: (Draft) -> Unit) {
    var picking by remember { mutableStateOf<String?>(null) }
    FlowRow(modifier, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
        // Inside another task it follows that one's dates.
        if (d.parent?.isProject != false) {
            Pick(Icons.Outlined.PlayCircle, d.start?.let { "Starts ${shortDate(it)}" } ?: "Start", d.start != null) { picking = "start" }
            Pick(Icons.Outlined.Event, d.due?.let { "Due ${shortDate(it)}" } ?: "Due", d.due != null) { picking = "due" }
        }
        Pick(Icons.Outlined.Folder, d.parent?.title ?: "Inbox", true) { picking = "parent" }
        Pick(
            Icons.AutoMirrored.Outlined.Label, if (d.tags.isEmpty()) "Tags" else d.tags.joinToString { it.name }, d.tags.isNotEmpty(),
        ) { picking = "tags" }
        IconButton({ onChange(d.copy(flagged = !d.flagged)) }, Modifier.size(44.dp)) {
            if (d.flagged) Icon(Icons.Default.Flag, "Remove flag", Modifier.size(20.dp), tint = LocalSignals.current.flag)
            else Icon(Icons.Outlined.Flag, "Flag", Modifier.size(20.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
    val done = { picking = null }
    when (picking) {
        "parent" -> ParentPicker(model, done) { onChange(d.copy(parent = it)); done() }
        "due" -> DateDialog("Due", d.due, done) { onChange(d.copy(due = it)); done() }
        "start" -> DateDialog("Start", d.start, done) { onChange(d.copy(start = it)); done() }
        "tags" -> TagPicker(model, d.tags.map { it.id }.toSet(), done) { tag, on ->
            onChange(d.copy(tags = if (on) d.tags + tag else d.tags.filter { it.id != tag.id }))
        }
    }
}

@Composable
private fun Pick(icon: ImageVector, text: String, set: Boolean, onClick: () -> Unit) {
    val color = if (set) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant
    Row(
        Modifier.clickable(onClick = onClick).heightIn(min = 44.dp).padding(horizontal = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(icon, null, Modifier.size(18.dp), tint = color)
        Spacer(Modifier.width(6.dp))
        Text(
            text, Modifier.widthIn(max = 160.dp), color = color, style = MaterialTheme.typography.labelLarge,
            maxLines = 1, overflow = TextOverflow.Ellipsis,
        )
    }
}
