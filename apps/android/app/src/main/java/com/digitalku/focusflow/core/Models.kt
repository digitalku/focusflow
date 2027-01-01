package com.digitalku.focusflow.core

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

@Serializable
data class TagRef(val id: String, val name: String, val color: String? = null)

@Serializable
data class Ref(
    val id: String,
    val title: String,
    @SerialName("is_project") val isProject: Boolean = false,
)

@Serializable
data class ViewData(val today: String, val sections: List<SectionData>)

@Serializable
data class SectionData(val group: String? = null, val rows: List<RowData>)

/** A line of a list: a task, or a folder or tag above tasks. */
@Serializable
data class RowData(
    val type: String,
    val id: String,
    val depth: Int,
    @SerialName("has_children") val hasChildren: Boolean = false,
    val title: String,
    val note: String = "",
    @SerialName("is_project") val isProject: Boolean = false,
    val status: String = "available",
    @SerialName("own_status") val ownStatus: String = "active",
    val flagged: Boolean = false,
    val waiting: Boolean = false,
    @SerialName("on_hold") val onHold: Boolean = false,
    val nested: Boolean = false,
    val project: String? = null,
    @SerialName("project_id") val projectId: String? = null,
    val due: String? = null,
    val overdue: Boolean = false,
    @SerialName("due_soon") val dueSoon: Boolean = false,
    val start: String? = null,
    val repeats: Boolean = false,
    val tags: List<TagRef> = emptyList(),
    val color: String? = null,
) {
    val isTask get() = type == "task"
    val done get() = status == "completed" || status == "dropped"
}

@Serializable
data class OutlineLine(
    val id: String,
    val folder: Boolean,
    val depth: Int,
    val name: String,
    val type: String? = null,
    @SerialName("on_hold") val onHold: Boolean = false,
    val count: Int = 0,
    val due: String? = null,
    val overdue: Boolean = false,
    val deferred: Boolean = false,
)

@Serializable
data class TagLine(
    val id: String,
    val name: String,
    val color: String? = null,
    val depth: Int,
    @SerialName("on_hold") val onHold: Boolean = false,
    val count: Int = 0,
)

@Serializable
data class Counts(val inbox: Int = 0, val forecast: Int = 0, val flagged: Int = 0)

@Serializable
data class DeletedLine(val id: String, val title: String, val at: Long)

@Serializable
data class Repeat(val unit: String, val interval: Int, val from: String)

@Serializable
data class ProjectRole(
    val type: String,
    @SerialName("on_hold") val onHold: Boolean,
    val folder: Ref? = null,
)

@Serializable
data class TaskDetail(
    val id: String,
    val today: String,
    val title: String,
    val note: String,
    @SerialName("own_status") val ownStatus: String,
    val status: String,
    val waiting: Boolean,
    val flagged: Boolean,
    @SerialName("project_role") val projectRole: ProjectRole? = null,
    val sequential: Boolean,
    val start: String? = null,
    /** The date is that of the task it is in: it has none of its own. */
    @SerialName("start_follows") val startFollows: Boolean = false,
    val due: String? = null,
    @SerialName("due_follows") val dueFollows: Boolean = false,
    @SerialName("owns_energy") val ownsEnergy: Boolean,
    val energy: String? = null,
    @SerialName("may_repeat") val mayRepeat: Boolean,
    val repeat: Repeat? = null,
    val parent: Ref? = null,
    @SerialName("in_project") val inProject: Ref? = null,
    val tags: List<TagRef>,
    val steps: List<RowData>,
)

/** Where a task added next to another one goes, and the dates it starts with. */
@Serializable
data class NewBelow(val parent: Ref? = null, val after: String? = null, val start: String? = null, val due: String? = null)

/** What a change did: the undo step, and open steps to confirm first. */
@Serializable
data class Changed(val step: Long? = null, val confirm: Int? = null, val id: String? = null)

@Serializable
data class Undone(val what: String? = null)

@Serializable
data class DeviceLine(val name: String, val platform: String, val `this`: Boolean)

@Serializable
data class SyncStatus(
    val on: Boolean,
    @SerialName("needs_token") val needsToken: Boolean,
    val account: String? = null,
    val devices: List<DeviceLine> = emptyList(),
)

@Serializable
data class SyncRound(
    val state: String,
    val message: String? = null,
    val changed: Boolean = false,
    @SerialName("new_identity") val newIdentity: Boolean = false,
)

@Serializable
data class SignInUrl(val url: String)

@Serializable
data class SignedIn(
    val cancelled: Boolean = false,
    val token: String? = null,
    val account: String? = null,
)
