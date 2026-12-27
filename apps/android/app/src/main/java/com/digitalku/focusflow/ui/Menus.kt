package com.digitalku.focusflow.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.DriveFileMove
import androidx.compose.material.icons.automirrored.outlined.FormatIndentDecrease
import androidx.compose.material.icons.automirrored.outlined.FormatIndentIncrease
import androidx.compose.material.icons.outlined.ArrowDownward
import androidx.compose.material.icons.outlined.ArrowUpward
import androidx.compose.material.icons.outlined.Block
import androidx.compose.material.icons.outlined.CenterFocusStrong
import androidx.compose.material.icons.outlined.Delete
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material.icons.outlined.Event
import androidx.compose.material.icons.outlined.Flag
import androidx.compose.material.icons.outlined.HourglassEmpty
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.digitalku.focusflow.AppModel
import com.digitalku.focusflow.Page
import com.digitalku.focusflow.core.Ref
import com.digitalku.focusflow.core.RowData
import kotlinx.serialization.json.put

@Composable
fun MenuLine(icon: ImageVector, text: String, color: Color = MaterialTheme.colorScheme.onSurface, onClick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().clickable(onClick = onClick).heightIn(min = 52.dp).padding(horizontal = 24.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(icon, null, tint = if (color == MaterialTheme.colorScheme.onSurface) MaterialTheme.colorScheme.onSurfaceVariant else color)
        Spacer(Modifier.width(18.dp))
        Text(text, color = color)
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun MenuSheet(title: String, onClose: () -> Unit, content: @Composable () -> Unit) {
    ModalBottomSheet(onClose, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Text(
            title, Modifier.padding(horizontal = 24.dp).padding(bottom = 8.dp),
            style = MaterialTheme.typography.titleMedium, maxLines = 2, overflow = TextOverflow.Ellipsis,
        )
        Column(Modifier.verticalScroll(rememberScrollState()).padding(bottom = 16.dp)) { content() }
    }
}

fun AppModel.place(id: String, side: String, target: String, folder: Boolean = false, targetFolder: Boolean = false) =
    act("place") {
        put("id", id)
        put("what", if (folder) "folder" else "task")
        put("side", side)
        put("target", target)
        put("target_what", if (targetFolder) "folder" else "task")
    }

/** Focus on a folder or project, or end it when it is the one in focus. */
@Composable
fun FocusLine(model: AppModel, to: Ref, text: String, onClose: () -> Unit) {
    val on = model.focused?.id == to.id
    MenuLine(Icons.Outlined.CenterFocusStrong, if (on) "Unfocus" else text) {
        model.focusOn(if (on) null else to)
        onClose()
    }
}

/** Long press on a task. */
@Composable
fun TaskMenu(model: AppModel, row: RowData, near: Siblings, onAdd: (() -> Unit)? = null, onClose: () -> Unit) {
    var moving by remember { mutableStateOf(false) }
    var dating by remember { mutableStateOf(false) }
    if (moving) {
        ParentPicker(model, onClose, exclude = row.id) { to ->
            model.act("move", "Moved to ${to?.title ?: "Inbox"}") { put("id", row.id); put("to", to?.id) }
            onClose()
        }
        return
    }
    if (dating) {
        DateDialog("Due", row.due, onClose) { model.edit(row.id) { put("due", it) }; onClose() }
        return
    }
    val run = { f: () -> Unit -> { f(); onClose() } }
    MenuSheet(row.title.ifEmpty { "Untitled" }, onClose) {
        MenuLine(Icons.Outlined.Edit, "Edit", onClick = run { model.open(Page.Editor(row.id)) })
        if (onAdd != null) {
            MenuLine(Icons.Outlined.Add, if (row.isProject) "New task in this project" else "New task below", onClick = run(onAdd))
        }
        if (!row.done) {
            MenuLine(Icons.Outlined.Flag, if (row.flagged) "Remove flag" else "Flag", onClick = run {
                model.edit(row.id) { put("flagged", !row.flagged) }
            })
            MenuLine(Icons.Outlined.HourglassEmpty, if (row.waiting) "Not waiting any more" else "Waiting for someone", onClick = run {
                model.setStatus(row.id, if (row.waiting) "active" else "waiting")
            })
            if (!row.nested) MenuLine(Icons.Outlined.Event, "Due date…") { dating = true }
        }
        if (!row.isProject) {
            MenuLine(Icons.AutoMirrored.Outlined.DriveFileMove, "Move to…") { moving = true }
            near.before?.let { b ->
                MenuLine(Icons.Outlined.ArrowUpward, "Move up", onClick = run { model.place(row.id, "before", b.id) })
                MenuLine(Icons.AutoMirrored.Outlined.FormatIndentIncrease, "Make a subtask of the one above", onClick = run {
                    model.act("indent") { put("id", row.id) }
                })
            }
            near.after?.let { a ->
                MenuLine(Icons.Outlined.ArrowDownward, "Move down", onClick = run { model.place(row.id, "after", a.id) })
            }
            if (row.nested) {
                MenuLine(Icons.AutoMirrored.Outlined.FormatIndentDecrease, "Move out one level", onClick = run {
                    model.act("outdent") { put("id", row.id) }
                })
            }
        }
        row.projectId?.let {
            val name = if (row.isProject) row.title else row.project.orEmpty()
            FocusLine(model, Ref(it, name, isProject = true), if (row.isProject) "Focus on this project" else "Focus on its project", onClose)
        }
        if (!row.done) MenuLine(Icons.Outlined.Block, "Drop: I will not do this", onClick = run { model.setStatus(row.id, "dropped") })
        if (!row.isProject) {
            MenuLine(Icons.Outlined.Delete, "Delete", MaterialTheme.colorScheme.error, onClick = run {
                model.act("delete", "Deleted") { put("id", row.id) }
            })
        }
    }
}

/** Ask for a name: a new project, folder or tag, or a new name for one. */
@Composable
fun NameDialog(title: String, initial: String = "", action: String = "Add", onClose: () -> Unit, onName: (String) -> Unit) {
    var text by remember { mutableStateOf(initial) }
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    AlertDialog(
        onDismissRequest = onClose,
        title = { Text(title) },
        text = {
            OutlinedTextField(
                text, { text = it }, Modifier.fillMaxWidth().focusRequester(focus),
                singleLine = true, label = { Text("Name") },
            )
        },
        confirmButton = {
            TextButton({ onName(text.trim()); onClose() }, enabled = text.isNotBlank()) { Text(action) }
        },
        dismissButton = { TextButton(onClose) { Text("Cancel") } },
    )
}

@Composable
fun ConfirmDialog(title: String, text: String, action: String, onClose: () -> Unit, onConfirm: () -> Unit) {
    AlertDialog(
        onDismissRequest = onClose,
        title = { Text(title) },
        text = { Text(text) },
        confirmButton = {
            TextButton({ onConfirm(); onClose() }) { Text(action, color = MaterialTheme.colorScheme.error) }
        },
        dismissButton = { TextButton(onClose) { Text("Cancel") } },
    )
}
