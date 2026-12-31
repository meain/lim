package dev.lim.app

import android.os.Build
import android.net.Network
import android.net.ConnectivityManager
import android.app.Application
import android.os.Handler
import android.os.Looper
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import android.net.Uri
import android.util.Base64
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import uniffi.lim_ffi.LimClient
import uniffi.lim_ffi.LimException
import uniffi.lim_ffi.NoteDraft
import uniffi.lim_ffi.SlashMatch
import uniffi.lim_ffi.Update
import uniffi.lim_ffi.Wake
import uniffi.lim_ffi.messageWithImages
import uniffi.lim_ffi.newDeviceKey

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

/**
 * An agent about to be started: where, and what its message begins as. With
 * [schedule] it is one that is started on a timer.
 */
data class Starting(val parent: String?, val text: String, val schedule: ScheduleForm? = null)

/** The field images from another app wait in, and that of a new agent. */
const val Shared = "shared"
const val NewAgent = ""

/** A schedule being made, or changed when [edit] says which. */
data class ScheduleForm(val edit: String?)

/** A terminal about to be made under [parent]. */
data class NewShell(val parent: String?)

/** A screen beside the tree, reached from the home screen. */
sealed interface Page {
    data object Dashboard : Page
    data object Schedules : Page
    data class One(val schedule: String) : Page
}

/** What is asked or offered over the screen, about a node. */
sealed interface Over {
    data class Menu(val node: String) : Over
    data class Rename(val node: String) : Over
    data class Move(val node: String) : Over
    data class Emoji(val node: String) : Over
    data class Model(val node: String) : Over
    data class Mode(val node: String) : Over
    data class Details(val node: String) : Over
    data class Delete(val node: String) : Over
    /** Asked first, as something in it is running. */
    data class Archive(val node: String) : Over
    data class NewNote(val parent: String?) : Over
}

class Store(app: Application) : AndroidViewModel(app) {
    private val prefs = app.getSharedPreferences("lim", 0)
    private val main = Handler(Looper.getMainLooper())
    /** Has the client look again when the network changes, such as Wi-Fi to mobile. */
    private val network = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) {
            main.post { client?.retryNow() }
        }
    }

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
    /** The tree without what is archived. */
    var rows by mutableStateOf(emptyList<Row>())
        private set
    /** All of it. */
    var allRows by mutableStateOf(emptyList<Row>())
        private set
    var showArchived by mutableStateOf(false)
    var schedules by mutableStateOf(emptyList<Schedule>())
        private set
    var page by mutableStateOf<Page?>(null)
    /** What the tree is searched for; null when it is not. */
    var query by mutableStateOf<String?>(null)
    val homeList = LazyListState()
    var over by mutableStateOf<Over?>(null)
    var shell by mutableStateOf<NewShell?>(null)
    /** Nodes new to this phone and not opened on it. */
    private var seenHere by mutableStateOf(savedSeen())
    /** Whether the server's tree has arrived, which the first look waits for. */
    private var arrived = false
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
    /** What to do with the node a command creates. */
    private val opening = mutableMapOf<String, (String) -> Unit>()
    /** What to do once a command is accepted. */
    private val accepted = mutableMapOf<String, () -> Unit>()
    /** The form for a new agent, when it is open. */
    var starting by mutableStateOf<Starting?>(null)
    /** Whether the finished agents are being gone through. */
    var catching by mutableStateOf(false)
        private set
    /** Those put off meanwhile, the first one first. */
    private val later = mutableStateListOf<String>()
    /** How many turns of an agent are known here to be seen, before the server says so. */
    private val told = mutableStateMapOf<String, Long>()
    /** What was archived last, while that can be undone. */
    var archived by mutableStateOf<Node?>(null)
        private set
    /** Loaded without being open. */
    private var peeked = emptyList<String>()
    /** The app is in front of someone. */
    private var watched = false
    val writings = mutableStateMapOf<String, Writing>()
    /** Saves on their way, with the note each is of. */
    private val saves = mutableMapOf<String, String>()

    /** The images waiting to be sent, by the agent whose message they go with. */
    val attached = mutableStateMapOf<String, List<Pending>>()
    /** How many images of a field are still being read. */
    val reading = mutableStateMapOf<String, Int>()
    /** Images that messages link to. */
    val pictures = mutableStateMapOf<String, Sent>()
    /** The ones that are here, the oldest first. */
    private val kept = ArrayDeque<String>()
    /** Goes up when one arrives, which moves what is under it. */
    var arrivals by mutableIntStateOf(0)
        private set
    /** Text that came with what another app shared; not null while it waits for an agent. */
    var shared by mutableStateOf<String?>(null)
        private set

    /** Where each agent's review was left. */
    private val reviews = mutableMapOf<String, ReviewUi>()

    fun reviewUi(node: String) = reviews.getOrPut(node) { ReviewUi() }

    /** A changed file in full, once [readFile] has brought it. */
    fun fileLines(node: String, path: String): List<String>? =
        client?.fileJson(node, path)?.let { JSONArray(it).strings() }

    fun readFile(node: String, path: String) {
        client?.file(node, path)
    }

    /** What is being typed to each agent, kept until it is sent. */
    private val typing = mutableStateMapOf<String, TextFieldValue>()

    fun typed(agent: String): TextFieldValue = typing[agent]
        ?: prefs.getString("typed:$agent", null).orEmpty().let { TextFieldValue(it, TextRange(it.length)) }

    fun type(agent: String, value: TextFieldValue) {
        val changed = value.text != typed(agent).text
        typing[agent] = value
        if (!changed) return
        prefs.edit().apply { if (value.text.isEmpty()) remove("typed:$agent") else putString("typed:$agent", value.text) }.apply()
    }

    init {
        app.getSystemService(ConnectivityManager::class.java).registerDefaultNetworkCallback(network)
        pairing?.let(::connect)
    }

    private fun saved(): Pairing? {
        val url = prefs.getString("url", null) ?: return null
        return Pairing(url, prefs.getString("token", null) ?: return null)
    }

    private fun savedSeen(): Seen? {
        val known = prefs.getStringSet("known", null) ?: return null
        return Seen(known.toSet(), prefs.getStringSet("fresh", emptySet())!!.toSet())
    }

    private fun remember(seen: Seen) {
        if (seen == seenHere) return
        seenHere = seen
        prefs.edit().putStringSet("known", seen.known).putStringSet("fresh", seen.fresh).apply()
    }

    /** A pairing link that was opened, until it is accepted or dismissed. */
    var offered by mutableStateOf<Pairing?>(null)

    /** This phone's key, which the computer knows it by. */
    private fun deviceKey(): ByteArray {
        prefs.getString("key", null)?.let { return Base64.decode(it, Base64.NO_WRAP) }
        return newDeviceKey().also { prefs.edit().putString("key", Base64.encodeToString(it, Base64.NO_WRAP)).apply() }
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
        allRows = emptyList()
        showArchived = false
        schedules = emptyList()
        page = null
        query = null
        over = null
        shell = null
        seenHere = null
        arrived = false
        accepted.clear()
        asks = emptyList()
        stack.clear()
        details.clear()
        writings.clear()
        saves.clear()
        opening.clear()
        starting = null
        catching = false
        later.clear()
        told.clear()
        archived = null
        peeked = emptyList()
        attached.keys.filter { it != Shared }.forEach(attached::remove)
        pictures.clear()
        kept.clear()
        typing.clear()
        reviews.clear()
        prefs.edit().apply { prefs.all.keys.filter { it.startsWith("typed:") }.forEach(::remove) }
            .remove("url").remove("token").remove("known").remove("fresh").apply()
    }

    private fun connect(to: Pairing) {
        // Called off the main thread.
        val wake = object : Wake {
            override fun wake() {
                main.post(::poll)
            }
        }
        try {
            client = if (to.remote) {
                Native.init(getApplication())
                LimClient.connectRemote(to.url, to.token, deviceKey(), "${Build.MANUFACTURER} ${Build.MODEL}", wake)
            } else {
                LimClient.connect(to.url, to.token, "android", wake)
            }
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
                is Update.Disconnected -> {
                    connected = false
                    // Asked for again, as the answer is not coming.
                    pictures.filterValues { it == Sent.Asked }.keys.toList().forEach(pictures::remove)
                }
                is Update.Attachment -> arrived(update.name, update.data)
                is Update.Refused -> {
                    val reason = update.reason
                    unpair()
                    refusal = reason
                    return
                }
                is Update.Reset -> {
                    arrived = true
                    schedules = schedules(client.schedulesJson())
                    tree = true
                    inbox = true
                    reload += details.keys
                }
                is Update.Tree -> tree = true
                is Update.Inbox -> inbox = true
                is Update.Schedules -> schedules = schedules(client.schedulesJson())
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
                    opening.remove(update.command)?.let { then -> update.created?.let(then) }
                    accepted.remove(update.command)?.invoke()
                }
                is Update.Failed -> {
                    opening.remove(update.command)
                    accepted.remove(update.command)
                    // One that met another change is merged and sent again.
                    if (!saved(update.command, false) || update.code != "conflict") failure = update.reason
                }
            }
        }
        if (tree) {
            val before = rows.mapTo(HashSet()) { it.node.id }
            allRows = rows(client.treeJson())
            rows = live(allRows)
            // Removed nodes close, and so does what has just been archived.
            val all = allRows.mapTo(HashSet()) { it.node.id }
            val shown = rows.mapTo(HashSet()) { it.node.id }
            stack.filter { it !in all || (it in before && it !in shown) }.forEach(::close)
            if (arrived) remember(notice(seenHere, allRows, stack.lastOrNull()))
        }
        if (inbox) asks = asks(client.asksJson())
        reload.forEach(::load)
        screens.forEach(::show)
        writings.keys.toList().forEach(::catchUp)
        look()
    }

    /** What is on screen has been seen. */
    private fun look() {
        if (watched) stack.lastOrNull()?.let(::node)?.let(::seen)
    }

    fun seen(node: Node) {
        if (!node.unread || (told[node.id] ?: 0) >= node.turnsEnded) return
        told[node.id] = node.turnsEnded
        send(Commands.markSeen(node.id, node.turnsEnded))
    }

    fun unread(node: Node) =
        node.unread && (told[node.id] ?: 0) < node.turnsEnded || node.id in seenHere?.fresh.orEmpty()

    /** The finished agents nobody has looked at. */
    fun finished(): List<Node> =
        finished(rows, asks.mapTo(HashSet()) { it.agent }, later).filter(::unread)

    fun catchUp(open: Boolean) {
        later.clear()
        catching = open
    }

    fun later(node: Node) {
        later.remove(node.id)
        later.add(node.id)
    }

    /** Asks first when something in it is running. */
    fun archive(node: Node) {
        if (runsSomething(allRows, node.id)) over = Over.Archive(node.id) else archiveNow(node)
    }

    fun archiveNow(node: Node) {
        subtree(allRows, node.id).forEach(::close)
        // Gone from the list at once, but it stays unread in case of an undo.
        told[node.id] = node.turnsEnded
        archived = node
        send(Commands.setArchived(node.id, true))
    }

    fun restore(node: Node) {
        told.remove(node.id)
        archived = null
        send(Commands.setArchived(node.id, false))
    }

    fun delete(node: Node) {
        for (id in subtree(allRows, node.id)) {
            // What is not saved goes with it.
            writings.remove(id)
            close(id)
            type(id, TextFieldValue())
            attached.remove(id)
        }
        if (archived?.id == node.id) archived = null
        send(Commands.remove(node.id))
    }

    /** One step up or down among its siblings. */
    fun move(node: Node, up: Boolean) {
        val to = moveIndex(allRows, node.id, up, showArchived) ?: return
        send(Commands.move(node.id, node.parent, to))
    }

    fun moveUnder(node: Node, parent: String?) {
        parent?.let(::unfold)
        send(Commands.move(node.id, parent, null))
    }

    fun unfold(id: String) {
        if (id in collapsed) toggle(id)
    }

    fun forgetArchived(node: Node) {
        if (archived == node) archived = null
    }

    /** Loads these without opening them, and lets go of the ones before. */
    fun peek(nodes: List<String>) {
        val before = peeked
        peeked = nodes
        for (id in nodes) if (id !in details) subscribe(id)
        for (id in before) if (id !in nodes && id !in stack) unsubscribe(id)
    }

    private fun subscribe(id: String) {
        details[id] = Detail()
        client?.subscribe(id)
        load(id)
    }

    private fun unsubscribe(id: String) {
        if (details.remove(id) != null) client?.unsubscribe(id)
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

    fun node(id: String) = allRows.firstOrNull { it.node.id == id }?.node

    fun tint(id: String) = allRows.firstOrNull { it.node.id == id }?.tint ?: "slate"

    /** An open node is brought forward, never opened twice. */
    fun open(id: String) {
        if (!stack.remove(id) && id !in details) subscribe(id)
        stack.add(id)
        seenHere?.let { remember(it.copy(fresh = it.fresh - id)) }
        look()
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
            if (id !in peeked) unsubscribe(id)
            look()
        }
    }

    fun page(node: String) {
        client?.page(node)
    }

    /** Asks at once whether the connection still works, and what is new. */
    fun resume() {
        watched = true
        client?.retryNow()
        look()
    }

    fun pause() {
        watched = false
    }

    /** Reads images to go with the message [field]; [then] once they are read. */
    fun attach(field: String, uris: List<Uri>, then: () -> Unit = {}) {
        if (uris.isEmpty()) return
        val resolver = getApplication<Application>().contentResolver
        reading[field] = (reading[field] ?: 0) + 1
        viewModelScope.launch {
            var wrong: String? = null
            val read = withContext(Dispatchers.IO) {
                uris.mapNotNull {
                    try {
                        readImage(resolver, it)
                    } catch (e: Exception) {
                        wrong = e.message ?: "Could not read the image"
                        null
                    }
                }
            }
            then()
            reading[field] = (reading[field] ?: 1) - 1
            if (read.isNotEmpty()) attached[field] = attached[field].orEmpty() + read
            if (wrong != null) failure = wrong
        }
    }

    fun detach(field: String, name: String) {
        attached[field] = attached[field].orEmpty().filter { it.name != name }
    }

    /** Uploads the images of a field and gives [text] with a link for each. */
    fun upload(field: String, text: String): String {
        val waiting = attached.remove(field).orEmpty()
        for (pending in waiting) {
            send(Commands.attach(pending.name, Base64.encodeToString(pending.bytes, Base64.NO_WRAP)))
            // Shown from here rather than fetched back.
            arrived(pending.name, pending.bytes)
        }
        return messageWithImages(text, waiting.map { it.name })
    }

    fun prompt(node: String, text: String) = send(Commands.prompt(node, upload(node, text)))

    /** Asks for an image a message links to, unless it is here or on its way. */
    fun want(name: String) {
        if (name !in pictures && client?.attachment(name) == true) pictures[name] = Sent.Asked
    }

    private fun arrived(name: String, data: ByteArray?) {
        pictures[name] = Sent.Asked
        viewModelScope.launch {
            val image = withContext(Dispatchers.Default) {
                data?.let { runCatching { decode(it, 1600).asImageBitmap() }.getOrNull() }
            }
            pictures[name] = image?.let { Sent.Here(it) } ?: Sent.Gone
            arrivals++
            if (image != null) {
                kept.remove(name)
                kept.addLast(name)
            }
            // The oldest are let go of, to be fetched again if looked at.
            fun size(of: String) = (pictures[of] as? Sent.Here)?.image?.let { it.width * it.height * 4L } ?: 0L
            var held = kept.sumOf(::size)
            while (held > 96L shl 20 && kept.size > 1) {
                val oldest = kept.removeFirst()
                held -= size(oldest)
                pictures.remove(oldest)
            }
        }
    }

    /** Takes what another app shared, to ask which agent it is for. */
    fun share(text: String, images: List<Uri>) {
        attached.remove(Shared)
        shared = text
        over = null
        attach(Shared, images)
    }

    fun dropShared() {
        attached.remove(Shared)
        shared = null
    }

    /** Puts what was shared under [agent]'s message and opens it; null starts a new agent. */
    fun sendShared(agent: String?) {
        if ((reading[Shared] ?: 0) > 0) return
        val text = shared ?: return
        val images = attached.remove(Shared).orEmpty()
        shared = null
        shell = null
        catching = false
        if (agent == null) {
            attached[NewAgent] = images
            starting = Starting(null, text)
        } else {
            starting = null
            attached[agent] = attached[agent].orEmpty() + images
            if (text.isNotBlank()) {
                val before = typed(agent).text
                val all = if (before.isBlank()) text else "$before\n$text"
                type(agent, TextFieldValue(all, TextRange(all.length)))
            }
            open(agent)
        }
    }

    /** Commands sent while disconnected go out on reconnecting. */
    fun send(command: String, then: (() -> Unit)? = null, created: ((String) -> Unit)? = null) {
        val client = client ?: return
        try {
            val id = client.send(command)
            if (created != null) opening[id] = created
            if (then != null) accepted[id] = then
        } catch (e: LimException) {
            failure = e.message
        }
    }

    fun toggle(id: String) {
        collapsed = if (id in collapsed) collapsed - id else collapsed + id
        prefs.edit().putStringSet("collapsed", collapsed).apply()
    }

    override fun onCleared() {
        getApplication<Application>().getSystemService(ConnectivityManager::class.java).unregisterNetworkCallback(network)
        client?.destroy()
        client = null
    }
}
