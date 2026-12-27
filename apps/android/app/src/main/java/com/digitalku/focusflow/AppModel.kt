package com.digitalku.focusflow

import android.app.Application
import android.app.UiModeManager
import android.content.Context
import android.os.Build
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.content.edit
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import com.digitalku.focusflow.core.Changed
import com.digitalku.focusflow.core.CoreError
import com.digitalku.focusflow.core.NewBelow
import com.digitalku.focusflow.core.Ref
import com.digitalku.focusflow.core.TagRef
import com.digitalku.focusflow.core.Undone
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObjectBuilder
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.put
import kotlinx.serialization.json.putJsonObject
import java.util.UUID

enum class Tab { Inbox, Forecast, Projects, Tags, More }

sealed interface Page {
    data class Home(val tab: Tab) : Page
    data class Project(val id: String, val title: String) : Page
    data class Tag(val id: String, val title: String) : Page

    /** A perspective opened from More. */
    data class Perspective(val view: String, val title: String) : Page
    data class Editor(val id: String) : Page
    data object Search : Page
    data object Deleted : Page
    data object Sync : Page
}

/** What a new task starts with. */
data class Draft(
    val title: String = "",
    val note: String = "",
    val parent: Ref? = null,
    val tags: List<TagRef> = emptyList(),
    val flagged: Boolean = false,
    val start: String? = null,
    val due: String? = null,
    /** The sibling it goes right after; last when null. */
    val after: String? = null,
    /** Chosen now, so the next one can go after it before it is stored. */
    val id: String = UUID.randomUUID().toString(),
)

/** The new-task row of a list. */
data class NewRow(
    val task: Draft,
    /** The rows it may show under: the first one that is listed. None: the end of the list. */
    val below: List<String> = emptyList(),
    val depth: Int = 0,
    /** The list shows the user's own order. */
    val outline: Boolean = false,
    /** The dates it opened with; the next row starts with them too. */
    val start: String? = task.start,
    val due: String? = task.due,
) {
    /** After Enter: right under the task just added, in the same place. */
    fun next() = copy(
        task = Draft(
            parent = task.parent, tags = task.tags, flagged = task.flagged, start = start, due = due, after = task.id,
        ),
        below = if (outline) listOf(task.id) + below else below,
    )

    /** In another project, or inside another task: last there. */
    fun moveTo(to: Ref?) = copy(task = task.copy(parent = to, after = null), below = emptyList(), depth = 0)
}

data class Message(val text: String, val step: Long? = null)

/** View options of a perspective (domain-model §3.6). */
data class Show(val deferred: String = "soon", val completed: String = "recent", val waiting: String = "show")

/** The colours of the app: those of the phone, or always the same. */
enum class Look(val key: String, val label: String) {
    System("system", "Follow system"), Light("light", "Light"), Dark("dark", "Dark")
}

data class ConfirmSteps(val id: String, val open: Int)

class AppModel(app: Application) : AndroidViewModel(app) {
    private val focus = app as FocusApp
    val core = focus.core
    val sync = focus.sync
    private val prefs = app.getSharedPreferences("views", Context.MODE_PRIVATE)

    var look by mutableStateOf(prefs.getString("look", null).let { key -> Look.entries.find { it.key == key } } ?: Look.System)
        private set

    /** The folder or project in focus: the lists show only what is in it. Kept on this device. */
    var focused by mutableStateOf(
        prefs.getString("focus", null)?.let { Ref(it, prefs.getString("focus.title", null).orEmpty(), prefs.getBoolean("focus.project", true)) },
    )
        private set

    val pages = mutableStateListOf<Page>(Page.Home(Tab.Inbox))

    /** Goes up whenever the data may have changed; lists read again. */
    var revision by mutableIntStateOf(0)
        private set

    /** Quick entry, in its own sheet: its button, the New task shortcut and shared text. */
    var draft by mutableStateOf<Draft?>(null)

    /** The new task being written in the list, in its own row. */
    var row by mutableStateOf<NewRow?>(null)

    /** The task open beside this list: a new one goes below it. */
    var selected by mutableStateOf<String?>(null)
        private set

    /** Changes run one after the other, in the order they were asked for. */
    private val queue = Mutex()
    var confirmSteps by mutableStateOf<ConfirmSteps?>(null)

    /** Folded rows. */
    val collapsed = mutableStateMapOf<String, Unit>()

    /** Tasks changed on this page: they stay listed until it is left. */
    var kept by mutableStateOf(emptySet<String>())
        private set
    private val shows = mutableStateMapOf<String, Show>()

    private val outbox = Channel<Message>(Channel.BUFFERED)
    val messages = outbox.receiveAsFlow()

    init {
        viewModelScope.launch { sync.arrived.drop(1).collect { revision++ } }
    }

    /** Focus on a folder or project, or on nothing. */
    fun focusOn(to: Ref?) {
        if (to?.id != focused?.id) {
            endRow()
            kept = emptySet()
        }
        focused = to
        prefs.edit {
            putString("focus", to?.id)
            putString("focus.title", to?.title)
            putBoolean("focus.project", to?.isProject == true)
        }
    }

    /** Take over a new name of what is in focus. Once it is gone, the focus ends. */
    suspend fun checkFocus() {
        val f = focused ?: return
        try {
            val now = core.get<Ref?>("focused") { put("id", f.id) }
            if (now != f && focused == f) focusOn(now)
        } catch (e: CoreError) {
            tell(e.message.orEmpty())
        }
    }

    fun choose(look: Look) {
        this.look = look
        prefs.edit { putString("look", look.key) }
        // Android 12 and later also draw the start screen in the chosen colours.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            getApplication<Application>().getSystemService(UiModeManager::class.java).setApplicationNightMode(
                when (look) {
                    Look.System -> UiModeManager.MODE_NIGHT_AUTO
                    Look.Light -> UiModeManager.MODE_NIGHT_NO
                    Look.Dark -> UiModeManager.MODE_NIGHT_YES
                },
            )
        }
    }

    fun opened() {
        revision++ // A new day may have begun.
        sync.syncSoon()
    }

    // Navigation

    fun select(tab: Tab) {
        endRow()
        kept = emptySet()
        selected = null
        pages.clear()
        pages.add(Page.Home(tab))
    }

    /** Open a page from a list. On a wide screen a task may be open beside it: that one closes. */
    fun open(page: Page) {
        endRow()
        if (pages.last() == page) return
        pages.removeAll { it is Page.Editor }
        selected = (page as? Page.Editor)?.id
        if (page !is Page.Editor) kept = emptySet()
        pages.add(page)
    }

    /** Open a task from the page of another one. */
    fun openInside(id: String) {
        pages.add(Page.Editor(id))
    }

    /** The page that lists things: all of a small screen, or the left side of a wide one. */
    val listPage get() = pages.last { it !is Page.Editor }

    /** Back from the list, also when a task is open beside it. */
    fun leaveList() {
        pages.removeAll { it is Page.Editor }
        back()
    }

    /** Close the task beside the list; nothing is selected any more. */
    fun closeBeside() {
        pages.removeAll { it is Page.Editor }
        selected = null
    }

    /** The task whose page was opened from the list. */
    val openTask get() = pages.firstNotNullOfOrNull { (it as? Page.Editor)?.id }

    fun back() {
        if (pages.last() !is Page.Editor) endRow()
        if (pages.size > 1) {
            if (pages.last() !is Page.Editor) kept = emptySet()
            pages.removeAt(pages.lastIndex)
            // Selected only while it is open.
            if (openTask == null) selected = null
        } else {
            select(Tab.Inbox)
        }
    }

    val canGoBack get() = pages.size > 1 || pages.last() != Page.Home(Tab.Inbox)

    // View options

    fun show(view: String): Show = shows.getOrPut(view) {
        Show(
            prefs.getString("$view.deferred", null) ?: "soon",
            prefs.getString("$view.completed", null) ?: "recent",
            prefs.getString("$view.waiting", null) ?: "show",
        )
    }

    fun setShow(view: String, show: Show) {
        kept = emptySet()
        shows[view] = show
        prefs.edit {
            putString("$view.deferred", show.deferred)
            putString("$view.completed", show.completed)
            putString("$view.waiting", show.waiting)
        }
    }

    fun toggleCollapsed(id: String) {
        if (collapsed.remove(id) == null) collapsed[id] = Unit
    }

    // Changes

    fun tell(text: String) {
        outbox.trySend(Message(text))
    }

    /**
     * Run a change. It outlasts the screen that asked for it. [message]
     * offers Undo; [keep] stays listed on this page.
     */
    fun act(
        cmd: String,
        message: String? = null,
        keep: String? = null,
        then: (Changed) -> Unit = {},
        args: JsonObjectBuilder.() -> Unit,
    ) {
        if (keep != null) kept = kept + keep
        focus.scope.launch {
            queue.withLock {
                try {
                    val done = core.get<Changed>(cmd, args)
                    if (done.step != null || cmd == "purge") {
                        revision++
                        sync.changed()
                    }
                    if (message != null && done.step != null) outbox.trySend(Message(message, done.step))
                    then(done)
                } catch (e: CoreError) {
                    tell(e.message.orEmpty())
                    revision++
                }
            }
        }
    }

    // New tasks

    fun quickEntry(d: Draft = Draft()) {
        endRow()
        draft = d
    }

    /** Open the new-task row at the end of the list. */
    fun startRow(d: Draft, outline: Boolean) {
        endRow()
        row = NewRow(d, outline = outline)
    }

    /**
     * Open it under the row of the task [id], [depth] deep: in the same
     * project, with the same dates. [d] is what the list gives a new task.
     */
    fun startRowBelow(id: String, depth: Int, d: Draft, outline: Boolean) {
        endRow()
        val list = listPage
        focus.scope.launch {
            try {
                val at = core.get<NewBelow?>("new_below") {
                    put("id", id)
                    put("outline", outline)
                }
                if (listPage != list) return@launch
                row = if (at == null) NewRow(d, outline = outline) else NewRow(
                    d.copy(parent = at.parent, after = at.after, start = at.start, due = at.due), listOf(id), depth, outline,
                )
            } catch (e: CoreError) {
                tell(e.message.orEmpty())
            }
        }
    }

    /** Add the task in the row; the row stays for the next one. */
    fun addRow() {
        val r = row ?: return
        if (r.task.title.isBlank()) return endRow()
        add(r.task)
        row = r.next()
    }

    /** Close the row. A title typed in it is kept. */
    fun endRow() {
        row?.task?.let { if (it.title.isNotBlank()) add(it) }
        row = null
    }

    fun add(d: Draft) = act("add") {
        put("id", d.id)
        put("after", d.after)
        put("title", d.title)
        put("note", d.note)
        put("parent", d.parent?.id)
        put("flagged", d.flagged)
        put("tags", JsonArray(d.tags.map { JsonPrimitive(it.id) }))
        put("start", d.start)
        put("due", d.due)
    }

    fun edit(id: String, set: JsonObjectBuilder.() -> Unit) =
        act("edit", keep = id) { put("id", id); putJsonObject("set", set) }

    fun setStatus(id: String, want: String, confirmed: Boolean = false) {
        val message = when (want) {
            "completed" -> "Completed"
            "dropped" -> "Dropped"
            else -> null
        }
        act(
            "status", message, keep = id,
            then = { r -> r.confirm?.let { confirmSteps = ConfirmSteps(id, it) } },
        ) {
            put("id", id)
            put("want", want)
            put("confirmed", confirmed)
        }
    }

    fun undo(step: Long) {
        focus.scope.launch {
            try {
                val u = core.get<Undone>("undo") { put("step", step) }
                if (u.what == null) tell("Nothing to undo")
                revision++
                sync.changed()
            } catch (e: CoreError) {
                tell(e.message.orEmpty())
            }
        }
    }
}
