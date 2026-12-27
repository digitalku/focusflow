package com.digitalku.focusflow.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.outlined.CenterFocusStrong
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material.icons.outlined.Tune
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FloatingActionButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.digitalku.focusflow.AppModel
import com.digitalku.focusflow.Draft
import com.digitalku.focusflow.Page
import com.digitalku.focusflow.R
import com.digitalku.focusflow.Show
import com.digitalku.focusflow.core.Ref
import com.digitalku.focusflow.core.RowData
import com.digitalku.focusflow.core.SectionData
import com.digitalku.focusflow.core.TagRef
import com.digitalku.focusflow.core.TaskDetail
import com.digitalku.focusflow.core.ViewData
import java.time.LocalDate
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.put
import kotlinx.serialization.json.putJsonObject

/** A page: title, optional back arrow, actions, the add button, pull to sync. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun PageFrame(
    model: AppModel,
    title: String,
    actions: @Composable RowScope.() -> Unit = {},
    onAdd: (() -> Unit)? = null,
    addLabel: String = "New task",
    showFocus: Boolean = false,
    content: @Composable () -> Unit,
) {
    val sync by model.sync.ui.collectAsStateWithLifecycle()
    var pulled by remember { mutableStateOf(false) }
    if (!sync.running && pulled) pulled = false
    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(title, maxLines = 1, overflow = TextOverflow.Ellipsis) },
                navigationIcon = { if (model.listPage !is Page.Home) BackButton(model, list = true) },
                actions = actions,
            )
        },
        floatingActionButton = {
            if (onAdd != null) {
                FloatingActionButton(onAdd, containerColor = MaterialTheme.colorScheme.primary) {
                    Icon(Icons.Default.Add, addLabel)
                }
            }
        },
        contentWindowInsets = androidx.compose.foundation.layout.WindowInsets(0),
    ) { pad ->
        val focused = model.focused.takeIf { showFocus }
        Column(Modifier.padding(pad).fillMaxSize()) {
            if (focused != null) FocusBar(focused) { model.focusOn(null) }
            val inner = Modifier.weight(1f).fillMaxWidth()
            if (sync.on) {
                PullToRefreshBox(
                    isRefreshing = pulled && sync.running,
                    onRefresh = { pulled = true; model.sync.syncSoon() },
                    modifier = inner,
                ) { content() }
            } else {
                Box(inner) { content() }
            }
        }
    }
}

/** What the lists are narrowed to, and the way out. */
@Composable
private fun FocusBar(on: Ref, onEnd: () -> Unit) {
    val ink = MaterialTheme.colorScheme.onSecondaryContainer
    Row(
        Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.secondaryContainer).padding(start = 20.dp, end = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(Icons.Outlined.CenterFocusStrong, null, Modifier.size(20.dp), tint = ink)
        Text(
            "Focus: ${on.title.ifEmpty { "Untitled" }}", Modifier.weight(1f).padding(horizontal = 12.dp),
            color = ink, maxLines = 1, overflow = TextOverflow.Ellipsis,
        )
        TextButton(onEnd) { Text("Unfocus") }
    }
}

@Composable
fun FocusEmpty(on: Ref) = Empty("Nothing here in “${on.title}”", "Focus is on. Tap Unfocus to see everything again.")

@Composable
fun BackButton(model: AppModel, close: Boolean = false, list: Boolean = false) {
    IconButton({ if (list) model.leaveList() else if (close) model.closeBeside() else model.back() }) {
        if (close) Icon(Icons.Default.Close, "Close") else Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back")
    }
}

@Composable
fun QuickEntryButton(model: AppModel) {
    IconButton({ model.quickEntry() }) { Icon(painterResource(R.drawable.ic_quick_entry), "Quick entry") }
}

@Composable
fun SearchButton(model: AppModel) {
    IconButton({ model.open(Page.Search) }) { Icon(Icons.Default.Search, "Search") }
}

private class Offer(val deferred: Boolean, val completed: Boolean, val waiting: Boolean) {
    val any get() = deferred || completed || waiting
}

/** Which options make sense here (Perspective::offers in the core). */
private fun offers(view: String) = when (view) {
    "forecast" -> Offer(deferred = true, completed = false, waiting = true)
    "no_date" -> Offer(deferred = false, completed = false, waiting = true)
    "completed" -> Offer(deferred = false, completed = false, waiting = false)
    else -> Offer(deferred = true, completed = true, waiting = true)
}

private fun emptyText(view: String, inside: Boolean) = when {
    inside -> "Nothing to do here" to "Add a task with the + button."
    view == "inbox" -> "Inbox is empty" to "Put anything on your mind here with the + button. Sort it later."
    view == "forecast" -> "Nothing scheduled" to "Tasks with a start or due date show up here."
    view == "flagged" -> "No flagged tasks" to "Flag what matters most right now."
    view == "no_date" -> "Everything has a date" to "Tasks without a start or due date show up here."
    else -> "Nothing here yet" to "Tasks you complete show up here."
}

@Composable
fun ListPage(model: AppModel, view: String, title: String, project: String? = null, tag: String? = null) {
    val inside = project ?: tag
    val show = model.show(view)
    val kept = model.kept
    // The Inbox and the page of one project always show everything in them.
    val focused = model.focused.takeIf { view != "inbox" && project == null }
    val data = read(model, view, inside, show, kept, focused?.id) {
        model.core.get<ViewData>("view") {
            put("view", view)
            putJsonObject("show") {
                put("deferred", show.deferred)
                put("completed", show.completed)
                put("waiting", show.waiting)
            }
            put("kept", JsonArray(kept.map(::JsonPrimitive)))
            put("inside", inside)
            put("focus", focused?.id)
        }
    }
    // The project may have been renamed since the page opened.
    val current = if (project == null) null else read(model, project) {
        model.core.get<TaskDetail?>("task") { put("id", project) }
    }
    var options by remember { mutableStateOf(false) }
    var menu by remember { mutableStateOf<Pair<RowData, Siblings>?>(null) }
    val name = current?.title ?: title
    // Only these lists show the user's own order.
    val outline = view == "inbox" || project != null
    val add = { below: RowData? ->
        val d = Draft(
            // Focused on a project: in it, so that it stays in sight.
            parent = project?.let { Ref(it, name, isProject = true) } ?: focused?.takeIf { it.isProject },
            tags = listOfNotNull(tag?.let { TagRef(it, title) }),
            flagged = view == "flagged",
            start = if (view == "forecast") LocalDate.now().toString() else null,
        )
        if (below == null) model.startRow(d, outline)
        else model.startRowBelow(below.id, below.depth + if (below.isProject && outline) 1 else 0, d, outline)
    }

    PageFrame(
        model, name,
        actions = {
            QuickEntryButton(model)
            if (project != null) {
                IconButton({ model.open(Page.Editor(project)) }) { Icon(Icons.Outlined.Edit, "Edit project") }
            } else {
                SearchButton(model)
            }
            if (offers(view).any) IconButton({ options = true }) { Icon(Icons.Outlined.Tune, "View options") }
        },
        // The row takes its place while a task is written.
        onAdd = if (view == "completed" || model.row != null) null else ({
            add(data?.sections?.firstNotNullOfOrNull { s -> s.rows.find { it.isTask && it.id == model.selected } })
        }),
        showFocus = focused != null,
    ) {
        if (data == null) return@PageFrame
        val row = model.row
        val writing = row != null
        val place = row?.let { newRowPlace(data.sections, model.collapsed, it.below) }
        val list = rememberLazyListState()
        // Keep the new-task row in sight: when it opens, as tasks appear above
        // it, and when the keyboard or a fold changes the room.
        LaunchedEffect(place, data) {
            if (place != null) {
                snapshotFlow { list.layoutInfo.viewportSize to list.layoutInfo.totalItemsCount }.collect { list.reveal(place.item) }
            }
        }
        BackHandler(writing) { model.endRow() }
        LazyColumn(Modifier.fillMaxSize().imePadding(), list, contentPadding = PaddingValues(bottom = if (writing) 8.dp else 96.dp)) {
            if (!writing && data.sections.all { it.rows.isEmpty() }) {
                item {
                    val (head, hint) = emptyText(view, inside != null)
                    if (focused != null) FocusEmpty(focused) else Empty(head, hint)
                }
            }
            taskSections(
                model, data.sections, showProject = project == null && view != "inbox",
                onMenu = { row, near ->
                    menu = row to if (outline) near else Siblings()
                },
                place = place,
            )
        }
    }
    if (options) ViewOptions(offers(view), show, { model.setShow(view, it) }) { options = false }
    menu?.let { (row, near) -> TaskMenu(model, row, near, onAdd = { add(row) }.takeIf { view != "completed" }) { menu = null } }
}

/** The rows right before and after one, at its level. */
data class Siblings(val before: RowData? = null, val after: RowData? = null)

private fun siblings(rows: List<RowData>, at: Int): Siblings {
    val depth = rows[at].depth
    val before = (at - 1 downTo 0).asSequence().map { rows[it] }
        .takeWhile { it.depth >= depth }.firstOrNull { it.depth == depth }
    val after = (at + 1 until rows.size).asSequence().map { rows[it] }
        .takeWhile { it.depth >= depth }.firstOrNull { it.depth == depth }
    return Siblings(before?.takeIf { it.isTask }, after?.takeIf { it.isTask })
}

/** Leave out what is inside folded rows. */
private fun unfolded(rows: List<RowData>, folded: Map<String, Unit>): List<IndexedValue<RowData>> {
    val out = mutableListOf<IndexedValue<RowData>>()
    var hideBelow = Int.MAX_VALUE
    for (r in rows.withIndex()) {
        if (r.value.depth > hideBelow) continue
        hideBelow = if (r.value.hasChildren && r.value.id in folded) r.value.depth else Int.MAX_VALUE
        out += r
    }
    return out
}

/** Where the new-task row shows: in section [section] before its unfolded row [at]; the list's item [item]. */
private data class NewRowPlace(val section: Int, val at: Int, val item: Int)

/** After the first listed one of [below] and the rows under it, or at the end. */
private fun newRowPlace(sections: List<SectionData>, folded: Map<String, Unit>, below: List<String>): NewRowPlace {
    val shown = sections.map { s -> unfolded(s.rows, folded).map { it.value } }
    for (id in below) {
        var items = 0
        for ((n, rows) in shown.withIndex()) {
            if (sections[n].group != null) items++
            val found = rows.indexOfFirst { it.id == id }
            if (found >= 0) {
                val at = found + 1 + rows.drop(found + 1).takeWhile { it.depth > rows[found].depth }.size
                return NewRowPlace(n, at, items + at)
            }
            items += rows.size
        }
    }
    return NewRowPlace(sections.size, 0, shown.sumOf { it.size } + sections.count { it.group != null })
}

/** Scroll no more than it takes to show the whole item. */
private suspend fun LazyListState.reveal(index: Int) {
    withFrameNanos { } // The list as it is now, laid out.
    if (layoutInfo.visibleItemsInfo.none { it.key == NEW_ROW }) scrollToItem(index)
    val item = layoutInfo.visibleItemsInfo.find { it.key == NEW_ROW } ?: return
    val over = item.offset + item.size - layoutInfo.viewportEndOffset
    if (over > 0) scrollBy(over.toFloat()) else if (item.offset < 0) scrollBy(item.offset.toFloat())
}

private const val NEW_ROW = "new"

private fun LazyListScope.taskSections(
    model: AppModel,
    sections: List<SectionData>,
    showProject: Boolean,
    onMenu: (RowData, Siblings) -> Unit,
    place: NewRowPlace?,
) {
    val newRow = { item(key = NEW_ROW) { NewTaskRow(model) } }
    for ((n, s) in sections.withIndex()) {
        s.group?.let { g ->
            item(key = "group-$g") {
                SectionTitle(
                    groupTitle(g),
                    if (g == "overdue") LocalSignals.current.overdue else MaterialTheme.colorScheme.primary,
                )
            }
        }
        // A task can be listed under two tags: number the repeats for the keys.
        val seen = HashMap<String, Int>()
        val rows = unfolded(s.rows, model.collapsed)
        for ((at, entry) in rows.withIndex()) {
            if (place?.section == n && place.at == at) newRow()
            val (index, row) = entry
            val nth = seen.merge(row.id, 1, Int::plus)
            item(key = "${s.group}-${row.id}-$nth", contentType = row.type) {
                val folded = row.id in model.collapsed
                if (row.isTask) {
                    TaskRow(
                        row,
                        onToggle = { model.setStatus(row.id, if (row.done) "active" else "completed") },
                        onOpen = {
                            model.open(if (row.isProject && !row.done) Page.Project(row.id, row.title) else Page.Editor(row.id))
                        },
                        onMenu = { onMenu(row, siblings(s.rows, index)) },
                        showProject = showProject,
                        selected = row.id == model.selected,
                        folded = folded,
                        onFold = { model.toggleCollapsed(row.id) },
                    )
                } else {
                    Box(Modifier.fillMaxWidth().clickable { model.toggleCollapsed(row.id) }) {
                        Box(Modifier.padding(start = (24 * row.depth).dp)) { SectionTitle(row.title) }
                    }
                }
            }
        }
        if (place?.section == n && place.at == rows.size) newRow()
    }
    if (place?.section == sections.size) newRow()
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ViewOptions(offer: Offer, show: Show, onChange: (Show) -> Unit, onClose: () -> Unit) {
    ModalBottomSheet(onClose) {
        Column(Modifier.padding(horizontal = 20.dp).padding(bottom = 28.dp)) {
            Text("View options", style = MaterialTheme.typography.titleLarge)
            if (offer.deferred) {
                Choice(
                    "Starting later", listOf("hide" to "Hide", "soon" to "Next 7 days", "all" to "All"),
                    show.deferred,
                ) { onChange(show.copy(deferred = it)) }
            }
            if (offer.completed) {
                Choice(
                    "Completed and dropped", listOf("hide" to "Hide", "recent" to "Last 7 days", "all" to "All"),
                    show.completed,
                ) { onChange(show.copy(completed = it)) }
            }
            if (offer.waiting) {
                Choice(
                    "Waiting for someone", listOf("hide" to "Hide", "show" to "Show", "only" to "Only"),
                    show.waiting,
                ) { onChange(show.copy(waiting = it)) }
            }
        }
    }
}

@Composable
fun Choice(label: String, options: List<Pair<String, String>>, selected: String?, onSelect: (String) -> Unit) {
    Column(Modifier.padding(top = 16.dp)) {
        if (label.isNotEmpty()) {
            Text(
                label, Modifier.padding(bottom = 6.dp),
                style = MaterialTheme.typography.labelLarge,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
            options.forEachIndexed { i, (key, text) ->
                SegmentedButton(
                    selected = key == selected,
                    onClick = { onSelect(key) },
                    shape = SegmentedButtonDefaults.itemShape(i, options.size),
                    icon = {},
                ) { Text(text, maxLines = 1, overflow = TextOverflow.Ellipsis) }
            }
        }
    }
}
