package com.digitalku.focusflow.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.Label
import androidx.compose.material.icons.automirrored.outlined.List
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Flag
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.Repeat
import androidx.compose.material.icons.outlined.BatteryChargingFull
import androidx.compose.material.icons.outlined.Event
import androidx.compose.material.icons.outlined.Flag
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.outlined.PauseCircle
import androidx.compose.material.icons.outlined.PlayCircle
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextField
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.digitalku.focusflow.AppModel
import com.digitalku.focusflow.Draft
import com.digitalku.focusflow.Page
import com.digitalku.focusflow.core.Ref
import com.digitalku.focusflow.core.TaskDetail
import kotlinx.coroutines.delay
import kotlinx.serialization.json.put
import kotlinx.serialization.json.putJsonObject

/** Everything about one task or project. Each change saves by itself. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun EditorPage(model: AppModel, id: String, beside: Boolean = false) {
    // Null inside: the task is gone (deleted here or by a sync).
    val loaded = read(model, id) { listOf(model.core.get<TaskDetail?>("task") { put("id", id) }) }
    val t = loaded?.first()
    LaunchedEffect(loaded) { if (loaded != null && t == null && model.pages.last() == Page.Editor(id)) model.back() }
    var menu by remember { mutableStateOf(false) }
    var deleting by remember { mutableStateOf(false) }
    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(if (t?.projectRole != null) "Project" else "Task") },
                navigationIcon = { BackButton(model, close = beside && model.openTask == id) },
                actions = {
                    if (t == null) return@TopAppBar
                    IconButton({ model.edit(id) { put("flagged", !t.flagged) } }) {
                        if (t.flagged) Icon(Icons.Default.Flag, "Remove flag", tint = LocalSignals.current.flag)
                        else Icon(Icons.Outlined.Flag, "Flag")
                    }
                    Box {
                        IconButton({ menu = true }) { Icon(Icons.Default.MoreVert, "More") }
                        DropdownMenu(menu, { menu = false }) {
                            if (t.projectRole == null && t.parent == null) {
                                DropdownMenuItem({ Text("Make it a project") }, {
                                    menu = false
                                    model.act("set_project", "Now a project") { put("id", id); put("on", true) }
                                })
                            }
                            if (t.ownStatus != "dropped") {
                                DropdownMenuItem({ Text("Drop: I will not do this") }, {
                                    menu = false
                                    model.setStatus(id, "dropped")
                                })
                            }
                            DropdownMenuItem({ Text("Delete", color = MaterialTheme.colorScheme.error) }, {
                                menu = false
                                deleting = true
                            })
                        }
                    }
                },
            )
        },
        contentWindowInsets = WindowInsets(0),
    ) { pad ->
        if (t != null) {
            Column(
                Modifier.padding(pad).navigationBarsPadding().imePadding().verticalScroll(rememberScrollState())
                    .padding(bottom = 32.dp),
            ) { EditorBody(model, t) }
        }
    }
    if (deleting && t != null) {
        val delete = {
            // This page, and the project's own page under it, have nothing to show any more.
            model.pages.removeAll { it == Page.Editor(id) || (it as? Page.Project)?.id == id }
            model.act("delete", "Deleted") { put("id", id) }
        }
        if (t.projectRole != null) {
            ConfirmDialog(
                "Delete this project?", "“${t.title}” and every task in it go to Recently deleted.", "Delete",
                { deleting = false }, delete,
            )
        } else {
            LaunchedEffect(Unit) { delete() }
        }
    }
}

@Composable
private fun EditorBody(model: AppModel, t: TaskDetail) {
    val id = t.id
    var picking by remember { mutableStateOf<String?>(null) }
    val done = { picking = null }
    val setDate = { field: String, date: String? -> model.edit(id) { put(field, date) } }

    SavedText(t.title, "Title", MaterialTheme.typography.headlineSmall, { new ->
        if (new.isNotBlank()) model.edit(id) { put("title", new.trim()) }
    })
    Box(Modifier.padding(horizontal = 16.dp)) {
        val status = when {
            t.ownStatus == "active" && t.waiting -> "waiting"
            else -> t.ownStatus
        }
        Choice(
            if (t.ownStatus == "dropped") "Dropped" else "",
            listOf("active" to "Active", "waiting" to "Waiting", "completed" to "Completed"), status,
        ) { if (it != status) model.setStatus(id, it) }
    }
    Spacer(Modifier.heightIn(min = 12.dp))

    val role = t.projectRole
    if (role != null) {
        Box(Modifier.padding(horizontal = 16.dp).padding(bottom = 8.dp)) {
            Choice(
                "Actions are done",
                listOf("parallel" to "Any order", "sequential" to "In order", "single_actions" to "Loose list"),
                role.type,
            ) { model.edit(id) { put("project_type", it) } }
        }
        SwitchLine(Icons.Outlined.PauseCircle, "On hold", role.onHold) { on -> model.edit(id) { put("on_hold", on) } }
        Property(Icons.Outlined.Folder, "Folder", role.folder?.title ?: "Top level") { picking = "folder" }
    } else {
        val where = t.parent
        val text = when {
            where == null -> "Inbox"
            where.isProject || t.inProject == null -> where.title
            else -> "${t.inProject.title} › ${where.title}"
        }
        Property(Icons.Outlined.Folder, if (where?.isProject == false) "Part of" else "Project", text) { picking = "parent" }
    }
    Property(
        Icons.AutoMirrored.Outlined.Label, "Tags", t.tags.joinToString { it.name }.ifEmpty { null },
    ) { picking = "tags" }
    val inside = "Follows “${t.parent?.title.orEmpty()}”"
    Property(
        Icons.Outlined.PlayCircle, "Start", t.start?.let(::longDate), if (t.startFollows) inside else null, editable = true,
        onClear = { setDate("start", null) },
    ) { picking = "start" }
    Property(
        Icons.Outlined.Event, "Due", t.due?.let(::longDate), if (t.dueFollows) inside else null, editable = true,
        onClear = { setDate("due", null) },
    ) { picking = "due" }
    if (t.mayRepeat) {
        Property(Icons.Default.Repeat, "Repeat", t.repeat?.let(::repeatText), onClear = { setRepeat(model, id, null) }) { picking = "repeat" }
    }
    if (role == null) {
        val energy = t.energy?.replaceFirstChar(Char::uppercase)
        if (t.ownsEnergy) {
            Property(
                Icons.Outlined.BatteryChargingFull, "Energy", energy,
                onClear = { model.edit(id) { put("energy", null as String?) } },
            ) { picking = "energy" }
        } else if (energy != null) {
            Property(Icons.Outlined.BatteryChargingFull, "Energy", energy, "Follows its main task") {}
        }
    }

    HorizontalDivider(Modifier.padding(top = 8.dp), color = MaterialTheme.colorScheme.outlineVariant)
    SavedText(t.note, "Note", MaterialTheme.typography.bodyLarge, { new -> model.edit(id) { put("note", new) } }, lines = true)

    if (role == null) {
        SectionTitle("Subtasks")
        for (s in t.steps) {
            TaskRow(
                s.copy(depth = 0), onToggle = { model.setStatus(s.id, if (s.done) "active" else "completed") },
                onOpen = { model.openInside(s.id) }, showProject = false,
            )
        }
        NewStep { title -> model.add(Draft(title = title, parent = Ref(id, t.title))) }
        if (t.steps.size > 1) {
            SwitchLine(Icons.AutoMirrored.Outlined.List, "Do them in order", t.sequential) { on ->
                model.edit(id) { put("sequential", on) }
            }
        }
    }

    when (picking) {
        "parent" -> ParentPicker(model, done, exclude = id) { to ->
            model.act("move", "Moved to ${to?.title ?: "Inbox"}", keep = id) { put("id", id); put("to", to?.id) }
            done()
        }
        "folder" -> FolderPicker(model, done) { to ->
            model.act("move_project") { put("id", id); put("folder", to?.id) }
            done()
        }
        "tags" -> TagPicker(model, t.tags.map { it.id }.toSet(), done) { tag, on ->
            model.act("tag_task", keep = id) { put("id", id); put("tag", tag.id); put("on", on) }
        }
        "start", "due" -> {
            val field = picking!!
            DateDialog(if (field == "due") "Due" else "Start", if (field == "due") t.due else t.start, done) { date ->
                setDate(field, date)
                done()
            }
        }
        "repeat" -> RepeatDialog(t.repeat, done) { setRepeat(model, id, it); done() }
        "energy" -> MenuSheet("Energy", done) {
            for ((key, text) in listOf("low" to "Low", "medium" to "Medium", "high" to "High")) {
                MenuLine(Icons.Outlined.BatteryChargingFull, text) { model.edit(id) { put("energy", key) }; done() }
            }
        }
    }
}

private fun setRepeat(model: AppModel, id: String, r: com.digitalku.focusflow.core.Repeat?) = model.edit(id) {
    if (r == null) put("repeat", null as String?)
    else putJsonObject("repeat") { put("unit", r.unit); put("interval", r.interval); put("from", r.from) }
}

/** A text that saves half a second after typing stops, and on leaving. */
@Composable
private fun SavedText(
    stored: String, label: String, style: androidx.compose.ui.text.TextStyle, save: (String) -> Unit, lines: Boolean = false,
) {
    var text by remember { mutableStateOf(stored) }
    var saved by remember { mutableStateOf(stored) }
    // Changed elsewhere (a sync, an undo) while nothing is typed here.
    LaunchedEffect(stored) {
        if (text.trim() == saved.trim()) text = stored
        saved = stored
    }
    val write by rememberUpdatedState {
        if (text.trim() != saved.trim()) {
            saved = text
            save(text)
        }
    }
    LaunchedEffect(text) {
        delay(500)
        write()
    }
    DisposableEffect(Unit) { onDispose { write() } }
    TextField(
        text, { text = if (lines) it else it.replace('\n', ' ') }, Modifier.fillMaxWidth(), textStyle = style, colors = plainField(),
        placeholder = { Text(label, style = style) }, minLines = if (lines) 3 else 1,
        keyboardOptions = KeyboardOptions(
            capitalization = KeyboardCapitalization.Sentences,
            imeAction = if (lines) ImeAction.Default else ImeAction.Done,
        ),
    )
}

@Composable
private fun NewStep(onAdd: (String) -> Unit) {
    var text by remember { mutableStateOf("") }
    TextField(
        text, { text = it }, Modifier.fillMaxWidth().padding(start = 36.dp), colors = plainField(), singleLine = true,
        placeholder = { Text("Add a subtask") },
        keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Sentences, imeAction = ImeAction.Next),
        keyboardActions = KeyboardActions(onNext = {
            if (text.isNotBlank()) onAdd(text)
            text = ""
        }),
    )
}

/** One field: icon, name, value. [follows] says where a value that is not its own comes from. */
@Composable
private fun Property(
    icon: ImageVector, label: String, value: String?, follows: String? = null,
    editable: Boolean = follows == null, onClear: (() -> Unit)? = null, onClick: () -> Unit,
) {
    Row(
        Modifier.fillMaxWidth().clickable(enabled = editable, onClick = onClick).heightIn(min = 52.dp)
            .padding(start = 20.dp, end = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        val quiet = MaterialTheme.colorScheme.onSurfaceVariant
        Icon(icon, null, tint = quiet)
        Spacer(Modifier.width(16.dp))
        Text(label, Modifier.width(76.dp), color = quiet, style = MaterialTheme.typography.bodyMedium)
        Column(Modifier.weight(1f)) {
            Text(
                value ?: "None", color = if (value == null || follows != null) quiet else LocalContentColor.current,
                maxLines = 2, overflow = TextOverflow.Ellipsis,
            )
            if (follows != null) Text(follows, style = MaterialTheme.typography.bodySmall, color = quiet)
        }
        if (value != null && follows == null && onClear != null) {
            IconButton(onClear) { Icon(Icons.Default.Close, "Clear $label", tint = quiet) }
        }
    }
}

@Composable
private fun SwitchLine(icon: ImageVector, label: String, on: Boolean, onChange: (Boolean) -> Unit) {
    Row(
        Modifier.fillMaxWidth().clickable { onChange(!on) }.heightIn(min = 52.dp).padding(horizontal = 20.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(icon, null, tint = MaterialTheme.colorScheme.onSurfaceVariant)
        Spacer(Modifier.width(16.dp))
        Text(label, Modifier.weight(1f))
        Switch(on, onChange)
    }
}
