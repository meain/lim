package dev.lim.app

// Shared pieces, pairing and home.

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay

val Code = TextStyle(fontFamily = FontFamily.Monospace, fontSize = 12.5.sp, lineHeight = 20.sp)

@Composable
fun Dim(text: String, modifier: Modifier = Modifier) =
    Text(text, modifier, color = LocalPalette.current.ink3, style = MaterialTheme.typography.bodySmall)

@Composable
fun Markup(text: String, modifier: Modifier = Modifier, style: TextStyle = MaterialTheme.typography.bodyLarge) {
    val raised = LocalPalette.current.raised
    Text(
        buildAnnotatedString {
            for (span in spans(text)) {
                val look = when (span.style) {
                    Style.Plain -> SpanStyle()
                    Style.Bold -> SpanStyle(fontWeight = FontWeight.SemiBold)
                    Style.Italic -> SpanStyle(fontStyle = FontStyle.Italic)
                    Style.Code -> SpanStyle(fontFamily = FontFamily.Monospace, background = raised)
                }
                withStyle(look) { append(span.text) }
            }
        },
        modifier,
        style = style,
    )
}

@Composable
fun BlockView(block: Block, modifier: Modifier = Modifier) {
    val p = LocalPalette.current
    val type = MaterialTheme.typography
    when (block.kind) {
        BlockKind.Code -> if (block.isLetter) LetterView(block, modifier) else Text(
            block.text,
            modifier.fillMaxWidth().background(p.raised).padding(8.dp),
            style = Code,
        )
        BlockKind.Heading -> Markup(
            block.text, modifier.padding(top = 6.dp),
            if (block.level == 1) type.titleLarge else type.titleMedium,
        )
        BlockKind.Bullet -> Markup(block.text, modifier.padding(start = (block.level * 16).dp))
        BlockKind.Paragraph -> Markup(block.text, modifier)
    }
}

@Composable
fun Markdown(text: String, modifier: Modifier = Modifier) {
    val parsed = remember(text) { blocks(text) }
    SelectionContainer(modifier) {
        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) { parsed.forEach { BlockView(it) } }
    }
}

/** A line that folds something away. */
@Composable
fun Fold(title: String, start: Boolean = false, bad: String? = null, content: @Composable ColumnScope.() -> Unit) {
    var open by rememberSaveable(title) { mutableStateOf(start) }
    Column(Modifier.fillMaxWidth()) {
        Row(Modifier.fillMaxWidth().clickable { open = !open }.padding(vertical = 6.dp)) {
            Dim((if (open) "▾  " else "▸  ") + title, Modifier.weight(1f, fill = false))
            if (bad != null) Text("  " + bad, color = LocalPalette.current.bad, style = MaterialTheme.typography.bodySmall)
        }
        if (open) content()
    }
}

/** The harness and folder whose `/` commands a message box offers. */
data class Slash(val harness: String, val cwd: String)

/** The commands that match what is typed, to go above the field. */
@Composable
fun SlashList(store: Store, slash: Slash, field: TextFieldValue, fill: (TextFieldValue) -> Unit) {
    val p = LocalPalette.current
    val caret = field.selection.end
    // Asked for before the first `/`, so that the list is there by then.
    val found = remember(slash, field.text, caret, store.slash, store.connected) {
        store.slashMatches(slash.harness, slash.cwd, field.text, caret)
    }
    // One typed in full has nothing left to fill in.
    if (found.isEmpty() || found.singleOrNull()?.let { "/" + it.name == field.text } == true) {
        remember(slash, field.text, store.slash) { store.slashHint(slash.harness, slash.cwd, field.text) }
            ?.let { Dim("Takes: $it", Modifier.padding(horizontal = 12.dp, vertical = 4.dp)) }
        return
    }
    LazyColumn(Modifier.fillMaxWidth().heightIn(max = 220.dp).background(p.raised)) {
        items(found, key = { it.name }) {
            Column(
                Modifier.fillMaxWidth().heightIn(min = 44.dp)
                    .clickable { fill(TextFieldValue(it.filled, TextRange(it.name.length + 2))) }
                    .padding(horizontal = 12.dp, vertical = 5.dp),
                verticalArrangement = Arrangement.Center,
            ) {
                Text("/" + it.name, maxLines = 1, overflow = TextOverflow.Ellipsis)
                if (it.description.isNotBlank()) {
                    Text(
                        it.description.lineSequence().first(), maxLines = 1, overflow = TextOverflow.Ellipsis,
                        color = p.ink2, style = MaterialTheme.typography.bodySmall,
                    )
                }
            }
        }
    }
}

/** The message to an agent: a [Composer] that completes `/` commands. */
@Composable
fun MessageBox(store: Store, slash: Slash, modifier: Modifier = Modifier, send: (String) -> Unit) {
    var field by rememberSaveable(stateSaver = TextFieldValue.Saver) { mutableStateOf(TextFieldValue()) }
    Column(modifier) {
        SlashList(store, slash, field) { field = it }
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.Bottom) {
            OutlinedTextField(
                field, { field = it }, Modifier.weight(1f),
                placeholder = { Text("Message, or / for commands") }, maxLines = 6,
                textStyle = MaterialTheme.typography.bodyLarge,
            )
            TextButton(
                onClick = { send(field.text.trim()); field = TextFieldValue() },
                enabled = field.text.isNotBlank(),
            ) { Text("Send") }
        }
    }
}

/** A field and a send button. The text is kept until it has been sent. */
@Composable
fun Composer(hint: String, label: String = "Send", modifier: Modifier = Modifier, send: (String) -> Unit) {
    var text by rememberSaveable { mutableStateOf("") }
    Row(modifier.fillMaxWidth(), verticalAlignment = Alignment.Bottom) {
        OutlinedTextField(
            text, { text = it }, Modifier.weight(1f),
            placeholder = { Text(hint) }, maxLines = 6,
            textStyle = MaterialTheme.typography.bodyLarge,
        )
        TextButton(
            onClick = { send(text.trim()); text = "" },
            enabled = text.isNotBlank(),
        ) { Text(label) }
    }
}

@Composable
fun TopBar(title: String, back: (() -> Unit)?, trailing: @Composable () -> Unit = {}) {
    val p = LocalPalette.current
    Row(
        Modifier.fillMaxWidth().background(p.chrome).padding(start = 4.dp, end = 4.dp).height(48.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (back != null) TextButton(back) { Text("‹", fontSize = 20.sp) } else Spacer(Modifier.width(12.dp))
        Text(title, Modifier.weight(1f), style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
        trailing()
    }
    HorizontalDivider(color = p.edge)
}

@Composable
fun App(store: Store, modifier: Modifier) {
    Column(modifier.fillMaxSize()) {
        Column(Modifier.weight(1f)) {
            val open = store.stack.lastOrNull()
            when {
                store.pairing == null -> Pair(store)
                open == null -> if (store.catching) CatchUp(store) else Home(store)
                else -> {
                    BackHandler { store.close(open) }
                    NodeScreen(store, open)
                }
            }
        }
        UndoBar(store)
    }
    store.failure?.let {
        AlertDialog(
            onDismissRequest = { store.failure = null },
            confirmButton = { TextButton({ store.failure = null }) { Text("OK") } },
            text = { Text(it) },
        )
    }
}

@Composable
private fun Pair(store: Store) {
    var pasted by rememberSaveable { mutableStateOf("") }
    var url by rememberSaveable { mutableStateOf("") }
    // Not saved: the token stays out of the instance state.
    var token by remember { mutableStateOf("") }
    val typed = parsePairing("$url token=$token")
    val pairing = parsePairing(pasted) ?: typed.takeIf { url.startsWith("ws://") && token.isNotBlank() }
    TopBar("Lim", null)
    Column(Modifier.verticalScroll(rememberScrollState()).padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Text("Pair with your computer", style = MaterialTheme.typography.titleLarge)
        Text("Run lim-server pair there, then paste what it prints.")
        OutlinedTextField(pasted, { pasted = it }, Modifier.fillMaxWidth(), label = { Text("Pasted output") }, minLines = 2, maxLines = 5)
        Dim("or type them")
        OutlinedTextField(url, { url = it.trim() }, Modifier.fillMaxWidth(), label = { Text("ws://host:7340") }, singleLine = true)
        OutlinedTextField(
            token, { token = it.trim() }, Modifier.fillMaxWidth(), label = { Text("Token") },
            singleLine = true, visualTransformation = PasswordVisualTransformation(),
        )
        pairing?.let { Dim("Will connect to ${it.url}") }
        store.refusal?.let { Text(it, color = LocalPalette.current.bad) }
        Button({ store.pair(pairing!!) }, enabled = pairing != null, modifier = Modifier.fillMaxWidth()) { Text("Pair") }
        Dim(
            "Only plain ws:// works: nothing here encrypts, so anyone on the network can read the token. " +
                "Use Tailscale, which encrypts for you, or a LAN you trust.",
        )
    }
}

/** Monochrome, one per node type. */
fun icon(type: String) = when (type) {
    "note" -> "≡"
    "agent" -> "◆"
    "file" -> "▤"
    "artifact" -> "◫"
    "widget" -> "▦"
    "terminal" -> ">_"
    else -> "·"
}

/** State by shape: filled needs you or, in the other colour, is done and unread, ring running, cross failed, dash interrupted. */
@Composable
fun StatusDot(status: String?, needed: Boolean, unread: Boolean = false) {
    val p = LocalPalette.current
    Box(Modifier.size(14.dp), contentAlignment = Alignment.Center) {
        when {
            needed || status == "waiting" -> Box(Modifier.size(8.dp).clip(CircleShape).background(p.need))
            status == "running" || status == "starting" -> Box(Modifier.size(8.dp).border(1.5.dp, p.ink2, CircleShape))
            status == "failed" -> Text("×", color = p.bad)
            unread -> Box(Modifier.size(8.dp).clip(CircleShape).background(p.here))
            status == "interrupted" -> Box(Modifier.width(8.dp).height(2.dp).background(p.ink3))
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun AskCard(store: Store, ask: Ask, header: Boolean) {
    val p = LocalPalette.current
    Column(
        Modifier.fillMaxWidth().background(p.needBg).padding(horizontal = 12.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        if (header) {
            Text(
                store.node(ask.agent)?.title ?: "Agent",
                Modifier.fillMaxWidth().clickable { store.open(ask.agent) },
                color = p.need, style = MaterialTheme.typography.labelLarge,
            )
        }
        Markup(ask.title)
        ask.detail?.let { Text(it, style = Code, color = p.ink2) }
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                for (option in ask.options) {
                    val press = { store.send(Commands.choose(ask.id, option.id)) }
                    if (option.kind == "allow_once") {
                        Button(press, contentPadding = PaddingValues(horizontal = 12.dp)) { Text(option.label) }
                    } else {
                        OutlinedButton(press, contentPadding = PaddingValues(horizontal = 12.dp)) { Text(option.label) }
                    }
                }
        }
        if (ask.freeText) Composer("Answer") { store.send(Commands.reply(ask.id, it)) }
    }
    HorizontalDivider(color = p.edge)
}

@Composable
private fun Home(store: Store) {
    var noting by rememberSaveable { mutableStateOf(false) }
    var opening by rememberSaveable { mutableStateOf(false) }
    var menu by remember { mutableStateOf(false) }
    var setting by rememberSaveable { mutableStateOf(false) }
    val p = LocalPalette.current
    store.starting?.let { asked ->
        BackHandler { store.starting = null }
        StartAgent(store, asked) { store.starting = null }
        return
    }
    if (setting) {
        BackHandler { setting = false }
        Settings(store) { setting = false }
        return
    }
    if (noting) {
        BackHandler { noting = false }
        QuickNote(store) { noting = false }
        return
    }
    if (opening) {
        BackHandler { opening = false }
        NewTerminal(store) { opening = false }
        return
    }
    TopBar("Lim", null) {
        if (!store.connected) Dim("Connecting…")
        TextButton({ noting = true }) { Text("+ Note") }
        TextButton({ store.starting = Starting(null, "") }) { Text("+ Agent") }
        Box {
            TextButton({ menu = true }) { Text("⋮") }
            DropdownMenu(menu, { menu = false }) {
                DropdownMenuItem({ Text("New terminal") }, { menu = false; opening = true })
                DropdownMenuItem({ Text("Settings for new agents") }, { menu = false; setting = true })
                DropdownMenuItem({ Text("Forget this server") }, { menu = false; store.unpair() })
            }
        }
    }
    val needed = store.asks.mapTo(HashSet()) { it.agent }
    LazyColumn(Modifier.fillMaxSize()) {
        if (store.asks.isNotEmpty()) {
            item(key = "needs") {
                Text(
                    "Needs you · ${store.asks.size}",
                    Modifier.fillMaxWidth().background(p.needBg).padding(horizontal = 12.dp, vertical = 6.dp),
                    color = p.need, style = MaterialTheme.typography.labelLarge,
                )
            }
            items(store.asks, key = { "ask:" + it.id }) { AskCard(store, it, header = true) }
        }
        val finished = store.finished().size
        if (finished > 0) item(key = "finished") { FinishedRow(store, finished) }
        val parents = store.rows.mapNotNullTo(HashSet()) { it.node.parent }
        items(visible(store.rows, store.collapsed), key = { it.node.id }) { (depth, node) ->
            Row(
                Modifier.fillMaxWidth().clickable { store.open(node.id) }.heightIn(min = 40.dp)
                    .padding(start = (4 + depth * 16).dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Box(
                    Modifier.size(32.dp, 36.dp).clickable(enabled = node.id in parents) { store.toggle(node.id) },
                    contentAlignment = Alignment.Center,
                ) {
                    if (node.id in parents) Dim(if (node.id in store.collapsed) "▸" else "▾")
                }
                val mark = p.mark(node.markColor)
                Text(node.markEmoji ?: icon(node.type), Modifier.width(22.dp), color = mark ?: p.ink3)
                Text(
                    node.title, Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis,
                    color = mark ?: Color.Unspecified,
                    fontWeight = if (store.unread(node)) FontWeight.SemiBold else null,
                )
                if (node.type == "terminal") endedTag(node)?.let { Dim(it) }
                else StatusDot(node.status, node.id in needed, store.unread(node))
                RowMenu(store, node)
            }
        }
        if (store.rows.isEmpty()) item { Dim("Nothing here yet.", Modifier.padding(16.dp)) }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun StartAgent(store: Store, asked: Starting, close: () -> Unit) {
    // Read again when the tree or the connection changes.
    val options = remember(store.rows, store.connected) { store.startOptions() }
    var chosen by rememberSaveable { mutableStateOf("") }
    var model by rememberSaveable { mutableStateOf<String?>(null) }
    var mode by rememberSaveable { mutableStateOf<String?>(null) }
    var effort by rememberSaveable { mutableStateOf<String?>(null) }
    var cwd by rememberSaveable { mutableStateOf("") }
    var title by rememberSaveable { mutableStateOf("") }
    var prompt by rememberSaveable(stateSaver = TextFieldValue.Saver) { mutableStateOf(TextFieldValue(asked.text)) }
    var parent by rememberSaveable { mutableStateOf(asked.parent) }
    val harness = options.harnesses.firstOrNull { it.id == chosen } ?: options.harnesses.firstOrNull()
    // Null until picked: then the default shows, and empty is the agent's own.
    val own = options.defaults.of(harness?.id.orEmpty())
    val models = model ?: own.model.orEmpty()
    val modes = mode ?: own.mode ?: harness?.lastMode.orEmpty()
    val efforts = effort ?: own.effort.orEmpty()
    // Used when the field is left empty.
    val fallback = options.defaultCwd ?: options.directories.firstOrNull()
    TopBar("Start an agent", close)
    Column(Modifier.verticalScroll(rememberScrollState()).padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            options.harnesses.forEach {
                FilterChip(it.id == harness?.id, { chosen = it.id; model = null; mode = null; effort = null }, { Text(it.label) })
            }
        }
        harness?.unavailable?.let { Text(it, color = LocalPalette.current.bad) }
        for ((name, choices, picked, pick) in listOf(
            Choosing("Model", harness?.models.orEmpty(), models) { model = it },
            Choosing("Mode", harness?.modes.orEmpty(), modes) { mode = it },
            Choosing("Effort", harness?.efforts.orEmpty(), efforts) { effort = it },
        )) {
            if (choices.isNotEmpty()) {
                Fold(name + ": " + (choices.firstOrNull { it.id == picked }?.label ?: "agent's own")) {
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        choices.forEach { FilterChip(it.id == picked, { pick(if (it.id == picked) "" else it.id) }, { Text(it.label) }) }
                    }
                }
            }
        }
        OutlinedTextField(
            cwd, { cwd = it }, Modifier.fillMaxWidth(), singleLine = true,
            label = { Text("Working directory on the computer") },
            supportingText = { fallback?.let { if (cwd.isBlank()) Text("Empty: $it") } },
        )
        options.directories.take(5).forEach {
            Text(it, Modifier.fillMaxWidth().clickable { cwd = it }, style = Code, color = LocalPalette.current.ink2)
        }
        // An agent is a leaf.
        Under(store, parent, { it != "agent" && it != "terminal" }) { parent = it }
        OutlinedTextField(title, { title = it }, Modifier.fillMaxWidth(), label = { Text("Title (optional)") }, singleLine = true)
        // Asked for a folder at a time, not for each letter of its path.
        val typed = cwd.trim()
        val folder by produceState(typed, typed) { delay(500); value = typed }
        SlashList(store, Slash(harness?.id.orEmpty(), folder.ifEmpty { fallback.orEmpty() }), prompt) { prompt = it }
        OutlinedTextField(prompt, { prompt = it }, Modifier.fillMaxWidth(), label = { Text("Prompt") }, minLines = 4)
        Button(
            onClick = {
                // Left blank, the server names the agent.
                val name = title.trim()
                store.send(
                    Commands.startAgent(parent, name, harness?.id.orEmpty(), cwd.trim().ifEmpty { fallback.orEmpty() }, prompt.text.ifBlank { null }, models, modes, efforts),
                    store::open,
                )
                close()
            },
            enabled = store.connected && harness?.unavailable == null && (cwd.isNotBlank() || fallback != null),
            modifier = Modifier.fillMaxWidth(),
        ) { Text("Start") }
    }
}

/** Picks the node a new one goes under, among those whose type [holds] it. */
@Composable
private fun Under(store: Store, parent: String?, holds: (String) -> Boolean, pick: (String?) -> Unit) {
    var picking by remember { mutableStateOf(false) }
    Box {
        OutlinedButton({ picking = true }) { Text("Under: " + (parent?.let { store.node(it)?.title } ?: "top level")) }
        DropdownMenu(picking, { picking = false }) {
            DropdownMenuItem({ Text("top level") }, { pick(null); picking = false })
            for ((depth, node) in store.rows.filter { holds(it.node.type) }) {
                DropdownMenuItem({ Text("  ".repeat(depth) + node.title) }, { pick(node.id); picking = false })
            }
        }
    }
}

@Composable
private fun NewTerminal(store: Store, close: () -> Unit) {
    var command by rememberSaveable { mutableStateOf("") }
    var parent by rememberSaveable { mutableStateOf<String?>(null) }
    TopBar("New terminal", close)
    Column(Modifier.verticalScroll(rememberScrollState()).padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Under(store, parent, { it == "note" || it == "agent" }) { parent = it }
        OutlinedTextField(
            command, { command = it }, Modifier.fillMaxWidth(), singleLine = true, textStyle = Code,
            label = { Text("Command (optional)") },
            supportingText = { if (command.isBlank()) Text("Empty: a shell") },
        )
        Button(
            onClick = {
                store.send(Commands.newTerminal(parent, command.trim().ifEmpty { null }), store::open)
                close()
            },
            enabled = store.connected,
            modifier = Modifier.fillMaxWidth(),
        ) { Text("Create") }
    }
}

private data class Choosing(
    val name: String,
    val choices: List<Option>,
    val picked: String,
    val pick: (String) -> Unit,
)
