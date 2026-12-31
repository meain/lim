# Lim: architecture and build plan

Lim is an agent development environment: a server that owns all state and runs coding agents, with a desktop app and a phone app as thin clients.

Naming: "Lim" wherever a person reads it (window title, app name, notifications, menu bar, docs). `lim` for crates, binaries, config and paths.

## Product

- A typed-node tree: note, agent (leaf), file, artifact, widget, terminal. Nests freely.
- A "needs you" inbox pinned above the tree.
- A horizontal strip of columns. A column opens right of the focused one (from the tree, right of the one last focused); an open node is focused, never duplicated; no limit; only `q` closes; `<` `>` and header drag reorder.
- Columns: agent chat, markdown note with comment threads in the margin, change review with comments on lines, rendered HTML page with threads beside it, terminal.
- Review has three tabs: behaviour (before/after examples, unchanged, not sure), changes (one scroll of everything since the last accept, riskiest first when a review is written), turns (per-turn diffs).
- Leader key with which-key hints; everything keyboard driven.
- Customisation: config, keys, themes, fonts. No plugins.
- Desktop notifications, menu bar status, status line, agent widgets, pinned dashboard, quick notes, scheduled agents, agents starting agents, cost and context meters.
- Phone: browse the tree, read, reply, approve, start agents.
- Agents can read the tree over MCP and add nodes under their own.
- Claude Code and OpenCode first; the core stays harness-neutral.
- macOS and Linux. Not wanted: phone push, finish digest, global quick prompt.

## Workspace

| Crate | Holds |
|---|---|
| `lim-proto` | ids, nodes, events, commands, snapshots; no IO |
| `lim-core` | pure `apply(event)` reducer shared by server and clients |
| `lim-server` | storage, socket, scheduler, turn snapshots, MCP |
| `lim-harness` | `Harness` driver trait, ACP driver, per-harness profiles, scripted fake agent |
| `lim-client` | connection, replica, reconnect |
| `lim-ffi` | UniFFI wrapper over `lim-client` for Android; parses markdown, colours code and draws diagrams for it |
| `lim-desktop` | GPUI app |
| `lim-cli` | command line client |
| `android/` | Kotlin + Compose app |

## Choices that are hard to reverse

- **Transport:** WebSocket with JSON text frames for every client, localhost included. `hello` carries protocol version (3; client and server must match), token and last seen sequence. Loopback by default; LAN or a VPN is opt-in with `--listen`, and plain `ws` there exposes the token.
- **From other networks:** the same WebSocket over one iroh (QUIC) stream, through n0's public relays when there is no direct path (`remote.rs` in server and client; a `remote` feature of `lim-client`). A device is paired by its public key, with a one-use secret from `lim-server pair`; the token does not work there. Devices and the pending pairing are files in the data folder, so the CLI works on a running server, and the endpoint is up only while one of them exists. An unknown connection may send 64 KiB and there are at most 16 of them. iroh shows a stranger who knows the server's key its addresses before we can refuse them.
- **State:** the server is the only writer. Clients send commands with a UUID (idempotent); the server validates, appends events with a global sequence, broadcasts. No CRDT. Note edits carry a base revision; conflicts get a three-way merge.
- **Replica:** snapshot plus events after sequence N. Tree, statuses and inbox are always synced; transcripts, files and diffs are subscribed per open node and paged. Only drafts and view state are local. Stream chunks are coalesced (about 30 ms); completed messages are persisted, not tokens.
- **Storage:** SQLite in WAL mode: an `events` table plus projection tables updated in the same transaction; blobs by content hash. Event payloads are versioned. Raw ACP frames go to a capped debug log.
- **Command line:** `lim-cli` is one more client of the socket, with no protocol of its own. `lim` is the app, hence the name. `lim-server` sets `LIM_AGENT` for itself so that agents inherit it and `lim-cli` refuses them what only the user should do: answering, deciding on a review, and writing or sending comments; terminals drop it.
- **Process life:** the server is its own process, started by the desktop if absent, so agents survive closing the window. After a crash, running agents are marked interrupted and can be resumed.
- **Outside the event log:** snapshot, node detail and transcript pages load the replica directly; stream chunks are unsequenced events (`Envelope.seq` is none).
- **Server binary:** `lim-server` ships in the `lim-server` crate; `lim-server mcp` is the MCP shim. The desktop starts it if nothing is listening.
- **Mac app:** `scripts/bundle` puts `lim` and `lim-server` side by side in `Lim.app/Contents/MacOS`, ad-hoc signed, Apple Silicon only. Harnesses are not bundled. Only a packaged build has a build id (`LIM_BUILD`), which the server writes to the data folder; an app that finds a different one asks before stopping that server. The app, not the server, reads the login shell's environment, and only when it starts a server.
- **Snoozed:** part of a row's mark, so it is shared by all devices. Clients leave the row and all under it out of the tree; the server takes it off when its time comes. Nothing is stopped, and asks still show.
- **Done:** part of a row's mark; it fades the row and all under it and changes nothing else.
- **Archived:** archiving hides a node and stops what is inside; the desktop can show archived rows, greyed, where they were. What is unseen has a dot; see Read marks.
- **What an agent is doing:** `AgentInfo.step` is the title of the call it is on, sent as an event (`AgentStepped`) only when it changes. `AgentInfo.history` is its last hour of working, waiting and failing; the reducer builds it from status changes, so there is no event for it.
- **Project colours:** a top-level row's mark, else the next of five in turn by age (`project.rs` on the desktop). It is not stored: an older row that is deleted can shift the ones after it. `App::colors(node)` gives a palette with it as `accent`.
- **Marks:** a node may carry a colour, an emoji or both (`Node.mark`), set from a row's menu, `Space k`, or by agents with `edit_node` (their own row too). The emoji takes the place of the kind icon. Blue and amber are not offered.
- **Pages:** an artifact with mime `text/html`, or a `.html` file node; no node kind of its own. Agents publish with `add_artifact` and replace with `update_artifact` (a `NoteRevised`; the node's blob hash is not updated, and nothing reads it). The desktop draws one in a native web view (`wry`, macOS only; elsewhere it opens in the browser) and the phone in a `WebView`. Script runs; https is allowed, while http, sockets, frames, forms and navigation are refused. The native view covers anything GPUI draws, so it is hidden while a menu or overlay is open or its column is partly off screen.
- **Terminals:** the server owns the PTY (`portable-pty`) and emulates it (`alacritty_terminal`); clients get styled rows and send key bytes, so none needs an emulator. Screens are outside the event log: only status changes are events. Changed rows go out at most every 30 ms, and a client that falls behind gets a whole screen later. The last screen is saved to `terminals/<id>.json` when the process ends or the server stops. The one typed into sets the size; the phone never does.
- **Columns** are identified by (node, view), so an agent's chat and its review can both be open. A subagent's transcript or a command's output is a third view (`View::Job`), read only and not restored after a restart.
- **Jobs:** subagents and background commands are not nodes. They are kept on the agent (`AgentInfo.jobs`, the newest 50 finished), change with `JobChanged` and are stopped with `StopJob`. A subagent's items carry its id (`Item.job`), so they are paged with the agent's but never shown in its chat.
- **Claude Code subagents:** Lim declares the ACP `subagents` capability, which gives each one a child session. The prompt is then answered while they still run, so the turn is held until they end and the agent has followed up.
- **Claude Code background commands:** the adapter offers no way to stop one without giving up subagent cancel, so Lim kills the processes holding its output file open (`lsof`, `/proc` on Linux).
- **OpenCode subagents:** Lim opts in to `opencode/child-session-updates`, without which their text lands in the agent's own. They are stopped with `session/close`, since a cancel does nothing. A background one does not hold the turn, and what the agent says about it afterwards is not sent.
- **OpenCode background commands:** ACP reports no exit and offers no stop, so Lim follows the process: a `sh -c` of the command, or what it became, under the agent and leading its own group. One that cannot be matched is not shown as a job; how one ended is unknown, so it shows as done. They are stopped with the session.
- **Harnesses:** ACP over stdio (`agent-client-protocol` crate) to `claude-agent-acp` and `opencode acp`. Capabilities are data; the UI never checks harness names. Adapter versions are pinned in the flake.
- **Agent names:** an unnamed agent is first called after its prompt, then takes the title the harness reports: Claude Code pushes it (`session_info_update`), OpenCode is asked with `session/list` after each turn. The server keeps the name it gave (`agents.auto_title`) and replaces it only while the node still has it, so a chosen name stays.
- **MCP:** a small stdio shim, `lim mcp`, with a per-agent token. An agent adds nodes under its own or in a note above it, and may change the text and title of any note; an edit still names the revision it was made from. Marks, and the titles of other nodes, stay under its own (marks also on notes above). `read_node` returns a node's open threads, drafts among them.
- **Comment threads:** an agent starts one with `add_comment` and resolves any with `resolve_comment`. It replies only through `reply_comment`, and only to threads it started or has been sent: prompts carry the comment's id. Nothing is read out of its chat messages. A thread keeps its agent (`Comment.to`) and how far it has got (`delivery`: draft, queued, delivered); the state shown is worked out from these, who spoke last and whether it is resolved. A queued thread is delivered when the turn that carries it starts, and is a draft again if that turn is dropped. `SendComments` puts several threads in one prompt, and an agent that has not had a thread is told all of it. `Replica::default_recipient` picks who a new comment is offered to; nothing is stored for it. `Node.author` records the agent that created a node.
- **Artifacts:** an agent updates one under its own node, or one whose thread the user has sent it (a thread it started counts once the user replies). A markdown artifact is drawn as a note, read only.
- **Desktop redraws:** the tree and each column are cached views (`ui/pane.rs`). `cx.notify()` in `App` redraws them all, so new code is right by default. Frequent updates (streamed text, terminal screens, usage, cursor keys, scrolling) name the panes they changed instead. What a pane shows that such an update changes must be redrawn by it: `kept_panes_show_what_a_full_redraw_would` compares pixels.
- **Per-turn diffs:** snapshot the working directory at turn start and end into a Lim-owned bare git dir (its own `GIT_DIR` and index, respecting ignores), never touching the user's repo or jj state. ACP diff content is only a hint, since it misses shell edits. Agents sharing a directory are labelled as such.
- **Behaviour review:** generated when first opened. A separate one-shot session gets the diff, the note it hangs under and test output and submits through an MCP `submit_review` tool with a strict schema. "Tested" is accepted only when it cites a recorded command result, otherwise "inferred". Cached by diff hash; on failure show the plain diff.
- **Slash commands:** a session reports its `/` commands and the server keeps the last list per harness and folder, so a new agent's first message can be completed too. A client asks for a pair (`SlashCommands` frame), is answered, and is told of changes; they are not in the log or the snapshot. A command is sent as plain text. Claude Code runs it; OpenCode 2.2.5 runs it but ends the turn at once and never sends the answer, which the transcript then says. OpenCode lists no skills and no arguments.
- **Attachments:** a client uploads each image under a name it picks (`Attach`), and the message holds a link to it, so events stay small. The server keeps the files in `attachments/` in its data folder, and at the start of the turn gives the agent each path, with the image itself where the harness takes images.
- **Schedules:** a schedule carries its newest 50 runs, written only by the server, so a client saving a schedule cannot lose them. A run's outcome comes from the `finish_run` MCP tool, offered only to an agent while its run is going. The run ends with the turn, and only then is one with nothing to read archived, since archiving stops the agent; it stays if a message is waiting or an agent under it is at work. No report means "unknown". An agent can ask to be archived with `archive_self`, which also waits for the turn to end. A run that cannot start is added to the tree as a failed agent. A missed run happens once, unless the schedule's `catch_up` is off. Archiving, removing or a server restart closes the run. The last finding goes at the top of each prompt.
- **Defaults for new agents:** `Defaults` rides in `StartOptions`, saved by `SetDefaults`. The server fills what a `StartAgent` leaves unsaid; an empty model, mode or effort asks for the agent's own. Effort is ACP's `thought_level` config option, set after the model.
- **Read marks:** the server keeps how many ended turns of an agent the user has seen (`AgentInfo.seen_turns`), set by `MarkSeen`; the larger value wins. No value means all, so agents from before it count as read. A client says so for what is on screen while someone can see it: the desktop when its window is active, the phone when the app is in front. A failed start counts as an ended turn. Marks on other new nodes stay with each desktop.
- **Checking a connection:** a client pings every 15 seconds and gives up after 45 without an answer. When the phone app comes forward it asks at once and gives up after 4.
- **Drafts:** a fence with the language `draft`, so any client can show it and nothing new crosses the wire. The MCP instructions teach it; both harnesses pass those on. Only `https` and `msteams` links open. The reader's edits are view state, keyed by the text the agent wrote. HTML for the clipboard is made in `lim-core`, with a blank paragraph between blocks because Teams drops their margins.
- **Changes under review:** at the end of each turn the server records the diff from the last accept to the new snapshot (`ChangesChanged`), so reading it needs no model. Accept and send back name the snapshot the reader saw and fail if it moved on. Each file has a hash of its change; a viewed mark is stored on the server and lapses when the hash changes. Unchanged lines are read on demand (`File` frame), only for paths in the changes.
- **Notes as units:** `lim_core::units` splits a note into headings, paragraphs, single list items, quotes, tables and code. Cursor, comments, ticking and the row menu work per unit on every client. Units and the whitespace between them give back every byte, so replacing one leaves the rest as written.
- **Writing in notes:** one unit at a time is a text field in place of its rendered text, showing its source. `lim_core::draft::Draft` holds the note being written in: what the keys do to it, one undo stack, and saving. It has no UI in it. While an input method is composing, others' changes wait.
- **Saving notes:** on its own, a second after the last change and every 5 seconds while typing, one save at a time, since each stores the whole note. What agents change meanwhile is merged line by line into the draft (`lim_core::merge`) and is not undone by undo. Where both changed a line the user's stays, and is saved; the agent's is shown under it to take or leave.
- **Note comments:** placed by their quoted text, a unit or a phrase within one; the stored offset only chooses between equal quotes, and ticking a box does not count as a change. One whose text is gone is listed under the note. What is drawn of a unit is not quite its source, so `margin::Drawn` maps between the two for selections and highlights.
- **Page comments:** `Anchor::Page` is the quoted words with a little text on each side, as the page shows them; a source offset would mean nothing, and the server refuses one. `ui/page.js`, run in every page, reports the selection and highlights quotes. The threads are a rail beside the web view, which covers anything drawn over it. A page can misreport its selection, so the box shows the quote before it is sent. macOS only.
- **Terminal selection:** sent with a note as an ordinary prompt, quoted in a fence; nothing is stored and the server has no part in it.
- **Line comments:** anchored to path, side, line range and the quoted text; one whose text is gone is listed as outdated. A comment waits for the verdict. Asking now prompts the agent at once (queued if busy), tells it to answer without editing (an instruction, not enforced), and keeps the change up for review.
- **No review inbox:** a finished turn does not ask to be reviewed. A review is opened from the agent's menu or with `Space r`.

## Stages

Each ends in a usable app.

0. Workspace split, protocol types, reducer, fake agent; desktop runs on a fixture replica.
1. Server, storage, client: real tree, notes, quick notes, persistence.
2. Claude Code, then OpenCode: chat, permissions, questions, inbox, resume, meters.
3. Note editor, margin comments, turn snapshots, the three review tabs.
4. MCP, agent-to-agent, widgets, dashboard, schedules.
5. Notifications, menu bar, status line, themes and keys, Linux.
6. Pairing and Android.

## Verification

- Reducer property test: snapshot plus tail equals full replay.
- Server tests against the fake agent: permission races between two clients, disconnect, crash mid-turn, duplicate commands.
- Desktop: keyboard tests plus screenshots through the `driver` feature.
- Real harnesses (opt-in, tiny prompts, throwaway repo): prompt, permission, question, edit, cancel, resume, MCP node add. Recorded frames become replay fixtures.
- Linux: at least a Nix build and headless tests.

## Risks

- Adapter drift.
- Menu bar support: GPUI has none; Linux needs StatusNotifierItem, missing on stock GNOME.
- Android SDK and NDK through Nix.
- Snapshot cost on large repositories.

## Deferred

ACP v2 (preview), iOS, permission buttons in Linux notifications.
