package com.digitalku.focusflow.core

import android.content.Context
import androidx.work.BackoffPolicy
import androidx.work.Constraints
import androidx.work.CoroutineWorker
import androidx.work.ExistingWorkPolicy
import androidx.work.NetworkType
import androidx.work.OneTimeWorkRequestBuilder
import androidx.work.WorkManager
import androidx.work.WorkerParameters
import com.digitalku.focusflow.FocusApp
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.put

data class SyncUi(
    val on: Boolean = false,
    val account: String? = null,
    val devices: List<DeviceLine> = emptyList(),
    val running: Boolean = false,
    val signingIn: Boolean = false,
    val lastSynced: Long? = null,
    val error: String? = null,
    val needsSignIn: Boolean = false,
    /** Dropbox has other data: ask whether to merge. */
    val needsChoice: Boolean = false,
)

/** When to sync (sync-design §6): on open, soon after a change, and on leaving the app. */
class SyncManager(private val context: Context, private val core: Core, private val scope: CoroutineScope) {
    private val tokens = TokenStore(context)
    private val prefs = context.getSharedPreferences("sync", Context.MODE_PRIVATE)
    private val state = MutableStateFlow(
        SyncUi(lastSynced = prefs.getLong(LAST, 0).takeIf { it > 0 }),
    )
    val ui = state.asStateFlow()

    /** Goes up when a sync changed the tasks here. */
    private val arrivals = MutableStateFlow(0)
    val arrived = arrivals.asStateFlow()

    private val oneAtATime = Mutex()
    private var soon: Job? = null

    /** Changed here since the last good sync began. */
    @Volatile
    private var unsent = false

    suspend fun refreshStatus(): SyncStatus {
        var s = core.get<SyncStatus>("sync_status")
        if (s.needsToken) {
            val token = withContext(Dispatchers.IO) { tokens.load() }
            if (token != null) {
                core.call("use_token") { put("token", token) }
                s = s.copy(needsToken = false)
            }
        }
        state.update {
            it.copy(on = s.on, account = s.account, devices = s.devices, needsSignIn = s.needsToken)
        }
        return s
    }

    fun changed() {
        unsent = true
        soon?.cancel()
        soon = scope.launch {
            delay(AFTER_CHANGE_MS)
            soon = null
            sync()
        }
    }

    fun syncSoon() {
        scope.launch { sync() }
    }

    /** Leaving the app: what is not sent yet goes out even when Android ends the app. */
    fun leaving() {
        if (!unsent || !state.value.on) return
        val work = OneTimeWorkRequestBuilder<SyncWorker>()
            .setConstraints(Constraints(requiredNetworkType = NetworkType.CONNECTED))
            .setInitialDelay(1, TimeUnit.SECONDS)
            .setBackoffCriteria(BackoffPolicy.EXPONENTIAL, 30, TimeUnit.SECONDS)
            .build()
        WorkManager.getInstance(context)
            .enqueueUniqueWork("sync", ExistingWorkPolicy.REPLACE, work)
    }

    /** One sync. Returns whether there is nothing left to retry. */
    suspend fun sync(choice: String? = null): Boolean = oneAtATime.withLock {
        try {
            val status = refreshStatus()
            if (!status.on || status.needsToken) return true
            if (state.value.needsChoice && choice == null) return true
            state.update { it.copy(running = true, needsChoice = false) }
            val hadUnsent = unsent
            unsent = false
            val r = core.get<SyncRound>("sync") { put("choice", choice) }
            if (r.state != "synced") unsent = hadUnsent || unsent
            finish(r, choice != null)
            r.state != "error"
        } catch (e: CoreError) {
            unsent = true
            state.update { it.copy(error = e.message) }
            false
        } finally {
            state.update { it.copy(running = false) }
        }
    }

    private suspend fun finish(r: SyncRound, chose: Boolean) {
        when (r.state) {
            "synced" -> {
                val now = System.currentTimeMillis()
                prefs.edit().putLong(LAST, now).apply()
                state.update { it.copy(lastSynced = now, error = null, needsSignIn = false) }
                refreshStatus()
                if (r.newIdentity) changed()
            }
            "choice" -> state.update { it.copy(needsChoice = true, error = null) }
            "sign_in" -> state.update { it.copy(needsSignIn = true, error = null) }
            "update" -> state.update {
                it.copy(error = "Dropbox has data from a newer FocusFlow. Update this app to keep syncing.")
            }
            "error" -> state.update { it.copy(error = r.message) }
        }
        if (r.changed || r.newIdentity || chose) arrivals.update { it + 1 }
    }

    /**
     * Sign in to Dropbox: [open] shows the page, then the core waits on this
     * device's own `localhost` for the browser to come back. Returns whether
     * it is connected now.
     */
    suspend fun signIn(open: (String) -> Unit): Boolean {
        state.update { it.copy(signingIn = true, error = null) }
        try {
            open(core.get<SignInUrl>("sign_in_start").url)
            val done = core.get<SignedIn>("sign_in_wait")
            val token = done.token ?: return false
            withContext(Dispatchers.IO) { tokens.save(token) }
            state.update { it.copy(on = true, needsSignIn = false, needsChoice = false) }
            syncSoon()
            return true
        } catch (e: CoreError) {
            state.update { it.copy(error = "Dropbox is not connected: ${e.message}") }
            return false
        } finally {
            state.update { it.copy(signingIn = false) }
        }
    }

    suspend fun cancelSignIn() {
        core.call("sign_in_cancel")
    }

    suspend fun disconnect() {
        soon?.cancel()
        core.call("disconnect")
        withContext(Dispatchers.IO) { tokens.clear() }
        prefs.edit().remove(LAST).apply()
        state.value = SyncUi()
    }

    private companion object {
        const val AFTER_CHANGE_MS = 4_000L
        const val LAST = "last"
    }
}

class SyncWorker(context: Context, params: WorkerParameters) : CoroutineWorker(context, params) {
    override suspend fun doWork(): Result {
        val done = (applicationContext as FocusApp).sync.sync()
        return if (done || runAttemptCount >= 5) Result.success() else Result.retry()
    }
}
