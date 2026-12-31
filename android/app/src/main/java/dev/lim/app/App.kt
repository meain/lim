package dev.lim.app

// The screen at hand: pairing, home, the finished ones or an open node.

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Modifier

@Composable
fun App(store: Store, modifier: Modifier) = CompositionLocalProvider(LocalStore provides store) {
    Column(modifier.fillMaxSize()) {
        Column(Modifier.weight(1f)) {
            val open = store.stack.lastOrNull()
            val starting = store.starting
            val shell = store.shell
            val page = store.page
            when {
                store.pairing == null -> Pair(store)
                store.shared != null -> {
                    BackHandler { store.dropShared() }
                    ShareScreen(store)
                }
                // The forms come before what they were asked from.
                starting != null -> {
                    val close = {
                        store.starting = null
                        store.attached.remove(NewAgent)
                        Unit
                    }
                    BackHandler(onBack = close)
                    StartAgent(store, starting, close)
                }
                shell != null -> {
                    BackHandler { store.shell = null }
                    NewTerminal(store, shell.parent) { store.shell = null }
                }
                open != null -> {
                    BackHandler { store.close(open) }
                    NodeScreen(store, open)
                }
                store.catching -> CatchUp(store)
                page == Page.Dashboard -> {
                    BackHandler { store.page = null }
                    Dashboard(store)
                }
                page == Page.Schedules -> {
                    BackHandler { store.page = null }
                    Schedules(store)
                }
                page is Page.One -> {
                    BackHandler { store.page = Page.Schedules }
                    OneSchedule(store, page.schedule)
                }
                else -> Home(store)
            }
        }
        UndoBar(store)
    }
    if (store.pairing != null) Overlays(store)
    store.offered?.let { offered ->
        AlertDialog(
            onDismissRequest = { store.offered = null },
            confirmButton = {
                LinkButton({
                    store.offered = null
                    store.pair(offered)
                }) { Text("Pair") }
            },
            dismissButton = { LinkButton({ store.offered = null }) { Text("Cancel") } },
            text = {
                Text(
                    "Pair with the computer behind this link?" +
                        (if (store.pairing != null) " It replaces the one you use now." else "") +
                        " Only accept a code your own computer is showing.",
                )
            },
        )
    }
    store.failure?.let {
        AlertDialog(
            onDismissRequest = { store.failure = null },
            confirmButton = { LinkButton({ store.failure = null }) { Text("OK") } },
            text = { Text(it) },
        )
    }
}
