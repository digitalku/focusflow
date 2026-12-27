package com.digitalku.focusflow.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.DriveFileMove
import androidx.compose.material.icons.automirrored.outlined.FormatListBulleted
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material.icons.outlined.ArrowDownward
import androidx.compose.material.icons.outlined.ArrowUpward
import androidx.compose.material.icons.outlined.CheckCircle
import androidx.compose.material.icons.outlined.CloudDone
import androidx.compose.material.icons.outlined.CloudOff
import androidx.compose.material.icons.outlined.CreateNewFolder
import androidx.compose.material.icons.outlined.DarkMode
import androidx.compose.material.icons.outlined.Delete
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material.icons.outlined.EventBusy
import androidx.compose.material.icons.outlined.Flag
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.outlined.PauseCircle
import androidx.compose.material.icons.outlined.PrivacyTip
import androidx.compose.material.icons.outlined.FormatListNumbered
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TextField
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.digitalku.focusflow.AppModel
import com.digitalku.focusflow.Look
import com.digitalku.focusflow.Page
import com.digitalku.focusflow.core.Counts
import com.digitalku.focusflow.core.DeletedLine
import com.digitalku.focusflow.core.OutlineLine
import com.digitalku.focusflow.core.Ref
import com.digitalku.focusflow.core.TagLine
import com.digitalku.focusflow.core.ViewData
import java.text.DateFormat
import java.util.Date
import kotlinx.serialization.json.put

@Composable
fun ProjectsPage(model: AppModel) {
    val focused = model.focused
    val lines = read(model, focused?.id) { model.core.get<List<OutlineLine>>("outline") { put("focus", focused?.id) } }
    var adding by remember { mutableStateOf<String?>(null) }
    var menu by remember { mutableStateOf<OutlineLine?>(null) }
    PageFrame(
        model, "Projects",
        actions = {
            QuickEntryButton(model)
            SearchButton(model)
            IconButton({ adding = "folder" }) { Icon(Icons.Outlined.CreateNewFolder, "New folder") }
        },
        onAdd = { adding = "project" }, addLabel = "New project", showFocus = true,
    ) {
        if (lines == null) return@PageFrame
        LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(bottom = 96.dp)) {
            if (lines.isEmpty() && focused != null) item { FocusEmpty(focused) }
            else if (lines.isEmpty()) item { Empty("No projects yet", "A project is an outcome that takes more than one task.") }
            items(lines, key = { it.id }) { l ->
                OutlineRow(l, { if (l.folder) menu = l else model.open(Page.Project(l.id, l.name)) }, { menu = l })
            }
        }
    }
    when (adding) {
        "project" -> NameDialog("New project", onClose = { adding = null }) { name ->
            model.act("add_project", then = { r -> r.id?.let { model.open(Page.Project(it, name)) } }) {
                put("name", name)
                // In the folder in focus, so that it stays in sight.
                put("folder", focused?.takeIf { !it.isProject }?.id)
            }
        }
        "folder" -> NameDialog("New folder", onClose = { adding = null }) { name ->
            model.act("add_folder") {
                put("name", name)
                put("parent", focused?.takeIf { !it.isProject }?.id)
            }
        }
    }
    menu?.let { OutlineMenu(model, it, lines.orEmpty()) { menu = null } }
}

@Composable
private fun OutlineRow(l: OutlineLine, onOpen: () -> Unit, onMenu: () -> Unit) {
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    Row(
        Modifier.fillMaxWidth().combinedClickable(onClick = onOpen, onLongClick = onMenu).heightIn(min = 52.dp)
            .padding(start = (16 + 24 * l.depth.coerceAtMost(6)).dp, end = 16.dp)
            .alpha(if (l.onHold || l.deferred) 0.6f else 1f),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        val icon = when {
            l.folder -> Icons.Outlined.Folder
            l.onHold -> Icons.Outlined.PauseCircle
            l.type == "sequential" -> Icons.Outlined.FormatListNumbered
            else -> Icons.AutoMirrored.Outlined.FormatListBulleted
        }
        Icon(icon, null, tint = if (l.folder) quiet else MaterialTheme.colorScheme.primary)
        Spacer(Modifier.width(14.dp))
        Column(Modifier.weight(1f).padding(vertical = 6.dp)) {
            Text(
                l.name.ifEmpty { "Untitled" }, maxLines = 2, overflow = TextOverflow.Ellipsis,
                style = if (l.folder) MaterialTheme.typography.titleSmall else MaterialTheme.typography.bodyLarge,
            )
            val extra = listOfNotNull(l.due?.let { "Due ${shortDate(it)}" }, "On hold".takeIf { l.onHold })
            if (extra.isNotEmpty()) {
                Text(
                    extra.joinToString(" · "), style = MaterialTheme.typography.labelMedium,
                    color = if (l.overdue) LocalSignals.current.overdue else quiet,
                )
            }
        }
        if (l.count > 0) Text("${l.count}", color = quiet, style = MaterialTheme.typography.labelLarge)
    }
}

@Composable
private fun OutlineMenu(model: AppModel, l: OutlineLine, all: List<OutlineLine>, onClose: () -> Unit) {
    var step by remember { mutableStateOf("") }
    when (step) {
        "rename" -> return NameDialog("Rename folder", l.name, "Rename", onClose) { name ->
            model.act("rename_folder") { put("id", l.id); put("name", name) }
        }
        "project" -> return NameDialog("New project in ${l.name}", onClose = onClose) { name ->
            model.act("add_project", then = { r -> r.id?.let { model.open(Page.Project(it, name)) } }) {
                put("name", name)
                put("folder", l.id)
            }
        }
        "move" -> return FolderPicker(model, onClose) { to ->
            model.act("move_project", "Moved to ${to?.title ?: "the top level"}") { put("id", l.id); put("folder", to?.id) }
            onClose()
        }
        "delete" -> return ConfirmDialog(
            "Delete this project?", "“${l.name}” and every task in it go to Recently deleted.", "Delete", onClose,
        ) { model.act("delete", "Deleted") { put("id", l.id) } }
    }
    val at = all.indexOfFirst { it.id == l.id }
    val before = all.take(at.coerceAtLeast(0)).asReversed().asSequence().takeWhile { it.depth >= l.depth }.firstOrNull { it.depth == l.depth }
    val after = all.drop(at + 1).asSequence().takeWhile { it.depth >= l.depth }.firstOrNull { it.depth == l.depth }
    val run = { f: () -> Unit -> { f(); onClose() } }
    MenuSheet(l.name, onClose) {
        if (l.folder) {
            MenuLine(Icons.Outlined.Add, "New project here") { step = "project" }
            MenuLine(Icons.Outlined.Edit, "Rename") { step = "rename" }
        } else {
            MenuLine(Icons.Outlined.Edit, "Edit", onClick = run { model.open(Page.Editor(l.id)) })
            MenuLine(Icons.AutoMirrored.Outlined.DriveFileMove, "Move to folder…") { step = "move" }
        }
        FocusLine(model, Ref(l.id, l.name, isProject = !l.folder), "Focus on this ${if (l.folder) "folder" else "project"}", onClose)
        before?.let { b ->
            MenuLine(Icons.Outlined.ArrowUpward, "Move up", onClick = run { model.place(l.id, "before", b.id, l.folder, b.folder) })
        }
        after?.let { a ->
            MenuLine(Icons.Outlined.ArrowDownward, "Move down", onClick = run { model.place(l.id, "after", a.id, l.folder, a.folder) })
        }
        MenuLine(Icons.Outlined.Delete, "Delete", MaterialTheme.colorScheme.error) {
            if (l.folder) {
                model.act("delete_folder", "Folder deleted") { put("id", l.id) }
                onClose()
            } else {
                step = "delete"
            }
        }
    }
}

@Composable
fun TagsPage(model: AppModel) {
    val lines = read(model) { model.core.get<List<TagLine>>("tags") }
    var adding by remember { mutableStateOf(false) }
    var menu by remember { mutableStateOf<TagLine?>(null) }
    PageFrame(model, "Tags", actions = { QuickEntryButton(model); SearchButton(model) }, onAdd = { adding = true }, addLabel = "New tag") {
        if (lines == null) return@PageFrame
        LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(bottom = 96.dp)) {
            if (lines.isEmpty()) item { Empty("No tags yet", "A tag is a place, a person or a tool that a task needs.") }
            items(lines, key = { it.id }) { l ->
                Row(
                    Modifier.fillMaxWidth()
                        .combinedClickable(onClick = { model.open(Page.Tag(l.id, l.name)) }, onLongClick = { menu = l })
                        .heightIn(min = 52.dp).padding(start = (20 + 24 * l.depth.coerceAtMost(6)).dp, end = 16.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Box(Modifier.size(14.dp).background(tagColor(l.color) ?: MaterialTheme.colorScheme.outline, CircleShape))
                    Spacer(Modifier.width(18.dp))
                    Text(l.name, Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis)
                    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
                    if (l.onHold) Text("On hold", Modifier.padding(end = 12.dp), color = quiet, style = MaterialTheme.typography.labelMedium)
                    if (l.count > 0) Text("${l.count}", color = quiet, style = MaterialTheme.typography.labelLarge)
                }
            }
        }
    }
    if (adding) NameDialog("New tag", onClose = { adding = false }) { name -> model.act("add_tag") { put("name", name) } }
    menu?.let { TagMenu(model, it) { menu = null } }
}

private val TagColors = listOf(
    "#ef4444", "#f97316", "#eab308", "#22c55e", "#14b8a6", "#3b82f6", "#8b5cf6", "#ec4899", "#9ca3af",
)

@Composable
private fun TagMenu(model: AppModel, l: TagLine, onClose: () -> Unit) {
    var step by remember { mutableStateOf("") }
    when (step) {
        "rename" -> return NameDialog("Rename tag", l.name, "Rename", onClose) { name ->
            model.act("edit_tag") { put("id", l.id); put("name", name) }
        }
        "child" -> return NameDialog("New tag under ${l.name}", onClose = onClose) { name ->
            model.act("add_tag") { put("name", name); put("parent", l.id) }
        }
    }
    MenuSheet(l.name, onClose) {
        FlowRow(Modifier.padding(horizontal = 16.dp), horizontalArrangement = Arrangement.spacedBy(2.dp)) {
            for (c in TagColors) {
                val on = c.equals(l.color, ignoreCase = true)
                Box(
                    Modifier.size(44.dp).clickable {
                        model.act("edit_tag") { put("id", l.id); put("color", c) }
                        onClose()
                    }.semantics { contentDescription = "Color $c" },
                    contentAlignment = Alignment.Center,
                ) {
                    val ring = if (on) Modifier.border(3.dp, MaterialTheme.colorScheme.onSurface, CircleShape) else Modifier
                    Box(Modifier.size(30.dp).background(tagColor(c)!!, CircleShape).then(ring))
                }
            }
        }
        MenuLine(Icons.Outlined.Edit, "Rename") { step = "rename" }
        MenuLine(Icons.Outlined.Add, "New tag under it") { step = "child" }
        MenuLine(Icons.Outlined.PauseCircle, if (l.onHold) "Take off hold" else "Put on hold") {
            model.act("edit_tag") { put("id", l.id); put("on_hold", !l.onHold) }
            onClose()
        }
        MenuLine(Icons.Outlined.Delete, "Delete (its tasks stay)", MaterialTheme.colorScheme.error) {
            model.act("delete_tag", "Tag deleted") { put("id", l.id) }
            onClose()
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun MorePage(model: AppModel) {
    val browser = LocalUriHandler.current
    var choosing by rememberSaveable { mutableStateOf(false) }
    val counts = read(model, model.focused?.id) { model.core.get<Counts>("counts") { put("focus", model.focused?.id) } } ?: Counts()
    val sync by model.sync.ui.collectAsStateWithLifecycle()
    PageFrame(model, "More", actions = { QuickEntryButton(model); SearchButton(model) }) {
        LazyColumn(Modifier.fillMaxSize()) {
            item {
                MoreLine(Icons.Outlined.Flag, "Flagged", if (counts.flagged > 0) "${counts.flagged}" else null) {
                    model.open(Page.Perspective("flagged", "Flagged"))
                }
                MoreLine(Icons.Outlined.EventBusy, "No date") { model.open(Page.Perspective("no_date", "No date")) }
                MoreLine(Icons.Outlined.CheckCircle, "Completed") { model.open(Page.Perspective("completed", "Completed")) }
                MoreLine(Icons.Outlined.Delete, "Recently deleted") { model.open(Page.Deleted) }
                MoreLine(
                    if (sync.on) Icons.Outlined.CloudDone else Icons.Outlined.CloudOff, "Sync",
                    when {
                        !sync.on -> "Off"
                        sync.needsSignIn -> "Sign in again"
                        sync.error != null -> "Has a problem"
                        else -> null
                    },
                ) { model.open(Page.Sync) }
                MoreLine(Icons.Outlined.DarkMode, "Theme", model.look.label) { choosing = true }
                MoreLine(Icons.Outlined.PrivacyTip, "Privacy policy") {
                    runCatching { browser.openUri("https://github.com/digitalku/focusflow/blob/main/PRIVACY.md") }
                        .onFailure { model.tell("No browser to open it with") }
                }
            }
        }
    }
    if (choosing) {
        ModalBottomSheet({ choosing = false }) {
            Column(Modifier.padding(horizontal = 20.dp).padding(bottom = 28.dp)) {
                Text("Theme", style = MaterialTheme.typography.titleLarge)
                Choice("", Look.entries.map { it.key to it.label }, model.look.key) { key ->
                    model.choose(Look.entries.first { it.key == key })
                }
            }
        }
    }
}

@Composable
private fun MoreLine(icon: ImageVector, text: String, value: String? = null, onClick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().clickable(onClick = onClick).heightIn(min = 56.dp).padding(horizontal = 20.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(icon, null, tint = MaterialTheme.colorScheme.primary)
        Spacer(Modifier.width(18.dp))
        Text(text, Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge)
        if (value != null) Text(value, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@Composable
fun DeletedPage(model: AppModel) {
    val lines = read(model) { model.core.get<List<DeletedLine>>("deleted") }
    var purging by remember { mutableStateOf<DeletedLine?>(null) }
    val format = remember { DateFormat.getDateTimeInstance(DateFormat.MEDIUM, DateFormat.SHORT) }
    PageFrame(model, "Recently deleted") {
        if (lines == null) return@PageFrame
        LazyColumn(Modifier.fillMaxSize()) {
            if (lines.isEmpty()) item { Empty("Nothing deleted", "Deleted tasks stay here for 30 days.") }
            items(lines, key = { it.id }) { l ->
                Row(Modifier.fillMaxWidth().padding(start = 20.dp, end = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f).padding(vertical = 8.dp)) {
                        Text(l.title.ifEmpty { "Untitled" }, maxLines = 2, overflow = TextOverflow.Ellipsis)
                        Text(
                            "Deleted ${format.format(Date(l.at))}", style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    TextButton({ model.act("restore", "Restored") { put("id", l.id) } }) { Text("Restore") }
                    IconButton({ purging = l }) { Icon(Icons.Outlined.Delete, "Delete ${l.title} for good") }
                }
            }
        }
    }
    purging?.let { l ->
        ConfirmDialog(
            "Delete for good?", "“${l.title}” and its subtasks are removed from every device. This cannot be undone.",
            "Delete now", { purging = null },
        ) { model.act("purge") { put("id", l.id) } }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SearchPage(model: AppModel) {
    var query by rememberSaveable { mutableStateOf("") }
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { if (query.isEmpty()) focus.requestFocus() }
    val found = read(model, query) { model.core.get<ViewData>("search") { put("query", query) } }
    var menu by remember { mutableStateOf<com.digitalku.focusflow.core.RowData?>(null) }
    Scaffold(
        topBar = {
            TopAppBar(
                title = {
                    TextField(
                        query, { query = it }, Modifier.fillMaxWidth().focusRequester(focus), singleLine = true,
                        placeholder = { Text("Search titles and notes") }, colors = plainField(),
                    )
                },
                navigationIcon = { BackButton(model, list = true) },
            )
        },
        contentWindowInsets = WindowInsets(0),
    ) { pad ->
        val rows = found?.sections?.flatMap { it.rows }.orEmpty()
        LazyColumn(Modifier.padding(pad).imePadding().fillMaxSize()) {
            if (rows.isEmpty() && query.isNotBlank() && found != null) {
                item { Empty("Nothing found", "No title or note has all of these words.") }
            }
            itemsIndexed(rows, key = { _, r -> r.id }) { _, r ->
                TaskRow(
                    r, onToggle = { model.setStatus(r.id, if (r.done) "active" else "completed") },
                    onOpen = {
                        model.open(if (r.isProject && !r.done) Page.Project(r.id, r.title) else Page.Editor(r.id))
                    },
                    onMenu = { menu = r },
                    selected = r.id == model.selected,
                )
            }
        }
    }
    menu?.let { TaskMenu(model, it, Siblings()) { menu = null } }
}
