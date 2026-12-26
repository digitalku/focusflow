package com.digitalku.focusflow.ui

import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.text.format.DateUtils
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.core.net.toUri
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.digitalku.focusflow.AppModel
import com.digitalku.focusflow.BuildConfig
import com.digitalku.focusflow.FocusApp
import com.digitalku.focusflow.MainActivity
import kotlinx.coroutines.launch

/**
 * Show [url] in a browser tab on top of FocusFlow: with a tab in FocusFlow's
 * own task Android keeps it awake to hear the answer.
 */
private fun openTab(context: Context, url: String) {
    val tab = Intent(Intent.ACTION_VIEW, url.toUri())
        .putExtras(Bundle().apply { putBinder("android.support.customtabs.extra.SESSION", null) })
    context.startActivity(tab)
}

private fun connect(model: AppModel, context: Context) {
    val app = context.applicationContext as FocusApp
    app.scope.launch {
        val connected = try {
            model.sync.signIn { openTab(context, it) }
        } catch (_: ActivityNotFoundException) {
            model.sync.cancelSignIn()
            model.tell("Signing in to Dropbox needs a web browser")
            false
        }
        if (connected) {
            // Close the browser tab and come back.
            app.startActivity(
                Intent(app, MainActivity::class.java)
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP),
            )
            model.tell("Connected to Dropbox")
        }
    }
}

@Composable
fun SyncPage(model: AppModel) {
    val s by model.sync.ui.collectAsStateWithLifecycle()
    val context = LocalContext.current
    val app = context.applicationContext as FocusApp
    var leaving by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) { model.sync.refreshStatus() }
    PageFrame(model, "Sync") {
        Column(
            Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(20.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            val quiet = MaterialTheme.colorScheme.onSurfaceVariant
            if (!s.on) {
                Text("Sync with Dropbox", style = MaterialTheme.typography.titleLarge)
                Text(
                    "Keep the same tasks on this device and your computers. FocusFlow can only see its own folder, " +
                        "Apps/DigitalkuFocusFlow. Without sync, tasks stay on this device only.",
                    color = quiet,
                )
            } else {
                Text("Dropbox", style = MaterialTheme.typography.titleLarge)
                s.account?.takeIf { it.isNotBlank() }?.let { Text(it) }
                val last = s.lastSynced?.let {
                    DateUtils.getRelativeTimeSpanString(it, System.currentTimeMillis(), DateUtils.MINUTE_IN_MILLIS)
                }
                Text(
                    when {
                        s.running -> "Syncing…"
                        s.needsSignIn -> "Dropbox needs you to sign in again to keep syncing."
                        last != null -> "Last synced: $last"
                        else -> "Not synced yet"
                    },
                    color = quiet,
                )
            }
            s.error?.let { Text(it, color = MaterialTheme.colorScheme.error) }

            if (s.signingIn) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(14.dp)) {
                    CircularProgressIndicator(Modifier.size(22.dp), strokeWidth = 2.dp)
                    Text("Waiting for the browser…", Modifier.weight(1f))
                    TextButton({ app.scope.launch { model.sync.cancelSignIn() } }) { Text("Cancel") }
                }
            } else if (!s.on || s.needsSignIn) {
                Button({ connect(model, context) }, Modifier.fillMaxWidth()) {
                    Text(if (s.on) "Sign in again" else "Connect Dropbox")
                }
            } else {
                Button({ model.sync.syncSoon() }, Modifier.fillMaxWidth(), enabled = !s.running) { Text("Sync now") }
            }
            if (s.on) {
                OutlinedButton({ leaving = true }, Modifier.fillMaxWidth()) { Text("Disconnect") }
                if (s.devices.isNotEmpty()) {
                    Text("Devices", Modifier.padding(top = 12.dp), style = MaterialTheme.typography.titleSmall)
                    for (d in s.devices) Text(if (d.`this`) "${d.name} (this device)" else "${d.name} · ${d.platform}")
                }
            }
            Text(
                "FocusFlow ${BuildConfig.VERSION_NAME}", Modifier.padding(top = 24.dp),
                style = MaterialTheme.typography.labelMedium, color = quiet,
            )
        }
    }
    if (leaving) {
        ConfirmDialog(
            "Disconnect Dropbox?",
            "This device stops syncing. Its tasks stay here, and other devices keep syncing with Dropbox.",
            "Disconnect", { leaving = false },
        ) {
            app.scope.launch {
                model.sync.disconnect()
                model.tell("Dropbox is disconnected")
            }
        }
    }
}

/** Dropbox has data that this device never joined, and both sides have tasks. */
@Composable
fun SyncQuestions(model: AppModel) {
    val s by model.sync.ui.collectAsStateWithLifecycle()
    if (!s.needsChoice) return
    val app = LocalContext.current.applicationContext as FocusApp
    val answer = { choice: String -> app.scope.launch { model.sync.sync(choice) }; Unit }
    AlertDialog(
        onDismissRequest = {},
        title = { Text("Dropbox already has FocusFlow data") },
        text = {
            Column {
                Text(
                    "Merge combines it with the tasks on this device. You can also keep only one side: " +
                        "the other side is kept as a backup.",
                )
                Button({ answer("merge") }, Modifier.fillMaxWidth().padding(top = 16.dp)) { Text("Merge") }
                OutlinedButton({ answer("cloud") }, Modifier.fillMaxWidth()) { Text("Use Dropbox data") }
                OutlinedButton({ answer("local") }, Modifier.fillMaxWidth()) { Text("Use this device's data") }
            }
        },
        confirmButton = {
            TextButton({ app.scope.launch { model.sync.disconnect() } }) { Text("Don't sync") }
        },
    )
}
