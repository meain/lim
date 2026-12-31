# Lim

An agent development environment: a server that owns your tree and runs coding agents, a desktop app, and an Android app.

<img src="https://github.com/user-attachments/assets/875a51ac-d15a-4ae6-9d8d-88b6c98fd20a" alt="The tree of notes and agents with two waiting questions above it, next to a note with a margin comment and an agent chat asking which fix to use" />

Review an agent's work by what changes in behaviour, or read the diff, grouped with the riskiest part first:

<p>
  <img src="https://github.com/user-attachments/assets/3c732a25-540c-4256-a3b1-151e926a05a7" width="49%" alt="A review listing before and after behaviour for three cases, what is unchanged, and what the reviewer is unsure about" />
  <img src="https://github.com/user-attachments/assets/2d726992-610e-40f9-b044-0dd586856de6" width="49%" alt="The same review as a diff, with each change under a heading that says why it matters" />
</p>

## Install on a Mac

For Apple Silicon and macOS 14 or later. Build the disk image with `make app` (it lands in `target/bundle/Lim.dmg`), or take it from a GitHub release (pushing a `v*` tag makes one), then drag Lim into Applications.

The app is not signed with an Apple Developer ID, so macOS blocks the first launch. Open it once, then choose "Open Anyway" under System Settings → Privacy & Security. macOS may ask for access to your folders again after an update.

Lim drives agents you install yourself:

- Claude Code: `npm install -g @agentclientprotocol/claude-agent-acp` (needs Node), then log in with `claude`.
- OpenCode: install `opencode`.
- Diffs need `git`: `xcode-select --install` if you have none.

The app reads your login shell's environment when it starts the server, so API keys, proxies and `PATH` set there apply. After installing a harness or changing the environment, run `pkill lim-server` and reopen Lim. After an update, Lim offers to restart the server left running by the old version.

To install from a checkout instead, `make link` builds the app, links it into `/Applications` and puts `lim`, `lim-server` and `lim-cli` in `~/.local/bin`. Later `make app` runs update what those start.

## Command line

`lim-cli` drives the same server as the app, and starts it if none is running. It comes inside the app; `make link` puts it in your `PATH`, and for a downloaded copy:

```sh
ln -s /Applications/Lim.app/Contents/MacOS/lim-cli ~/.local/bin/lim-cli
```

```sh
lim-cli tree                          # ids, kinds, agent status
lim-cli start "fix the flaky test"    # in the current directory; prints the id
lim-cli send <agent> "and add a test" --wait
git diff | lim-cli send reviewer -    # `-` reads stdin
lim-cli inbox                         # permissions and questions
lim-cli answer <ask> 1
lim-cli archive <node>                # `restore` brings it back
lim-cli schedules
lim-cli schedule "day-plan" --cron "0 8 * * 1-5" --skip-missed
lim-cli schedule "day-plan" --prompt - < prompt.md
lim-cli done <node>                   # also rename, move, mark, pin, edit
lim-cli send <agent> "see this" --image shot.png
lim-cli review <agent>                # then accept, or send-back with a note
```

A node is named by its id, the start of it, or its title. `--json` is there for scripts and agents, and `lim-cli --help` lists the rest. The exit status is 0 when done, 1 on failure and 2 when the agent is waiting for an answer.

`lim-cli answer`, `accept` and `send-back` refuse to run inside an agent, so that one does not approve its own requests or changes by accident. What cannot be undone asks for `--yes`. It is not a security boundary: an agent with a shell can unset the mark or read the token. For a server run from source, pass `--data-dir ~/.local/share/lim-dev --port 7341`.

## Run from source

The commands here expect the flake's dev shell (`direnv allow`, or `nix develop`).

```sh
./run.sh            # your real agents (Claude Code, OpenCode)
./run.sh --fake     # a scripted agent and demo tree, no model calls
```

The app starts `lim-server` if none is running. The server keeps running after you close the window, so agents carry on. After rebuilding, stop the old one to pick up changes (this stops its agents):

```sh
make stop
```

`run.sh` uses port 7341 and keeps its data in `~/.local/share/lim-dev`, so it runs beside an installed Lim without touching its tree. `--fake` shares both with your real agents from source. To keep the demo apart:

```sh
./run.sh --fake --data-dir /tmp/lim-demo --port 7399
```

## Keys

`Space` opens the menu, `Space Space` the command palette, `?` lists every key.

| Keys | Action |
|---|---|
| `j` `k` `h` `l` `Enter` | move around the tree, open |
| `/` in the tree, or click its header | find by title: the cursor jumps between matches and the rest dim. `Enter` `↓` next, `Shift-Enter` `↑` before, `Esc` closes |
| `H` `L` | column left, right |
| mouse wheel over a column header, or `Shift` and the wheel | move along the columns, one a notch |
| click `▸` `▾`, drag a row | fold; move above, below or into another row |
| drag the tree's right edge | widen or narrow it; a double click puts it back |
| right click, or `+` `⋯` on a tree row | menu for a row, the tree, an inbox entry, a column header, a paragraph or a diff line |
| `<` `>` `=` `q` | move, widen, close a column |
| `Space b` | the agent's subagents and background commands: `j` `k` move, `Enter` opens one read only, `x` stops it and what is under it, `h` `l` fold |
| blue dot or tick | on a row's icon. Dot: new. Tick on an agent: it finished a turn, and you have not opened it since, here or on the phone |
| `Space D` | delete a row and all under it, after asking |
| `Space k d` | mark done or not: the row and all under it stay in the tree, faded. Nothing is stopped |
| `Space A` / `u` / `Space Z` | archive (stops its agents, asking first if something is running) or restore; undo the last archive; show archived rows, greyed, where they were |
| `n` `N` | next, previous that needs you |
| `y` `x` `1`-`9` | approve, reject, pick an answer |
| `i`, `Esc` | type to the agent, back |
| paste or drop an image | attach it to the message, or to a new agent's first; `×` on its thumbnail takes it off |
| `/` at the start of a message | the agent's commands: `↑` `↓` move, `Tab` or `Enter` fills one in, `Esc` closes the list |
| `Y` | copy the draft in this column |
| `c` | comment on a paragraph, list item or line |
| `i` / `Enter` / `e`, or a click | in a note: write there. `Esc` stops, `↑` `↓` go on to the next piece, `Enter` starts a new one, `Tab` `Shift-Tab` indent a list item |
| `⌘z` / `⇧⌘z` | undo, redo your changes to the note |
| `t`, or click its box | in a note: tick or untick a step |
| `Space c a` / `n` / `e` | start an agent, new note, new terminal |
| `Space k`, then `r` `g` `p` `t` `i` | mark the row red, green, purple, teal, pink |
| `Space k e` / `x` | mark with an emoji, clear the mark |
| `Space q` / `d` / `t` / `l` | quick note, dashboard, light or dark, pair a phone |
| `Space s` / `Space c s` | schedules and their runs, new schedule |
| `Space r`, then `1` `2` `3` | review: behaviour, changes, turns |

In a review:

| Keys | Action |
|---|---|
| `j` `k` | line or file down, up |
| `]` `[` / `J` `K` | next, previous change / file |
| `f` | find a file |
| `m` / `z` | mark the file viewed and go on / fold it |
| `o` | show hidden unchanged lines |
| `c` / `a` | add a comment to the review / ask the agent now |
| `V` | select lines, then `c` or `a` (shift-click also works) |
| `⌘Enter` | in the comment box: ask now |
| `r` / `v` | reply to, resolve a comment |
| `}` `{` | next, previous comment |
| `y` / `x` | accept / send back, choosing which comments go |

Comments stay with the review until you send it back or accept; asking now sends one at once and leaves the change up for review. Agents answer in a comment's thread with the `reply_comment` MCP tool; what they say in chat stays in the chat.

## What the colours say

Each top-level row has a colour, worn by everything under it and by the headers of its columns: the full colour on the column you are in, a tint on the rest. Mark the row (`Space k`) to choose it; others take turns.

Every row has the icon of its kind. A small mark on its corner is its state: an amber question needs you, a blue spinner is working, a red cross failed, a blue tick finished unread; an idle one has none. A row marked with an emoji shows its state as a dot at the right instead. Folded, a row shows the most urgent state inside it and how many rows it hides. Waiting and unread rows are bold.

Under a working agent's name is what it is doing. The bars beside a working or selected agent are its last hour, five minutes each: coloured for working, amber for waiting on you, red for failed. An idle agent says how long ago it last did something.

## Schedules

A schedule starts an agent at set times (`Space c s`). `Space s` lists them, with what each run came to:

| Keys | Action |
|---|---|
| `j` `k` / `h` `l` | another schedule / an older or newer run |
| `Enter` | open the run's agent, also one that was archived |
| `r` | run it now |
| `e` / `o` / `n` | change it / turn it on or off / new one |
| `Ctrl-D` | delete the schedule; its agents stay |

The agent ends a run by saying whether it found something, found the same as before, or found nothing. The last two are archived without a mark. Any agent can also archive itself when you or its prompt ask for that. One that does not say stays in the tree, and so does one that failed; a red dot in the list means the last run failed. Each run is told what the last finding was. If a run is still going when the next is due, the next is skipped. A run missed while the server was off, or its machine asleep, happens once it is back; `c` in the list turns that off, and a run more than a minute late is then skipped. The newest 50 are kept.

Scheduling an agent asks for the mode, with the one you last chose for that agent highlighted. Choose one that does not stop to ask.

## New agents

Starting an agent asks for its folder and first message. The agent, model, mode and effort beside the message are your defaults; click one or press `⌘1`–`⌘4` to change it for that agent. An agent's lists are known once one of its sessions has been up.

`Space ,` (or **Settings** under the tree) sets those defaults, whether to be asked for every setting instead, what agents started by agents get (their parent's model, mode and effort, or your defaults), and who writes reviews. The server keeps them, over what `server.toml` says. Running agents are not changed.

## Drafts

When an agent writes something for you to send elsewhere, it comes in a box with buttons. **Copy** (`Y`) keeps the formatting when pasted into Teams, Mail or a document, **Copy markdown** copies the source, and **Open thread** opens the link the agent gave. What you change with **Edit** stays on that device: the agent does not see it.

An agent makes one by fencing the text as `draft`, with a link if there is one:

````
```draft https://example.com/thread/42
We can keep events in **SQLite**.
```
````

A right click on a message or a piece of a note copies that, or the selection, with its formatting (on the phone, tap it for the copy button). On Linux formatted copies are markdown.

## Terminals

A terminal is a row in the tree and a column of its own. It opens a shell, or runs the command you give it, in the folder of the agent above it, else the default one. On the desktop your shell is filled in and selected: Enter starts it, typing replaces it.

| Keys | Action |
|---|---|
| `i` or click | type into the terminal; every key goes to the program |
| `⌘Esc` | give the keyboard back |
| `⌘C` `⌘V` | copy the selection, paste |
| `j` `k` `g` `G` | scroll, when not typing |
| `r` | start an ended terminal again |

On Linux, `Ctrl Shift` stands in for `⌘`. Shift-drag selects text in a program that takes the mouse.

The shell runs on the server, so it survives closing the window. Stopping the server ends it, leaving the last screen marked lost. Agents can read what is printed in a terminal, so treat it as visible to them.

## Pages

Agents publish HTML pages (reports, mock-ups, dashboards) under their node with the `add_artifact` MCP tool, and replace them with `update_artifact`. A page opens rendered, with JavaScript; it may load from https URLs. In its column, `s` shows the source, `r` reloads, `b` opens it in the browser, and Esc takes the keyboard back after clicking in the page. Rendering inside the column is macOS and Android only.

## Configure

App: `~/.config/lim/config.toml` (or `./lim.toml`, or `$LIM_CONFIG`). Restart to apply.

```toml
dark = false
ui_font = "Avenir Next"
read_fonts = ["Avenir Next", ".SystemUIFont", "Charter", "Menlo"]
mono_font = "Menlo"
notifications = true
menu_bar = true

[keys]
quick_note = "Q"
```

Server: `~/.config/lim/server.toml`, with `default_harness`, `default_cwd`, `directories`, `review_harness`, `review_model`, `claude_acp`, `opencode`.

Data lives in `~/.local/share/lim` (or `$XDG_DATA_HOME/lim`).

## Phone

Build the APK and install it:

```sh
nix develop path:android -c android/build.sh
adb install android/app/build/outputs/apk/debug/app-debug.apk
```

The server only listens on this machine by default. To let the phone in, stop it and start it on your Tailscale address:

```sh
pkill -x lim-server
server=/Applications/Lim.app/Contents/MacOS/lim-server
$server --listen <tailscale-ip> &
$server pair
```

From source, use `target/release/lim-server` with `--data-dir ~/.local/share/lim-dev --port 7341`.

The tree reads as on the computer: project colours, the state on each row's icon, what a working agent is doing and its last hour. **N need you** shows from inside a node too; tap it to go to the next one.

**⋮** on a row, or at the top of an open one, has what a right click has on the computer: rename, move, pin, marks, done, archive, delete, and new notes, agents and terminals inside. The magnifier searches titles. **Dashboard** and **Schedules** are under `⋮` at the top, with **Show archived**. A blue dot marks a page or note that is new to the phone and not yet opened on it.

A terminal shows its screen with a command line and the keys a phone lacks, scrolled sideways for more. **Paste** types the clipboard, and **Copy…** shows the screen as text to select from.

Markdown draws as on the computer: tables and code scroll sideways, links open, and `mermaid` blocks are drawn (**Full size** on a wide one). An HTML page can be reloaded, read as **Source** or handed to the browser.

In a note, tap a checkbox to tick it, and a paragraph to edit it or comment on it. Under the field are undo, redo, indent and outdent for a list item, and joining with the paragraph above.

Under a chat is what the agent is doing, with **Stop**, or why it is not, with **Resume**. A turn that changed files ends with how much, how long it took and **Review**. Scrolling to the top loads what came before. The line beside **Chat** and **Review** shows the mode, context and cost; tap it for the details and to change the model or mode.

The paperclip on a message, or on a new agent's first one, attaches photos or takes one with the camera; images can also be shared into Lim from another app. A large one is scaled down first. Sent images show in the chat, and a tap shows one whole. What you type to an agent is kept until you send it.

Typing `/` in a message lists the agent's commands on the phone too.

**Settings for new agents**, under `⋮` at the top, changes the same defaults as `Space ,` on the computer, and the form for a new agent starts from them.

**Finished**, under what needs you, goes through the agents that are done and unread, one at a time: what you asked, the last message, how long it took and how many files changed. Archive it, reply, or put it off with Later, which leaves it unread. What you read on one device is read on the others.

`⋮` on a row archives, renames or changes the model; archiving can be undone for a few seconds. **Note**, at the top, saves a quick note, and can start an agent under it.

A review has the same three tabs: **Behaviour**, **Changes** and **Turns**. A test that backs an example opens the command that ran. In the diff, each file is marked **viewed** to fold it and go on to the next, the list button jumps to a file, and unchanged lines open where they were left out. Tap a line to comment on it or ask about it, and hold another to take in the lines between. **Accept** and **Send back** let you choose which waiting comments go along.

Enter the printed URL and token in the app. The connection is plain `ws`, so use Tailscale, not an open network: anyone who can read the token can run code on your machine.

## Development

```sh
make test
make lint
```

Tests against real agents are ignored by default because they use your model accounts. See `docs/ARCHITECTURE.md` for how the pieces fit.

## License

[Apache 2.0](LICENSE).
