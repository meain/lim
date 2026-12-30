package dev.lim.app

import android.app.Application
import android.os.Handler
import android.os.Looper
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.AndroidViewModel
import org.json.JSONArray
import org.json.JSONObject
import uniffi.lim_ffi.LimClient
import uniffi.lim_ffi.LimException
import uniffi.lim_ffi.NoteDraft
import uniffi.lim_ffi.SlashMatch
import uniffi.lim_ffi.Update
import uniffi.lim_ffi.Wake

/** The content of one open node. */
class Detail {
    var loaded by mutableStateOf(false)
    var json by mutableStateOf(JSONObject())
    /** The agent's own transcript. */
    val items = mutableStateListOf<Pair<String, JSONObject>>()
    /** Goes up with every change, for what is read on demand. */
    var revision by mutableIntStateOf(0)
        private set
    /** A terminal's screen. */
    var screen by mutableStateOf<Screen?>(null)
    /**
     * The scrollback and the screen as they were when older lines were asked
     * for, so that output does not move what is being read.
     */
    var frozen by mutableStateOf<List<Line>?>(null)
    var wantsOlder = false

    fun take(detail: JSONObject) {
        loaded = true
        json = detail
        items.clear()
        items.addAll(detail.optJSONArray("items").objects().map { it.getString("id") to it })
        revision++
    }

    fun put(item: JSONObject) {
        revision++
        // A subagent's is read when its transcript is open.
        if (item.str("job") != null) return
        val id = item.getString("id")
        val i = items.indexOfLast { it.first == id }
        if (i < 0) items.add(id to item) else items[i] = id to item
    }
}

/** A note being written in, or not saved yet. */
class Writing(val draft: NoteDraft) {
    /** Goes up when the draft changed other than by typing. */
    var version by mutableIntStateOf(0)
    /** The keyboard is in the middle of a word: others' changes wait. */
    var composing = false
}

class Store(app: Application) : AndroidViewModel(app) {
    private val prefs = app.getSharedPreferences("lim", 0)
    private val main = Handler(Looper.getMainLooper())
    private var client: LimClient? = null

    var pairing by mutableStateOf(saved())
        private set
    var connected by mutableStateOf(false)
        private set
    /** Why pairing failed or the server turned us away. */
    var refusal by mutableStateOf<String?>(null)
        private set
    /** The last failed command, until dismissed. */
    var failure by mutableStateOf<String?>(null)
    var rows by mutableStateOf(emptyList<Row>())
        private set
    var asks by mutableStateOf(emptyList<Ask>())
        private set
    var collapsed by mutableStateOf(prefs.getStringSet("collapsed", emptySet())!!.toSet())
        private set
    /** Open nodes, the last on top. */
    val stack = mutableStateListOf<String>()
    val details = mutableStateMapOf<String, Detail>()
    /** Goes up with every command that was accepted. */
    var done by mutableIntStateOf(0)
        private set
    /** Goes up when the `/` commands of some folder arrive or change. */
    var slash by mutableIntStateOf(0)
        private set
    private val opening = mutableSetOf<String>()
    val writings = mutableStateMapOf<String, Writing>()
    /** Saves on their way, with the note each is of. */
    private val saves = mutableMapOf<String, String>()

    init {
        pairing?.let(::connect)
    }

    private fun saved(): Pairing? {
        val url = prefs.getString("url", null) ?: return null
        return Pairing(url, prefs.getString("token", null) ?: return null)
    }

    fun pair(next: Pairing) {
        unpair()
        pairing = next
        prefs.edit().putString("url", next.url).putString("token", next.token).apply()
        connect(next)
    }

    fun unpair() {
        client?.destroy()
        client = null
        pairing = null
        connected = false
        refusal = null
        failure = null
        rows = emptyList()
        asks = emptyList()
        stack.clear()
        details.clear()
        writings.clear()
        saves.clear()
        prefs.edit().remove("url").remove("token").apply()
    }

    private fun connect(to: Pairing) {
        // Called off the main thread.
        val wake = object : Wake {
            override fun wake() {
                main.post(::poll)
            }
        }
        try {
            client = LimClient.connect(to.url, to.token, "android", wake)
        } catch (e: LimException) {
            unpair()
            refusal = e.message
        }
    }

    private fun poll() {
        val client = client ?: return
        var tree = false
        var inbox = false
        val reload = mutableSetOf<String>()
        val screens = mutableSetOf<String>()
        for (update in client.poll()) {
            when (update) {
                is Update.Connected -> connected = true
                is Update.Disconnected -> connected = false
                is Update.Refused -> {
                    val reason = update.reason
                    unpair()
                    refusal = reason
                    return
                }
                is Update.Reset -> {
                    tree = true
                    inbox = true
                    reload += details.keys
                }
                is Update.Tree -> tree = true
                is Update.Inbox -> inbox = true
                is Update.Schedules -> {}
                // Start options are re-read along with the tree.
                is Update.StartOptions -> tree = true
                is Update.SlashCommands -> slash++
                is Update.Content -> reload += update.node
                is Update.Paged -> reload += update.node
                is Update.ItemAdded -> item(update.node, update.item)
                is Update.ItemChanged -> item(update.node, update.item)
                is Update.TextAppended -> item(update.node, update.item)
                is Update.Screen -> screens += update.node
                is Update.Scrollback -> freeze(update.node)
                is Update.Done -> if (!saved(update.command, true)) {
                    done++
                    if (opening.remove(update.command)) update.created?.let(::open)
                }
                is Update.Failed -> {
                    opening.remove(update.command)
                    // One that met another change is merged and sent again.
                    if (!saved(update.command, false) || update.code != "conflict") failure = update.reason
                }
            }
        }
        if (tree) {
            rows = rows(client.treeJson())
            // Removed nodes close.
            val ids = rows.mapTo(HashSet()) { it.node.id }
            stack.filter { it !in ids }.forEach(::close)
        }
        if (inbox) asks = asks(client.asksJson())
        reload.forEach(::load)
        screens.forEach(::show)
        writings.keys.toList().forEach(::catchUp)
    }

    /** The draft of an open note. */
    fun writing(node: String): Writing? = writings[node] ?: details[node]?.json?.optJSONObject("note")?.let {
        Writing(NoteDraft(it.getLong("revision").toULong(), it.getString("markdown"))).also { w -> writings[node] = w }
    }

    /** Takes in what others changed. */
    fun catchUp(node: String) {
        val writing = writings[node] ?: return
        val note = details[node]?.json?.optJSONObject("note") ?: return
        if (writing.composing) return
        val before = writing.draft.text()
        writing.draft.arrived(note.getLong("revision").toULong(), note.getString("markdown"))
        if (writing.draft.text() != before) writing.version++
    }

    /** Saves a draft now; one that is on its way is followed by another. */
    fun save(node: String) {
        val client = client ?: return
        val draft = writings[node]?.draft ?: return
        val save = draft.save() ?: return
        try {
            saves[client.send(Commands.editNote(node, save.revision.toLong(), save.markdown))] = node
        } catch (e: LimException) {
            draft.saved(false)
            failure = e.message
        }
    }

    private fun saved(command: String, ok: Boolean): Boolean {
        val node = saves.remove(command) ?: return false
        val draft = writings[node]?.draft ?: return true
        draft.saved(ok)
        // After the poll, when what the note is now has been taken in.
        main.post {
            catchUp(node)
            if (ok || !draft.dirty()) {
                if (draft.dirty()) save(node) else if (node !in stack) writings.remove(node)
            } else {
                main.postDelayed({ save(node) }, 1000)
            }
        }
        return true
    }

    private fun show(node: String) {
        val detail = details[node] ?: return
        client?.screenJson(node)?.let { detail.screen = screen(it) }
    }

    private fun freeze(node: String) {
        val detail = details[node] ?: return
        if (!detail.wantsOlder) return
        val above = client?.scrollbackJson(node) ?: return
        show(node)
        detail.frozen = lines(above) + used(detail.screen?.lines.orEmpty())
    }

    /** The `/` commands to offer for what is typed before the caret. */
    fun slashMatches(harness: String, cwd: String, text: String, caret: Int): List<SlashMatch> =
        client?.slashMatches(harness, cwd, text, caret.toUInt()).orEmpty()

    /** What the command that was just filled in takes. */
    fun slashHint(harness: String, cwd: String, text: String): String? = client?.slashHint(harness, cwd, text)

    /** Types into a terminal. */
    fun input(node: String, data: String) {
        client?.input(node, data)
    }

    /** Loads the lines above a terminal's screen. */
    fun older(node: String) {
        details[node]?.wantsOlder = true
        client?.scrollback(node)
    }

    /** Back to the screen as it is now. */
    fun live(node: String) {
        val detail = details[node] ?: return
        if (!detail.wantsOlder) return
        detail.wantsOlder = false
        detail.frozen = null
        client?.dropScrollback(node)
    }

    private fun load(node: String) {
        val detail = details[node] ?: return
        show(node)
        client?.detailJson(node)?.let { detail.take(JSONObject(it)) }
    }

    /** A subagent's transcript. */
    fun jobItems(node: String, job: String): List<JSONObject> =
        client?.jobItemsJson(node, job)?.let { JSONArray(it).objects() } ?: emptyList()

    /** One item of an open node, wherever in it. */
    fun itemOf(node: String, item: String): JSONObject? = client?.itemJson(node, item)?.let(::JSONObject)

    private fun item(node: String, item: String) {
        val detail = details[node] ?: return
        client?.itemJson(node, item)?.let { detail.put(JSONObject(it)) }
    }

    /** Read when asked for: the client announces no change to it. */
    fun startOptions() = client?.let { dev.lim.app.startOptions(it.startOptionsJson()) } ?: StartOptions()

    fun node(id: String) = rows.firstOrNull { it.node.id == id }?.node

    /** An open node is brought forward, never opened twice. */
    fun open(id: String) {
        if (!stack.remove(id)) {
            details[id] = Detail()
            client?.subscribe(id)
            load(id)
        }
        stack.add(id)
    }

    fun close(id: String) {
        if (stack.remove(id)) {
            live(id)
            writings[id]?.let {
                it.draft.leave()
                it.composing = false
                save(id)
                if (!it.draft.saving()) writings.remove(id)
            }
            details.remove(id)
            client?.unsubscribe(id)
        }
    }

    fun page(node: String) {
        client?.page(node)
    }

    fun resume() {
        client?.retryNow()
    }

    /** Commands sent while disconnected go out on reconnecting. */
    fun send(command: String, openCreated: Boolean = false) {
        val client = client ?: return
        try {
            val id = client.send(command)
            if (openCreated) opening += id
        } catch (e: LimException) {
            failure = e.message
        }
    }

    fun toggle(id: String) {
        collapsed = if (id in collapsed) collapsed - id else collapsed + id
        prefs.edit().putStringSet("collapsed", collapsed).apply()
    }

    override fun onCleared() {
        client?.destroy()
        client = null
    }
}
