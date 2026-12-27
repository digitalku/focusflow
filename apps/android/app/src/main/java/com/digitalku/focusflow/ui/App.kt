package com.digitalku.focusflow.ui

import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.systemBars
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.Label
import androidx.compose.material.icons.outlined.CalendarToday
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.outlined.Inbox
import androidx.compose.material.icons.outlined.MoreHoriz
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.NavigationRail
import androidx.compose.material3.NavigationRailItem
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarDuration
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.VerticalDivider
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.digitalku.focusflow.AppModel
import com.digitalku.focusflow.Page
import com.digitalku.focusflow.Tab
import com.digitalku.focusflow.core.CoreError
import com.digitalku.focusflow.core.Counts
import kotlinx.coroutines.flow.collectLatest
import kotlinx.serialization.json.put

/** Read from the core now and after every change; null until the first answer. */
@Composable
inline fun <reified T> read(
    model: AppModel,
    vararg keys: Any?,
    crossinline load: suspend () -> T,
): T? {
    val value by produceState<T?>(null, model.revision, *keys) {
        try {
            value = load()
        } catch (e: CoreError) {
            model.tell(e.message.orEmpty())
        }
    }
    return value
}

@Composable
fun FocusFlowApp(model: AppModel) {
    val snackbar = remember { SnackbarHostState() }
    LaunchedEffect(Unit) {
        model.messages.collectLatest { m ->
            val r = snackbar.showSnackbar(
                m.text,
                actionLabel = if (m.step != null) "Undo" else null,
                duration = if (m.step != null) SnackbarDuration.Long else SnackbarDuration.Short,
            )
            if (r == SnackbarResult.ActionPerformed && m.step != null) model.undo(m.step)
        }
    }
    LaunchedEffect(model.revision, model.focused) { model.checkFocus() }
    BackHandler(enabled = model.canGoBack) { model.back() }

    val holder = rememberSaveableStateHolder()
    BoxWithConstraints {
        // An unfolded foldable, a tablet, a phone on its side.
        val wide = maxWidth >= 680.dp
        val half = maxWidth / 2
        val editing = model.pages.last() as? Page.Editor
        val list = model.listPage
        val bar = !wide && editing == null && list != Page.Search
        Scaffold(
            contentWindowInsets = WindowInsets(0),
            snackbarHost = {
                SnackbarHost(snackbar, if (bar) Modifier else Modifier.navigationBarsPadding().imePadding())
            },
            bottomBar = { if (bar) Tabs(model) },
        ) { pad ->
            // Both sides keep their place in the tree, so folding the device keeps what is being typed.
            Row(
                Modifier.padding(pad).consumeWindowInsets(pad)
                    .windowInsetsPadding(WindowInsets.systemBars.union(WindowInsets.displayCutout).only(WindowInsetsSides.Horizontal)),
            ) {
                if (wide || editing == null) {
                    // The rail and the list end in the middle, where a foldable folds.
                    Row(if (wide) Modifier.width(half) else Modifier.weight(1f)) {
                        if (wide) Rail(model)
                        AnimatedContent(
                            list,
                            if (wide) Modifier.weight(1f).windowInsetsPadding(WindowInsets.navigationBars.only(WindowInsetsSides.Bottom))
                            else Modifier.weight(1f),
                            transitionSpec = { fadeIn(tween(120)) togetherWith fadeOut(tween(80)) },
                            label = "list",
                        ) { p -> holder.SaveableStateProvider(p.toString()) { PageContent(model, p) } }
                    }
                }
                if (wide) VerticalDivider(color = MaterialTheme.colorScheme.outlineVariant)
                if (wide || editing != null) {
                    AnimatedContent(
                        editing, Modifier.weight(1f).fillMaxHeight(),
                        transitionSpec = { fadeIn(tween(120)) togetherWith fadeOut(tween(80)) },
                        label = "task",
                    ) { p ->
                        if (p == null) NoTask(list)
                        else holder.SaveableStateProvider(p.toString()) { EditorPage(model, p.id, beside = wide) }
                    }
                }
            }
        }
    }

    model.draft?.let { QuickAdd(model, it) }
    model.confirmSteps?.let { c ->
        val steps = count(c.open, "subtask")
        AlertDialog(
            onDismissRequest = { model.confirmSteps = null },
            title = { Text("Complete all?") },
            text = {
                Text(if (c.open == 1) "$steps is not done yet. Complete it too?" else "$steps are not done yet. Complete them too?")
            },
            confirmButton = {
                TextButton({
                    model.confirmSteps = null
                    model.setStatus(c.id, "completed", confirmed = true)
                }) { Text("Complete all") }
            },
            dismissButton = { TextButton({ model.confirmSteps = null }) { Text("Cancel") } },
        )
    }
    SyncQuestions(model)
}

@Composable
private fun PageContent(model: AppModel, page: Page) {
    when (page) {
        is Page.Home -> when (page.tab) {
            Tab.Inbox -> ListPage(model, "inbox", "Inbox")
            Tab.Forecast -> ListPage(model, "forecast", "Forecast")
            Tab.Projects -> ProjectsPage(model)
            Tab.Tags -> TagsPage(model)
            Tab.More -> MorePage(model)
        }
        is Page.Project -> ListPage(model, "projects", page.title, project = page.id)
        is Page.Tag -> ListPage(model, "tags", page.title, tag = page.id)
        is Page.Perspective -> ListPage(model, page.view, page.title)
        is Page.Editor -> Unit // Beside the list, or in its place.
        Page.Search -> SearchPage(model)
        Page.Deleted -> DeletedPage(model)
        Page.Sync -> SyncPage(model)
    }
}

/** The right side of a wide screen while no task is open. */
@Composable
private fun NoTask(list: Page) {
    val tasks = list !is Page.Home || list.tab == Tab.Inbox || list.tab == Tab.Forecast
    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
        if (tasks && list != Page.Sync && list != Page.Deleted) {
            Text("Tap a task to see it here", color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

private class TabLook(val tab: Tab, val selected: Boolean, val icon: @Composable () -> Unit)

@Composable
private fun tabLooks(model: AppModel): List<TabLook> {
    val counts = read(model, model.focused?.id) { model.core.get<Counts>("counts") { put("focus", model.focused?.id) } } ?: Counts()
    val sync by model.sync.ui.collectAsStateWithLifecycle()
    val current = (model.pages.first() as? Page.Home)?.tab
    return Tab.entries.map { tab ->
        val (icon, n) = when (tab) {
            Tab.Inbox -> Icons.Outlined.Inbox to counts.inbox
            Tab.Forecast -> Icons.Outlined.CalendarToday to counts.forecast
            Tab.Projects -> Icons.Outlined.Folder to 0
            Tab.Tags -> Icons.AutoMirrored.Outlined.Label to 0
            Tab.More -> Icons.Outlined.MoreHoriz to 0
        }
        TabLook(tab, tab == current) {
            BadgedBox({
                if (n > 0) Badge { Text("$n") }
                if (tab == Tab.More && sync.needsSignIn) Badge()
            }) { Icon(icon, null) }
        }
    }
}

@Composable
private fun Tabs(model: AppModel) = NavigationBar {
    for (t in tabLooks(model)) {
        NavigationBarItem(t.selected, { model.select(t.tab) }, t.icon, label = { Text(t.tab.name) })
    }
}

@Composable
private fun Rail(model: AppModel) = NavigationRail {
    for (t in tabLooks(model)) {
        NavigationRailItem(t.selected, { model.select(t.tab) }, t.icon, label = { Text(t.tab.name) })
    }
}
