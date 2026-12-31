//! The window: tree, column strip and status line, and how keys, inputs and the
//! server's updates reach the state.

mod attach;
mod chat;
mod column;
mod jobs;
pub(crate) mod letters;
mod menu;
mod note;
mod overlay;
mod page;
mod pane;
mod rail;
mod review;
mod schedules;
mod settings;
mod sidebar;
mod slash;
mod syntax;
mod terminal;
mod threads;
mod widget;
mod writing;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui_kit::InputEvent as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::prelude::*;
use gpui_kit::*;
// `App` is taken by the view, so GPUI's application context gets another name here.
use gpui_kit::App as Cx;

use lim_client::{Client, Update};
use lim_core::Replica;
use lim_proto::{
    Answer, Command, CommandId, ErrorCode, ItemId, NewNode, NodeId, NodeKind, Timestamp,
};

use crate::backend::{Backend, Demo, Target};
use crate::config::Config;
use crate::keys::{Act, Keymap};
use crate::notify::{self, Watch};
use crate::overlay::Kind;
use crate::persist::Saved;
use crate::project;
use crate::scroll::{self, AxisLock, Notches};
use crate::selection::Selection;
use crate::theme::{self, Palette};
use crate::view_state::comments::Hand;
use crate::view_state::{Changed, Col, ColumnKind, Effect, View, ViewState, Writing, column_kind};

const WHICH_KEY_DELAY: Duration = Duration::from_millis(300);
/// Quiet time after which a scroll counts as over.
const SETTLE: Duration = Duration::from_millis(160);
const STREAM_TICK: Duration = Duration::from_millis(30);
const TOAST_TIME: Duration = Duration::from_secs(4);

/// Where the data comes from, chosen on the command line.
#[derive(Clone, Debug)]
pub enum Source {
    Demo,
    Server(Target),
}

pub struct App {
    backend: Backend,
    source: Source,
    /// Stands in for the replica until there is one.
    empty: Replica,
    view: ViewState,
    keymap: Keymap,
    config: Config,
    dark: bool,
    read_font: usize,
    palette: Palette,
    focus: FocusHandle,
    connected: bool,
    /// The server rejected this client.
    refused: Option<String>,
    /// The first snapshot is in.
    ready: bool,
    subscribed: HashSet<NodeId>,
    /// Commands whose new node is to be shown.
    open_on_done: HashSet<CommandId>,
    /// Of those, agents started without a first message: it is typed next.
    message_next: HashSet<CommandId>,
    /// What was last read from or written to the view file.
    saved: Saved,
    /// The view file has still to be applied.
    restore: bool,
    /// Settles the strip on a column edge once it stops moving.
    snapping: Task<()>,
    /// The notes being written in or not saved yet.
    notes: writing::Pages,
    /// The units of notes with words highlighted.
    marks: RefCell<HashMap<(NodeId, usize), note::Mark>>,
    /// The list of recipients.
    pick_scroll: ScrollHandle,
    hand_on_done: HashMap<CommandId, Hand>,
    watch: Watch,
    tray: Option<lim_tray::Tray>,
    tray_status: lim_tray::Status,
    toast: Option<(String, bool)>,
    toast_timer: Task<()>,
    which_key: bool,
    which_key_timer: Task<()>,
    streaming: Task<()>,

    /// The open menu of actions.
    menu: Option<menu::Menu>,
    /// The menu a press outside just closed, and where the press was, so that
    /// the button of that menu does not open it again.
    dismissed: Option<(menu::Target, Point<Pixels>)>,
    /// Where the press that closed the jobs popup was.
    jobs_dismissed: Option<Point<Pixels>>,

    panes: pane::Panes,
    /// The minute as of the last frame.
    minute: i64,
    /// The web views of HTML columns.
    pages: page::SharedPages,
    page_events: page::PageSender,
    _page_events: Task<()>,
    strip: ScrollHandle,
    /// Of each column of an overflowing strip.
    column_width: Option<f32>,
    tree_scroll: ScrollHandle,
    overlay_scroll: ScrollHandle,
    dash_scroll: ScrollHandle,
    /// Body scroll of each column.
    scrolls: HashMap<Col, ScrollHandle>,
    /// Sideways scroll of code blocks, made as they are first shown.
    code_scroll: RefCell<HashMap<String, ScrollHandle>>,
    syntax: syntax::Cache,
    /// Images waiting to go with the message of a field.
    attached: HashMap<attach::Field, Vec<attach::Pending>>,
    pictures: HashMap<String, attach::Picture>,
    scroll_lock: AxisLock,
    notches: Notches,
    /// The diff of each review column.
    diffs: HashMap<Col, review::DiffView>,
    /// The width each review column was last laid out at.
    review_widths: Rc<RefCell<HashMap<Col, f32>>>,
    lists: HashMap<Col, chat::Transcript>,
    /// How much of a command's output its column last showed.
    tails: HashMap<Col, usize>,
    terms: HashMap<NodeId, terminal::TermView>,
    inputs: HashMap<NodeId, Entity<TextareaState>>,
    slash: slash::Slash,
    comment: Entity<InputState>,
    line: Entity<InputState>,
    /// The search field of the tree.
    find: Entity<InputState>,
    area: Entity<TextareaState>,
    editor: Entity<TextareaState>,
    /// The draft being changed, what the agent wrote, and the field for it.
    letter: Option<String>,
    letter_original: String,
    letter_field: Entity<TextareaState>,
    /// Parsed messages, kept once shown so that selection can ask where their text is.
    texts: HashMap<(NodeId, ItemId), chat::Text>,
    selection: Option<Selection>,
    selecting: bool,
    /// What GPUI had focused when last drawn.
    focused: Option<FocusHandle>,
    _subscriptions: Vec<Subscription>,
}

/// The replica, borrowing only the two fields it lives in.
macro_rules! replica {
    ($app:expr) => {
        $app.backend.replica().unwrap_or(&$app.empty)
    };
}
pub(crate) use replica;

impl App {
    pub fn new(
        source: Source,
        config: Config,
        config_problem: Option<String>,
        started: Instant,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (keymap, key_errors) = Keymap::new(&config.keys);
        let line = cx.new(|cx| InputState::new(window, cx));
        let comment = cx
            .new(|cx| InputState::new(window, cx).placeholder("Comment, then Enter. Esc drops it"));
        let find = cx.new(|cx| InputState::new(window, cx).placeholder("Find in the tree"));
        let area = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 12)
                .submit_on_enter(true)
        });
        let editor = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 10_000));
        let letter_field = cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 30));
        let mut subscriptions = vec![
            cx.subscribe_in(
                &letter_field,
                window,
                |this, _, event, window, cx| match event {
                    InputEvent::Change => this.letter_typed(cx),
                    InputEvent::Blur if window.is_window_active() => this.close_letter(window, cx),
                    _ => {}
                },
            ),
            cx.subscribe_in(&comment, window, |this, input, event, window, cx| {
                if let InputEvent::PressEnter { secondary, .. } = event {
                    let _ = input;
                    this.submit_comment(*secondary, window, cx);
                }
            }),
            cx.subscribe_in(&line, window, |this, input, event, window, cx| {
                let value = input.read(cx).value();
                this.overlay_input(event, &value, window, cx);
            }),
            cx.subscribe_in(
                &find,
                window,
                |this, input, event, window, cx| match event {
                    InputEvent::Change => {
                        let query = input.read(cx).value();
                        this.view.find_typed(&query, replica!(this));
                        this.run(Vec::new(), window, cx);
                        this.reveal_row();
                    }
                    // A click elsewhere ends it; another window taking over does not.
                    InputEvent::Blur if window.is_window_active() => {
                        this.view.find = None;
                        cx.notify();
                    }
                    _ => {}
                },
            ),
            cx.subscribe_in(&editor, window, |this, _, event, window, cx| {
                this.editor_event(event, window, cx);
            }),
            cx.on_app_quit(|this, cx| this.save_all(cx)),
            cx.subscribe_in(&area, window, |this, input, event, window, cx| {
                let value = input.read(cx).value();
                this.overlay_input(event, &value, window, cx);
            }),
        ];
        let app = cx.entity().downgrade();
        subscriptions.push(cx.intercept_keystrokes(move |event, window, cx| {
            let Some(app) = app.upgrade() else { return };
            if app.update(cx, |app, cx| app.intercept(&event.keystroke, window, cx)) {
                cx.stop_propagation();
            }
        }));

        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let (page_events, mut from_pages) = unbounded();
        let page_task = cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = from_pages.next().await {
                let taken =
                    this.update_in(cx, |this, window, cx| this.page_event(event, window, cx));
                if taken.is_err() {
                    break;
                }
            }
        });
        window.on_next_frame(move |_, _| {
            eprintln!(
                "lim: first frame after {} ms",
                started.elapsed().as_millis()
            );
        });
        let mut app = Self {
            menu: None,
            dismissed: None,
            jobs_dismissed: None,
            backend: Backend::Starting,
            source,
            empty: Replica::new(),
            view: ViewState::new(),
            keymap,
            palette: Palette::new(config.dark),
            dark: config.dark,
            config,
            read_font: 0,
            focus,
            connected: false,
            refused: None,
            ready: false,
            subscribed: HashSet::new(),
            open_on_done: HashSet::new(),
            message_next: HashSet::new(),
            saved: Saved::default(),
            restore: true,
            snapping: Task::ready(()),
            notes: writing::Pages::default(),
            marks: RefCell::default(),
            pick_scroll: ScrollHandle::new(),
            hand_on_done: HashMap::new(),
            watch: Watch::default(),
            tray: None,
            tray_status: Default::default(),
            toast: None,
            toast_timer: Task::ready(()),
            which_key: false,
            which_key_timer: Task::ready(()),
            streaming: Task::ready(()),
            panes: pane::Panes::new(cx),
            minute: minute(),
            pages: Default::default(),
            page_events,
            _page_events: page_task,
            strip: ScrollHandle::new(),
            column_width: None,
            tree_scroll: ScrollHandle::new(),
            overlay_scroll: ScrollHandle::new(),
            dash_scroll: ScrollHandle::new(),
            scrolls: HashMap::new(),
            code_scroll: RefCell::default(),
            syntax: syntax::Cache::default(),
            attached: HashMap::new(),
            pictures: HashMap::new(),
            scroll_lock: AxisLock::default(),
            notches: Notches::default(),
            diffs: HashMap::new(),
            review_widths: Rc::default(),
            lists: HashMap::new(),
            tails: HashMap::new(),
            terms: HashMap::new(),
            inputs: HashMap::new(),
            slash: slash::Slash::default(),
            comment,
            line,
            find,
            area,
            editor,
            letter: None,
            letter_original: String::new(),
            letter_field,
            texts: HashMap::new(),
            selection: None,
            selecting: false,
            focused: None,
            _subscriptions: subscriptions,
        };
        if let Some(problem) = config_problem.or_else(|| key_errors.first().cloned()) {
            app.show_toast(problem, true, cx);
        }
        app.start(window, cx);
        app.desktop(window, cx);
        app
    }

    /// Sends what is in the comment field; `now` asks the agent at once.
    fn submit_comment(&mut self, now: bool, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.comment.read(cx).value();
        self.comment.update(cx, |i, cx| i.set_value("", window, cx));
        // What was sent from a terminal is not offered again.
        if let Some(Writing::Output { node, .. }) = &self.view.writing
            && !text.trim().is_empty()
            && let Some(term) = self.terms.get_mut(node)
        {
            term.selection = None;
        }
        let effects = self.view.add_comment(&text, now, replica!(self));
        window.focus(&self.focus, cx);
        self.run(effects, window, cx);
    }

    fn focus_comment(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let kind = match self.view.writing {
            Some(Writing::Reply { .. }) => "Reply",
            Some(Writing::Output { .. }) => "Note",
            _ => "Comment",
        };
        let hint = format!("{kind}, then Enter. Esc drops it");
        self.comment.update(cx, |i, cx| {
            i.set_placeholder(hint, window, cx);
            i.set_value(text.to_owned(), window, cx);
            i.focus(window, cx)
        });
    }

    /// Starts an agent, to be given `then` when it is there.
    fn start_for(
        &mut self,
        command: Command,
        then: Hand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.connected {
            self.show_toast("Not connected: nothing was sent", true, cx);
            let effects = self.view.take_back(then);
            return self.run(effects, window, cx);
        }
        let Some(id) = self.backend.send(command) else {
            return;
        };
        self.hand_on_done.insert(id, then);
        if matches!(self.backend, Backend::Demo(_)) {
            self.poll(window, cx);
            self.tick_demo(window, cx);
        }
    }

    /// Connects, or loads the fixture.
    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refused = None;
        self.connected = false;
        let target = match &self.source {
            Source::Demo => {
                self.backend = Backend::Demo(Box::new(Demo::new()));
                self.view.start = Demo::start_options();
                self.poll(window, cx);
                return;
            }
            Source::Server(target) => target.clone(),
        };
        self.backend = Backend::Starting;
        // A thread of our own, not the background executor: its threads block
        // signals, a started server would inherit that and ignore SIGTERM.
        let (done, prepare) = futures::channel::oneshot::channel();
        std::thread::spawn(move || done.send(target.prepare()));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(prepared) = prepare.await else {
                return;
            };
            if prepared.as_ref().is_ok_and(|p| p.outdated)
                && this
                    .update_in(cx, |this, window, cx| this.offer_restart(window, cx))
                    .is_err()
            {
                return;
            }
            let endpoint = prepared.map(|p| p.endpoint);
            let (wake, mut woken) = unbounded::<()>();
            let connected = this.update_in(cx, |this, _, cx| {
                let wake = Box::new(move || {
                    let _ = wake.unbounded_send(());
                });
                this.backend =
                    match endpoint.and_then(|e| Client::connect(e, wake).map_err(|e| e.message)) {
                        Ok(client) => Backend::Live(Box::new(client)),
                        Err(e) => Backend::Failed(e),
                    };
                cx.notify();
            });
            if connected.is_err() {
                return;
            }
            // Ends when the client, and so the sender, is dropped.
            while woken.next().await.is_some() {
                if this
                    .update_in(cx, |this, window, cx| this.poll(window, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    /// Asks before replacing a server left over from an older build, since that
    /// stops its agents.
    fn offer_restart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let answer = window.prompt(
            PromptLevel::Warning,
            "An older Lim server is still running",
            Some(
                "Restarting it stops the agents that are running now. They can be \
                 resumed afterwards.",
            ),
            &["Restart server", "Keep it"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await != Ok(0) {
                return;
            }
            let Ok(Source::Server(target)) = this.read_with(cx, |this, _| this.source.clone())
            else {
                return;
            };
            // A thread of our own, as in `start`.
            let (done, restarted) = futures::channel::oneshot::channel();
            std::thread::spawn(move || done.send(target.restart_server()));
            let Ok(restarted) = restarted.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| match restarted {
                Ok(()) => this.reconnect(window, cx),
                Err(e) => this.show_toast(e, true, cx),
            });
        })
        .detach();
    }

    /// Drops the connection and everything loaded over it, then connects again.
    fn reconnect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.subscribed.clear();
        self.drop_saves();
        self.ready = false;
        self.watch.reset();
        self.start(window, cx);
    }

    /// The menu bar item and clicks on notifications.
    fn desktop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if cfg!(test) {
            return;
        }
        if native_notifications() {
            let (tx, mut rx) = unbounded();
            cx.on_system_notification_response(move |response, _| {
                let _ = tx.unbounded_send((response.tag, response.action_id));
            });
            cx.spawn_in(window, async move |this, cx| {
                while let Some((tag, action)) = rx.next().await {
                    let alive = this.update_in(cx, |this, window, cx| {
                        let node = NodeId::new(tag.to_string());
                        this.notification_clicked(node, action.map(|a| a.to_string()), window, cx);
                    });
                    if alive.is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
        if !self.config.menu_bar {
            return;
        }
        let (tx, mut rx): (UnboundedSender<lim_tray::Event>, _) = unbounded();
        match lim_tray::Tray::new(Box::new(move |e| {
            let _ = tx.unbounded_send(e);
        })) {
            Ok(tray) => self.tray = Some(tray),
            Err(e) => {
                self.show_toast(format!("Menu bar status is off: {e}"), true, cx);
                return;
            }
        }
        cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = rx.next().await {
                let alive = this.update_in(cx, |this, window, cx| match event {
                    lim_tray::Event::Show => cx.activate(true),
                    lim_tray::Event::Quit => cx.quit(),
                    lim_tray::Event::Open(id) => {
                        this.notification_clicked(NodeId::new(id), None, window, cx)
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn notification_clicked(
        &mut self,
        node: NodeId,
        action: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let replica = replica!(self);
        let effects = match (action, replica.ask_of(&node)) {
            (Some(id), Some(ask)) => vec![Effect::Send {
                command: Box::new(Command::Answer {
                    ask: ask.id.clone(),
                    answer: Answer::Option { id },
                }),
                open: false,
            }],
            _ => {
                cx.activate(true);
                window.activate_window();
                self.view.show(node);
                Vec::new()
            }
        };
        self.run(effects, window, cx);
    }

    /// Takes in what has arrived.
    fn poll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The tree cursor stays on its node while rows come and go.
        let under_cursor = (self.view.act.is_none()
            && self.view.cur >= ViewState::inbox_len(replica!(self)))
        .then(|| self.view.focused_id(replica!(self)))
        .flatten();
        let updates = self.backend.poll();
        if updates.is_empty() {
            return;
        }
        // These come many times a second, and change nothing but what is drawn
        // of their node.
        let small = updates.iter().all(|u| {
            matches!(
                u,
                Update::Screen { .. }
                    | Update::TextAppended { .. }
                    | Update::ItemAdded { .. }
                    | Update::ItemChanged { .. }
                    | Update::Usage { .. }
                    | Update::Step { .. }
            )
        });
        if small && self.ready {
            for update in &updates {
                match update {
                    Update::Screen { node }
                    | Update::TextAppended { node, .. }
                    | Update::ItemAdded { node, .. }
                    | Update::ItemChanged { node, .. } => self.redraw_node(node, cx),
                    Update::Step { node } => {
                        self.redraw_tree(cx);
                        self.redraw_node(node, cx);
                    }
                    _ => self.redraw_status(cx),
                }
            }
            return;
        }
        let mut effects = Vec::new();
        let mut reset = false;
        let before = self.position();
        for update in updates {
            match update {
                Update::Connected => {
                    self.connected = true;
                    self.refused = None;
                }
                Update::Disconnected => {
                    self.connected = false;
                    // What was asked for is not coming; ask again.
                    self.pictures
                        .retain(|_, p| !matches!(p, attach::Picture::Asked));
                }
                Update::Attachment { name, data } => self.got_picture(name, data, cx),
                Update::Refused { error } => self.refused = Some(error.message),
                Update::Reset => reset = true,
                Update::Paged { node, added } => self.paged(&node, added),
                Update::Scrollback { node } => self.terminal_scrollback(&node),
                Update::Commented { node } => self.view.commented(node),
                Update::Done { command, created } => {
                    if self.save_done(&command, true, window, cx) {
                        continue;
                    }
                    if let Some(hand) = self.hand_on_done.remove(&command)
                        && let Some(id) = &created
                    {
                        let agent = replica!(self).node(id).map(|n| n.title.clone());
                        let said = agent.filter(|t| !t.is_empty());
                        let said = said.unwrap_or_else(|| "the new agent".into());
                        effects.push(Effect::Send {
                            command: Box::new(hand.command(id.clone())),
                            open: false,
                        });
                        effects.push(Effect::Toast(format!("Sent to {said}")));
                    }
                    if self.open_on_done.remove(&command)
                        && let Some(id) = created
                    {
                        self.view.show(id.clone());
                        self.view.put_cursor(&id, replica!(self));
                        if self.message_next.remove(&command)
                            && self.view.overlay.is_none()
                            && !self.typing(window, cx)
                        {
                            effects.push(Effect::FocusInput);
                        }
                    }
                }
                Update::Failed { command, error } => {
                    self.open_on_done.remove(&command);
                    if let Some(hand) = self.hand_on_done.remove(&command) {
                        effects.extend(self.view.take_back(hand));
                    }
                    // One that met another change is merged and sent again.
                    if self.save_done(&command, false, window, cx)
                        && error.code == ErrorCode::Conflict
                    {
                        continue;
                    }
                    effects.push(Effect::Toast(format!("!{}", error.message)));
                }
                _ => {}
            }
        }
        if reset {
            self.restore_view();
        }
        // Without a snapshot everything looks gone, which would close every column.
        if self.ready || reset {
            self.view.clamp(replica!(self));
        }
        let start = replica!(self).start_options();
        if !start.harnesses.is_empty() {
            self.view.start = start.clone();
        }
        if let Some(id) = under_cursor
            && self.view.act.is_none()
        {
            self.view.put_cursor(&id, replica!(self));
        }
        if reset {
            self.ready = true;
        }
        if self.ready {
            self.view.notice(replica!(self));
            self.tell(window, cx);
        }
        self.tend_notes(window, cx);
        self.run(effects, window, cx);
        if self.view.opened {
            self.reveal(before);
        }
    }

    /// Notifications and the menu bar.
    fn tell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let replica = replica!(self);
        let notes = self.watch.changes(replica);
        let status = notify::status(replica);
        if status != self.tray_status {
            if let Some(tray) = &mut self.tray {
                tray.set(&status);
            }
            self.tray_status = status;
        }
        if !self.config.notifications || cfg!(test) || matches!(self.source, Source::Demo) {
            return;
        }
        for note in notes {
            // Quiet for what is being looked at.
            if window.is_window_active()
                && self.view.focused_id(replica).as_ref() == Some(&note.agent)
            {
                continue;
            }
            if native_notifications() {
                cx.show_system_notification(SystemNotification {
                    tag: note.agent.to_string().into(),
                    title: format!("Lim: {}", note.title).into(),
                    body: note.body.into(),
                    actions: note
                        .actions
                        .into_iter()
                        .map(|(id, label)| SystemNotificationAction {
                            id: id.into(),
                            label: label.into(),
                        })
                        .collect(),
                });
            } else {
                script_notification(&note.title, &note.body);
            }
        }
    }

    fn send(&mut self, command: Command, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.connected {
            self.show_toast("Not connected: nothing was sent", true, cx);
            return;
        }
        // What is typed into next: a new agent without a message, or a shell.
        let silent = match &command {
            Command::AddNode {
                node: NewNode::Agent(a),
                ..
            } => a.prompt.is_none(),
            Command::AddNode {
                node: NewNode::Terminal { .. },
                ..
            } => true,
            _ => false,
        };
        let prompted = match &command {
            Command::Prompt { node, .. } => Some(node.clone()),
            _ => None,
        };
        let Some(id) = self.backend.send(command) else {
            return;
        };
        if open {
            self.open_on_done.insert(id.clone());
        }
        if silent {
            self.message_next.insert(id.clone());
        }
        if let Some(node) = prompted
            && let Some(t) = self.lists.get(&Col {
                node,
                view: View::Main,
            })
        {
            t.list.set_follow_mode(FollowMode::Tail);
            t.list.scroll_to_end();
        }
        if matches!(self.backend, Backend::Demo(_)) {
            self.poll(window, cx);
            self.tick_demo(window, cx);
        }
    }

    /// The file that says what was open; none for the demo.
    fn view_file(&self) -> Option<std::path::PathBuf> {
        match &self.source {
            Source::Server(t) => Some(t.data_dir.join("desktop-view.json")),
            Source::Demo => None,
        }
    }

    /// Once, when the first snapshot is in.
    fn restore_view(&mut self) {
        if !std::mem::take(&mut self.restore) {
            return;
        }
        if let Some(saved) = self.view_file().and_then(|f| Saved::load(&f)) {
            saved.restore(&mut self.view, replica!(self));
            self.saved = saved;
        }
    }

    /// Writes the view file when what it holds has changed.
    fn keep_view(&mut self) {
        if self.restore || !self.ready {
            return;
        }
        let now = Saved::of(&self.view);
        if now != self.saved
            && let Some(file) = self.view_file()
        {
            // A lost layout is not worth interrupting anyone over.
            let _ = now.store(&file);
            self.saved = now;
        }
    }

    /// Moves the strip to the nearest column edge when scrolling has stopped.
    fn settle_strip(&mut self, cx: &mut Context<Self>) {
        self.snapping = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            this.update(cx, |this, cx| {
                if this.scroll_lock.touching() {
                    return this.settle_strip(cx);
                }
                if let Some(width) = this.column_width {
                    let offset = this.strip.offset();
                    let max = this.strip.max_offset().x;
                    let x = scroll::snap(f32::from(offset.x), width, f32::from(max));
                    this.strip.set_offset(point(px(x), offset.y));
                    cx.notify();
                }
            })
            .ok();
        });
    }

    /// Moves an overflowing strip by one column for a turn of a mouse wheel.
    /// A trackpad reports pixels and is left to scroll freely. `vertical` takes
    /// an up or down turn too.
    fn wheel_strip(&mut self, event: &ScrollEvent, vertical: bool, cx: &mut Context<Self>) {
        let (ScrollDelta::Lines(lines), Some(width)) = (event.delta, self.column_width) else {
            return;
        };
        let delta = match lines.x {
            0. if vertical => lines.y,
            x => x,
        };
        if delta == 0. {
            return;
        }
        // Or the strip scrolls by the lines as well.
        cx.stop_propagation();
        let offset = self.strip.offset();
        let max = self.strip.max_offset().x;
        let now = cx.background_executor().now();
        if let Some(x) = self
            .notches
            .step(delta, f32::from(offset.x), width, f32::from(max), now)
        {
            self.strip.set_offset(point(px(x), offset.y));
            cx.notify();
        }
    }

    /// Plays the fixture's reply.
    fn tick_demo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.streaming = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(STREAM_TICK).await;
                let more = this.update_in(cx, |this, window, cx| {
                    let Backend::Demo(demo) = &mut this.backend else {
                        return false;
                    };
                    demo.tick();
                    let more = demo.streaming();
                    this.poll(window, cx);
                    more
                });
                if !more.unwrap_or(false) {
                    break;
                }
            }
        });
    }

    /// Follows the content of what is open, and lets go of the rest.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ready {
            return;
        }
        let wanted: HashSet<NodeId> = self.view.cols.iter().map(|c| c.node.clone()).collect();
        // A job's column can close while its agent's stays.
        self.lists.retain(|c, _| self.view.cols.contains(c));
        let added: Vec<_> = wanted.difference(&self.subscribed).cloned().collect();
        let gone: Vec<_> = self.subscribed.difference(&wanted).cloned().collect();
        if added.is_empty() && gone.is_empty() {
            return;
        }
        // While the content of the closed ones is still here.
        self.tend_notes(window, cx);
        for node in &added {
            self.backend.subscribe(node);
        }
        for node in &gone {
            self.backend.unsubscribe(node);
            self.lists.retain(|c, _| c.node != *node);
            self.terms.remove(node);
            self.texts.retain(|(n, _), _| n != node);
        }
        self.subscribed = wanted;
        let marks = self.marks.get_mut();
        marks.retain(|(n, _), _| self.subscribed.contains(n));
        self.drop_panes();
        self.scrolls.retain(|c, _| self.view.cols.contains(c));
        self.tails.retain(|c, _| self.view.cols.contains(c));
        self.diffs.retain(|c, _| self.view.cols.contains(c));
        if matches!(self.backend, Backend::Demo(_)) {
            self.poll(window, cx);
        }
    }

    /// Enter in the overlay. A new agent's first message takes its images
    /// with it.
    pub(super) fn submit_overlay(&mut self, cx: &mut Context<Self>) -> Vec<Effect> {
        let typed = match &self.view.overlay {
            Some(o) if self.connected && self.attached.contains_key(&None) => {
                matches!(&o.kind, Kind::Prompt(f) if f.schedule.is_none()).then(|| o.query.clone())
            }
            _ => None,
        };
        let Some(typed) = typed else {
            return self.view.submit(replica!(self), &self.keymap);
        };
        let linked = self.with_links(&None, &typed);
        if let Some(o) = &mut self.view.overlay {
            o.set_query(&linked);
        }
        let mut effects = self.view.submit(replica!(self), &self.keymap);
        // Turned down: what was typed stays as it was.
        if let Some(o) = &mut self.view.overlay
            && matches!(o.kind, Kind::Prompt(_))
        {
            o.set_query(&typed);
            return effects;
        }
        let mut uploads = self.uploads(&None, cx);
        uploads.append(&mut effects);
        uploads
    }

    pub(crate) fn run(
        &mut self,
        effects: Vec<Effect>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for effect in effects {
            match effect {
                Effect::Scroll(by) => self.scroll_active(by, cx),
                Effect::ScrollEnd(end) => self.scroll_end(end, cx),
                Effect::FocusInput => {
                    if let Some(id) = self.view.focused_id(replica!(self))
                        && matches!(
                            replica!(self).node(&id).map(|n| &n.kind),
                            Some(NodeKind::Terminal(_))
                        )
                    {
                        // Its column has to be drawn before it can take keys.
                        self.focus_terminal(&id, window, cx);
                    } else if let Some(id) = self.view.focused_id(replica!(self)) {
                        let input = self.input(&id, window, cx);
                        input.update(cx, |i, cx| i.focus(window, cx));
                    }
                }
                Effect::FocusComment => self.focus_comment("", window, cx),
                Effect::QuoteTerminal(node) => {
                    if !self.quote_terminal(&node, window, cx) {
                        self.show_toast("Select some output first", false, cx);
                    }
                }
                Effect::RestoreComment(text) => self.focus_comment(&text, window, cx),
                Effect::Start { command, then } => self.start_for(*command, *then, window, cx),
                Effect::Overlay => self.show_overlay(window, cx),
                Effect::FocusFind => self.find.update(cx, |i, cx| {
                    i.set_value("", window, cx);
                    i.focus(window, cx)
                }),
                Effect::Write(node, unit) => self.write(&node, unit, None, window, cx),
                Effect::Tick(node, task) => self.tick(&node, task, window, cx),
                Effect::ToggleTheme => {
                    self.dark = !self.dark;
                    self.palette = Palette::new(self.dark);
                    theme::apply(self.dark, &self.config, cx);
                }
                Effect::CycleFont => {
                    self.read_font += 1;
                    for t in self.lists.values() {
                        t.list.remeasure();
                    }
                }
                Effect::Pair => self.pair(window, cx),
                Effect::ReadFile { node, path } => self.backend.file(&node, &path),
                Effect::ReloadPage(col) => self.pages.borrow().reload(&col),
                Effect::OpenInBrowser(col) => self.open_in_browser(&col, cx),
                Effect::CopyLetter(col) => self.copy_letter(&col, cx),
                Effect::Copy(text) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    self.show_toast("Copied", false, cx);
                }
                Effect::Reconnect => match &self.backend {
                    Backend::Live(client) if self.connected => client.retry_now(),
                    Backend::Starting => {}
                    // Starts the server again if it is gone.
                    _ => self.reconnect(window, cx),
                },
                Effect::Toast(text) => match text.strip_prefix('!') {
                    Some(problem) => self.show_toast(problem.to_owned(), true, cx),
                    None => self.show_toast(text, false, cx),
                },
                Effect::Send { command, open } => self.send(*command, open, window, cx),
            }
        }
        // Where the keyboard goes once a field has gone away.
        if self.view.overlay.is_none()
            && (self.line.focus_handle(cx).is_focused(window)
                || self.area.focus_handle(cx).is_focused(window))
        {
            window.focus(&self.focus, cx);
        }
        self.follow(window, cx);
        cx.notify();
    }

    fn show_toast(&mut self, text: impl Into<String>, problem: bool, cx: &mut Context<Self>) {
        self.toast = Some((text.into(), problem));
        self.toast_timer = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TOAST_TIME).await;
            this.update(cx, |this, cx| {
                this.toast = None;
                cx.notify();
            })
            .ok();
        });
        cx.notify();
    }

    fn pair(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = match &self.source {
            Source::Server(t) => t.clone(),
            Source::Demo => {
                self.show_toast("Pairing needs a server, not --demo", true, cx);
                return;
            }
        };
        let said = cx.background_executor().spawn(async move { target.pair() });
        cx.spawn_in(window, async move |this, cx| {
            let said = said.await;
            this.update_in(cx, |this, window, cx| {
                let text = said.unwrap_or_else(|e| e);
                this.view.overlay = Some(
                    crate::overlay::Overlay::new(Kind::Info, "Pair a phone")
                        .hint("Enter copies this, Esc closes.")
                        .query(text),
                );
                this.run(vec![Effect::Overlay], window, cx);
            })
            .ok();
        })
        .detach();
    }

    fn scroll_handle(&mut self, col: &Col) -> ScrollHandle {
        self.scrolls.entry(col.clone()).or_default().clone()
    }

    /// The active column, when a web view is what it shows.
    fn active_page(&self) -> Option<Col> {
        let col = self.view.active()?;
        let drawn =
            column_kind(replica!(self), col) == ColumnKind::Page && !self.view.state(col).source;
        drawn.then(|| col.clone())
    }

    /// The active column, when a terminal is what it shows.
    fn active_terminal(&self) -> Option<NodeId> {
        let col = self.view.active()?;
        (column_kind(replica!(self), col) == ColumnKind::Terminal).then(|| col.node.clone())
    }

    fn scroll_active(&mut self, by: f32, cx: &mut Context<Self>) {
        if let Some(node) = self.active_terminal() {
            // Three lines a step, and up is back.
            return self.scroll_terminal(&node, if by < 0. { 3 } else { -3 }, cx);
        }
        if let Some(col) = self.active_page() {
            let script = format!("window.scrollBy(0, {by})");
            return self.pages.borrow().script(&col, &script);
        }
        if self.view.dashboard {
            return;
        }
        let Some(col) = self.view.active() else {
            return;
        };
        if let Some(t) = self.lists.get(col) {
            t.list.scroll_by(px(by));
        } else if let Some(handle) = self.scrolls.get(col) {
            let offset = handle.offset();
            let y = (offset.y - px(by)).clamp(-handle.max_offset().y, px(0.));
            handle.set_offset(point(offset.x, y));
        }
    }

    fn scroll_end(&mut self, end: bool, cx: &mut Context<Self>) {
        if let Some(node) = self.active_terminal() {
            return self.scroll_terminal_to(&node, if end { 0 } else { usize::MAX }, cx);
        }
        if let Some(col) = self.active_page() {
            let to = if end {
                "document.body.scrollHeight"
            } else {
                "0"
            };
            let script = format!("window.scrollTo(0, {to})");
            return self.pages.borrow().script(&col, &script);
        }
        let Some(col) = self.view.active() else {
            return;
        };
        if let Some(t) = self.lists.get(col) {
            if end {
                t.list.set_follow_mode(FollowMode::Tail);
                t.list.scroll_to_end();
            } else {
                t.list.scroll_to(ListOffset::default());
            }
        } else if let Some(handle) = self.scrolls.get(col) {
            let y = if end { -handle.max_offset().y } else { px(0.) };
            handle.set_offset(point(px(0.), y));
        }
    }

    /// The message field of a chat, created the first time the chat is shown.
    fn input(
        &mut self,
        id: &NodeId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextareaState> {
        if let Some(input) = self.inputs.get(id) {
            return input.clone();
        }
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 8)
                .submit_on_enter(true)
                .placeholder("Message, or / for commands")
        });
        if let Some((harness, cwd)) = self.slash_of(id) {
            self.backend.follow_slash_commands(&harness, &cwd);
        }
        let node = id.clone();
        let events = cx.subscribe_in(&input, window, move |this, input, event, window, cx| {
            if matches!(event, InputEvent::Change) {
                this.slash_typed(window, cx);
            }
            if matches!(event, InputEvent::PressEnter { shift: false, .. }) {
                let text = input.read(cx).value();
                let field = Some(node.clone());
                // An answer to a question goes without; they wait for the
                // next message.
                let asked = replica!(this).ask_of(&node).is_some_and(|a| {
                    matches!(
                        a.kind,
                        lim_proto::AskKind::Question {
                            free_text: true,
                            ..
                        }
                    )
                });
                let text = if asked {
                    text.to_string()
                } else {
                    this.with_links(&field, &text)
                };
                let mut effects = ViewState::submit_message(node.clone(), &text, replica!(this));
                if effects.is_empty() || !this.connected {
                    this.run(effects, window, cx);
                    return;
                }
                input.update(cx, |i, cx| i.set_value("", window, cx));
                window.focus(&this.focus, cx);
                if !asked {
                    let mut uploads = this.uploads(&field, cx);
                    uploads.append(&mut effects);
                    effects = uploads;
                }
                this.run(effects, window, cx);
            }
        });
        self._subscriptions.push(events);
        self.inputs.insert(id.clone(), input.clone());
        input
    }

    fn typing(&self, window: &Window, cx: &Cx) -> bool {
        self.typing_into(window).is_some()
            || self
                .inputs
                .values()
                .chain([&self.area, &self.editor, &self.letter_field])
                .any(|i| i.focus_handle(cx).is_focused(window))
            || self.comment.focus_handle(cx).is_focused(window)
            || self.line.focus_handle(cx).is_focused(window)
            || self.find.focus_handle(cx).is_focused(window)
    }

    /// Keys that mean something while a text field or the overlay has the
    /// keyboard. Returns whether the key was taken.
    fn intercept(&mut self, key: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let m = key.modifiers;
        let name = key.key.as_str();
        if self.view.overlay.is_none()
            && self.menu.is_none()
            && let Some(node) = self.typing_into(window)
        {
            return self.terminal_key(&node, key, window, cx);
        }
        let typing = self.typing(window, cx);
        if typing && self.composing(window, cx) {
            return false;
        }
        if typing && self.slash_key(key, window, cx) {
            return true;
        }
        if self.view.overlay.is_some() {
            let step = match name {
                "up" => Some(false),
                "down" => Some(true),
                "p" | "k" if m.control => Some(false),
                "n" | "j" if m.control => Some(true),
                _ => None,
            };
            let effects = if let Some(down) = step {
                if let Some(o) = &mut self.view.overlay {
                    o.step(down);
                    self.overlay_scroll.scroll_to_item(o.sel);
                }
                Vec::new()
            } else if name == "escape" {
                let effects = self.view.close_overlay();
                if self.view.overlay.is_none() {
                    window.focus(&self.focus, cx);
                }
                effects
            } else if let Some(chip) = chip_key(name, &m) {
                self.view.open_chip(chip)
            } else if name == "tab" && self.view.overlay.as_ref().is_some_and(|o| o.ticks()) {
                if let Some(o) = &mut self.view.overlay {
                    o.tick();
                }
                Vec::new()
            } else if name == "tab" {
                self.view.overlay_to_top(replica!(self));
                Vec::new()
            } else if name == "enter" && !typing {
                self.submit_overlay(cx)
            } else {
                return false;
            };
            self.run(effects, window, cx);
            return true;
        }
        if self.find.focus_handle(cx).is_focused(window) {
            return self.find_key(key, window, cx);
        }
        if self.view.settings.is_some() {
            return false;
        }
        if self.view.schedules.is_some() {
            if name == "d" && m.control {
                let effects = self.view.remove_schedule(replica!(self));
                self.run(effects, window, cx);
                return true;
            }
            return false;
        }
        if self.view.editing.is_some() && self.editor.focus_handle(cx).is_focused(window) {
            return self.write_key(key, window, cx);
        }
        if !typing && self.bar_key(key, window, cx) {
            return true;
        }
        if name == "z"
            && !typing
            && (m.platform || m.control)
            && let Some(col) = self.view.active().cloned()
            && self.notes.all.contains_key(&col.node)
        {
            self.replay(&col.node, !m.shift, window, cx);
            return true;
        }
        if typing && self.comment.focus_handle(cx).is_focused(window) && self.picker_key(key, cx) {
            return true;
        }
        if name == "escape" && typing {
            self.view.writing = None;
            self.close_letter(window, cx);
            window.focus(&self.focus, cx);
            cx.notify();
            return true;
        }
        false
    }

    /// The keys of the tree's search field that are not typing.
    fn find_key(&mut self, key: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let m = key.modifiers;
        let down = match key.key.as_str() {
            "escape" => {
                self.view.find = None;
                window.focus(&self.focus, cx);
                cx.notify();
                return true;
            }
            "enter" => !m.shift,
            "down" => true,
            "up" => false,
            "n" | "j" if m.control => true,
            "p" | "k" if m.control => false,
            _ => return false,
        };
        self.view.find_step(down, replica!(self));
        self.run(Vec::new(), window, cx);
        self.reveal_row();
        true
    }

    /// Whether an input method is in the middle of a word.
    fn composing(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let focused = self
            .inputs
            .values()
            .chain([&self.area, &self.editor, &self.letter_field])
            .find(|i| i.focus_handle(cx).is_focused(window))
            .cloned();
        if let Some(area) = focused {
            return area.update(cx, |i, cx| i.marked_text_range(window, cx).is_some());
        }
        [self.comment.clone(), self.line.clone(), self.find.clone()]
            .iter()
            .find(|i| i.focus_handle(cx).is_focused(window))
            .is_some_and(|i| i.update(cx, |i, cx| i.marked_text_range(window, cx).is_some()))
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let stroke = &event.keystroke;
        let m = stroke.modifiers;
        if m.platform
            || m.control
            || m.alt
            || self.typing(window, cx)
            || self.view.overlay.is_some()
        {
            return;
        }
        let key = key_name(stroke);
        // A key dismisses an open menu; Escape does only that.
        if self.menu.take().is_some() {
            cx.notify();
            if key == "escape" {
                cx.stop_propagation();
                return;
            }
        }
        let before = self.position();
        let state = self.view.clone();
        let Some(effects) = self.view.press(&key, replica!(self), &self.keymap) else {
            return;
        };
        cx.stop_propagation();
        self.after_press(cx);
        // Moving and scrolling, which holding a key repeats, change little.
        let changed = self.view.changed_since(&state);
        let moves = |e: &Effect| matches!(e, Effect::Scroll(_) | Effect::ScrollEnd(_));
        if changed != Changed::All && effects.iter().all(moves) {
            for effect in effects {
                match effect {
                    Effect::Scroll(by) => self.scroll_active(by, cx),
                    Effect::ScrollEnd(end) => self.scroll_end(end, cx),
                    _ => {}
                }
                // How far it is scrolled is not in the view state.
                if let Some(col) = self.view.active() {
                    self.redraw_node(&col.node, cx);
                }
            }
            self.redraw_changed(&changed, cx);
        } else {
            self.run(effects, window, cx);
        }
        self.reveal(before);
    }

    /// Arms or dismisses the leader menu.
    fn after_press(&mut self, cx: &mut Context<Self>) {
        if self.view.pending.is_empty() {
            self.which_key = false;
            self.which_key_timer = Task::ready(());
        } else if !self.which_key {
            self.which_key_timer = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(WHICH_KEY_DELAY).await;
                this.update(cx, |this, cx| {
                    this.which_key = true;
                    cx.notify();
                })
                .ok();
            });
        }
    }

    /// What decides where to scroll to after a change.
    fn position(&self) -> (Option<usize>, usize, usize, Option<usize>) {
        let st = self.view.active().map(|c| self.view.state(c));
        (
            self.view.act,
            self.view.cur,
            self.view.dash,
            st.map(|s| s.cursor),
        )
    }

    /// Scrolls the tree to the row under its cursor.
    fn reveal_row(&self) {
        let inbox = ViewState::inbox_len(replica!(self));
        // Child 0 of the tree is the inbox, the rows follow.
        // What is snoozed is listed in one child after the rows.
        let rows = self.view.visible(replica!(self)).len();
        let at = self.view.cur.checked_sub(inbox);
        self.tree_scroll
            .scroll_to_item(at.map_or(0, |r| r.min(rows) + 1));
    }

    /// Keeps whatever the keyboard just moved to on screen.
    fn reveal(&mut self, before: (Option<usize>, usize, usize, Option<usize>)) {
        let now = self.position();
        let opened = std::mem::take(&mut self.view.opened);
        if (opened || before.0 != now.0)
            && let Some(a) = now.0
        {
            self.strip.scroll_to_item(a);
        }
        if before.1 != now.1 || opened {
            self.reveal_row();
        }
        if before.2 != now.2 {
            self.dash_scroll.scroll_to_item(now.2);
        }
        if before.0 == now.0
            && before.3 != now.3
            && let Some(col) = self.view.active()
            && let Some(handle) = self.scrolls.get(col)
            && let Some(cursor) = now.3
            && col.view == View::Main
        {
            // Child 0 of a note is its title.
            handle.scroll_to_item(cursor + 1);
        }
    }

    /// The palette with the colours of the project `node` is in.
    fn colors(&self, node: &NodeId) -> Palette {
        self.palette.of(project::tint(replica!(self), node))
    }

    fn read_font(&self) -> SharedString {
        self.config.read_fonts[self.read_font % self.config.read_fonts.len()]
            .clone()
            .into()
    }

    fn mono(&self) -> SharedString {
        self.config.mono_font.clone().into()
    }

    /// Sees every scroll before the scrollers do. An event that strays from the
    /// gesture's axis is dropped and sent again without the stray part.
    fn lock_scroll_axis(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let app = cx.entity();
        let paint = move |_, _, window: &mut Window, _: &mut Cx| {
            window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let delta = app.update(cx, |app, _| {
                    app.scroll_lock.filter(
                        event.delta,
                        event.modifiers.shift,
                        event.touch_phase,
                        Instant::now(),
                    )
                });
                let sideways = match delta {
                    ScrollDelta::Pixels(d) => d.x != px(0.),
                    ScrollDelta::Lines(d) => d.x != 0.,
                };
                if sideways {
                    app.update(cx, |app, cx| app.settle_strip(cx));
                }
                let same = match (delta, event.delta) {
                    (ScrollDelta::Pixels(a), ScrollDelta::Pixels(b)) => a == b,
                    (ScrollDelta::Lines(a), ScrollDelta::Lines(b)) => a == b,
                    _ => false,
                };
                if !same {
                    cx.stop_propagation();
                    let event = ScrollEvent {
                        delta,
                        ..event.clone()
                    };
                    window.defer(cx, move |window, cx| {
                        window.dispatch_event(event.to_platform_input(), cx);
                    });
                }
            });
        };
        canvas(|_, _, _| (), paint).absolute()
    }

    /// Also the title bar on macOS.
    fn header(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = self.palette;
        let mut crumbs = if self.view.dashboard {
            vec!["Dashboard".to_owned()]
        } else {
            self.view.crumbs(replica!(self))
        };
        let here = crumbs.pop();
        let lights = cfg!(target_os = "macos") && !window.is_fullscreen();
        let act = |act: Act| {
            cx.listener(move |this, _: &ClickEvent, window, cx| {
                let before = this.position();
                let effects = this.view.run(act, replica!(this), &this.keymap);
                this.run(effects, window, cx);
                this.reveal(before);
                cx.notify();
            })
        };
        let waiting = replica!(self).asks().len();
        let need = (waiting > 0).then(|| {
            div()
                .id("needs-you")
                .test_support()
                .debug_selector(|| "needs-you".into())
                .flex_none()
                .px(px(8.))
                .py(px(3.))
                .rounded(px(6.))
                .text_color(p.need)
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .hover(move |d| d.bg(p.needbg))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(act(Act::NextNeed))
                .child(if waiting == 1 {
                    "1 needs you".to_owned()
                } else {
                    format!("{waiting} need you")
                })
        });
        let find = div()
            .id("find")
            .test_support()
            .debug_selector(|| "find".into())
            .flex_none()
            .w(px(180.))
            .px(px(10.))
            .py(px(4.))
            .rounded(px(7.))
            .border_1()
            .border_color(p.edge)
            .text_color(p.ink3)
            .cursor_pointer()
            .hover(move |d| d.bg(p.raised))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(act(Act::Palette))
            .child("Go to or run");
        div()
            .id("header")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .h(px(42.))
            .px(px(12.))
            // Clear of the window buttons.
            .when(lights, |d| d.pl(px(84.)))
            .border_b_1()
            .border_color(p.edge)
            .when(cfg!(target_os = "macos"), |d| {
                d.on_mouse_down(MouseButton::Left, |event, window, _| {
                    if event.click_count == 2 {
                        window.titlebar_double_click();
                    } else {
                        window.start_window_move();
                    }
                })
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .gap(px(6.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .children(
                        crumbs
                            .into_iter()
                            .map(|c| div().text_color(p.ink3).child(format!("{c}  /"))),
                    )
                    .children(
                        here.map(|h| div().truncate().font_weight(FontWeight::MEDIUM).child(h)),
                    ),
            )
            .children(need)
            .child(find)
    }

    /// Counts, the message of the moment and the meters of the focused agent.
    pub(super) fn status_line(&self) -> impl IntoElement + use<> {
        let p = self.palette;
        let replica = replica!(self);
        let status = &self.tray_status;
        let (dot, state) = match (&self.backend, self.connected, &self.refused) {
            (Backend::Demo(_), ..) => (p.ink3, "Demo data"),
            (_, _, Some(_)) => (p.bad, "Refused"),
            (Backend::Failed(_), ..) => (p.bad, "No server"),
            (_, true, _) => (p.ink3, "Connected"),
            _ => (p.needdot, "Connecting"),
        };
        // A dropped connection is retried, but a server that exited stays gone.
        let lost = state == "Connecting" && self.ready;
        let restart = lost.then(|| {
            let keys = self.keymap.shown(Act::Reconnect);
            format!("{keys} restarts the server")
        });
        let agent = self
            .view
            .focused_id(replica)
            .and_then(|id| replica.node(&id))
            .and_then(|n| n.agent());
        let meters = agent.map(|a| {
            let mut parts = vec![a.harness.label.clone()];
            parts.extend(
                a.model
                    .as_ref()
                    .map(|m| label_of(&a.capabilities.models, m)),
            );
            parts.extend(a.mode.as_ref().map(|m| label_of(&a.capabilities.modes, m)));
            if let (Some(used), Some(window)) = (a.usage.context_used, a.usage.context_window) {
                parts.push(format!("{}% context", used * 100 / window.max(1)));
            }
            parts.extend(a.usage.cost_usd.map(|c| format!("${c:.2}")));
            parts.push(a.cwd.rsplit('/').next().unwrap_or_default().to_owned());
            parts.join("  ·  ")
        });
        let total: f64 = replica
            .walk()
            .filter_map(|(_, n)| n.agent()?.usage.cost_usd)
            .sum();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(12.))
            .h(px(24.))
            .px(px(12.))
            .border_t_1()
            .border_color(p.edge)
            .text_size(px(12.))
            .text_color(p.ink2)
            .whitespace_nowrap()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .child(div().size(px(6.)).rounded_full().bg(dot))
                    .child(state),
            )
            .children(restart.map(|r| div().text_color(p.need).child(r)))
            .child(format!("{} running", status.running))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .children(self.toast.as_ref().map(|(text, problem)| {
                        div()
                            .truncate()
                            .text_color(if *problem { p.bad } else { p.ink })
                            .child(text.replace('\n', " "))
                    })),
            )
            .children(meters)
            .when(total > 0., |d| {
                d.child(
                    div()
                        .text_color(p.ink3)
                        .child(format!("all agents ${total:.2}")),
                )
            })
    }

    /// The whole pane, when there is nothing to show in it.
    fn blank(&self) -> Option<Div> {
        let p = self.palette;
        let (title, text) = match &self.backend {
            _ if self.refused.is_some() => (
                "The server refused this app",
                format!(
                    "{}\n\n{} tries again.",
                    self.refused.as_deref().unwrap_or_default(),
                    self.keymap.shown(Act::Reconnect)
                ),
            ),
            Backend::Failed(e) => (
                "Could not reach the server",
                format!("{e}\n\n{} tries again.", self.keymap.shown(Act::Reconnect)),
            ),
            _ if !self.ready => ("Connecting", "Starting the Lim server.".to_owned()),
            _ if !self.view.cols.is_empty() => return None,
            _ if replica!(self).children(None).is_empty() => (
                "Nothing here yet",
                format!(
                    "{} makes a note, {} starts an agent.",
                    self.keymap.shown(Act::NewNote),
                    self.keymap.shown(Act::NewAgent)
                ),
            ),
            _ => (
                "Nothing open",
                format!(
                    "Enter opens the row under the cursor. {} shows what needs you.",
                    self.keymap.shown(Act::NextNeed)
                ),
            ),
        };
        Some(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .p(px(24.))
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(
                    div()
                        .max_w(px(420.))
                        .text_center()
                        .line_height(px(20.))
                        .text_color(p.ink2)
                        .child(text),
                ),
        )
    }

    /// Where a comment being written belongs, so a view can put the field there.
    fn writing(&self) -> Option<&Writing> {
        self.view.writing.as_ref()
    }
}

/// A character key as typed, so that `?` and `<` need no knowledge of the
/// layout; a named key otherwise.
fn key_name(stroke: &Keystroke) -> String {
    match &stroke.key_char {
        Some(c) if c.chars().count() == 1 && c.chars().all(|c| !c.is_whitespace()) => c.clone(),
        _ if stroke.modifiers.shift && stroke.key.len() == 1 => stroke.key.to_uppercase(),
        _ => stroke.key.clone(),
    }
}

/// Notifications through GPUI need an app bundle on macOS.
fn native_notifications() -> bool {
    !cfg!(target_os = "macos") || crate::backend::bundled()
}

/// The notification of an unbundled build on macOS: no buttons, and clicking it
/// does not come back here.
fn script_notification(title: &str, body: &str) {
    // The texts are passed as arguments, never spliced into the script.
    let script = "on run argv\ndisplay notification (item 2 of argv) with title \"Lim\" \
                  subtitle (item 1 of argv)\nend run";
    let child = std::process::Command::new("osascript")
        .args(["-e", script, "--", title, body])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    if let Ok(mut child) = child {
        std::thread::spawn(move || child.wait());
    }
}

fn label_of(choices: &[lim_proto::Choice], id: &str) -> String {
    choices
        .iter()
        .find(|c| c.id == id)
        .map_or_else(|| id.to_owned(), |c| c.label.clone())
}

/// A monochrome Lucide icon beside a label.
pub fn icon(name: IconName, color: Hsla) -> Icon {
    Icon::new(name).size(px(14.)).flex_none().text_color(color)
}

/// The icon for a node of the tree.
pub fn kind_icon(kind: &NodeKind) -> IconName {
    match kind {
        NodeKind::Note => IconName::NotebookText,
        NodeKind::Agent(_) => IconName::Bot,
        kind if kind.is_page() => IconName::Globe,
        NodeKind::File { .. } | NodeKind::Artifact { .. } => IconName::FileCode,
        NodeKind::Widget(_) => IconName::LayoutDashboard,
        NodeKind::Terminal(_) => IconName::SquareTerminal,
    }
}

/// Which minute it is, for [`age`] to be drawn again when it has passed.
fn minute() -> i64 {
    crate::fixture::now().0 / 60_000
}

/// How long ago, as the tree and the inbox show it.
pub fn age(since: Timestamp) -> String {
    let minutes = (crate::fixture::now().0 - since.0).max(0) / 60_000;
    match minutes {
        0..60 => format!("{minutes}m"),
        60..1440 => format!("{}h", minutes / 60),
        _ => format!("{}d", minutes / 1440),
    }
}

pub fn kbd(key: impl Into<SharedString>, p: Palette) -> Div {
    div()
        .flex_none()
        .px(px(5.))
        .text_size(px(12.))
        .line_height(px(16.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(p.ink2)
        .bg(p.surface)
        .border_1()
        .border_b_2()
        .border_color(p.edge)
        .rounded(px(4.))
        .child(key.into())
}

/// ⌘1 to ⌘4 (Ctrl elsewhere) beside a first message.
fn chip_key(name: &str, m: &Modifiers) -> Option<usize> {
    let held = if cfg!(target_os = "macos") {
        m.platform
    } else {
        m.control
    };
    let at: usize = name.parse().ok()?;
    (held && (1..=4).contains(&at)).then(|| at - 1)
}

/// A key and what it does, muted.
pub fn hint(key: impl Into<SharedString>, label: impl Into<SharedString>, p: Palette) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(5.))
        .text_size(px(12.))
        .text_color(p.ink3)
        .child(kbd(key, p))
        .child(label.into())
}

impl Render for App {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A field or terminal that gained focus needs the keyboard from the pages.
        let focused = window.focused(cx);
        if focused != self.focused {
            if focused.as_ref().is_some_and(|f| *f != self.focus) {
                self.pages.borrow().release_keys();
            }
            self.focused = focused;
        }
        // Likewise, what you are now in is no longer unseen.
        // Someone has to be there to see it, and the server to be told.
        if window.is_window_active()
            && self.connected
            && let Some(command) = self.view.look(replica!(self))
        {
            self.backend.send(command);
        }
        // However the focus moved, the tree marks the column you are in.
        if self.view.follow(replica!(self)) {
            self.reveal_row();
        }
        self.keep_view();
        // Ages are in panes that this frame may not draw.
        if std::mem::replace(&mut self.minute, minute()) != minute() {
            let app = cx.entity();
            cx.defer(move |cx| app.update(cx, |_, cx| cx.notify()));
        }
        let tree = self.tree_width(window);
        let strip = f32::from(window.viewport_size().width) - tree;
        let wanted: Vec<f32> = self
            .view
            .cols
            .iter()
            .map(|c| match &self.view.wide {
                Some(w) if w == c => strip,
                _ => column::wanted_width(column_kind(replica!(self), c)),
            })
            .collect();
        self.column_width = scroll::column_width(&wanted, strip);
        let width = self.column_width;
        let p = self.palette;
        let blank = !self.view.dashboard && self.blank().is_some();
        self.arrange_pages(blank, cx);
        let body = if self.view.dashboard {
            self.dashboard(cx).into_any_element()
        } else {
            match self.blank() {
                Some(blank) => blank.into_any_element(),
                None => {
                    let columns: Vec<AnyElement> = (0..self.view.cols.len())
                        .map(|i| self.column_frame(i, width, cx))
                        .collect();
                    div()
                        .id("strip")
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .overflow_x_scroll()
                        .restrict_scroll_to_axis()
                        .track_scroll(&self.strip)
                        .children(columns)
                        .into_any_element()
                }
            }
        };
        let which_key = (!self.view.pending.is_empty() && self.which_key).then(|| self.which_key());
        let overlay = self
            .overlay(window, cx)
            .or_else(|| self.settings_window(cx))
            .or_else(|| self.schedules_window(cx));
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(p.chrome)
            .text_color(p.ink)
            .font_family(SharedString::from(self.config.ui_font.clone()))
            .text_size(px(13.))
            .line_height(px(16.))
            .key_context("Lim")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .capture_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, _, _| {
                let pages = this.pages.borrow();
                if !pages.covers(event.position) {
                    pages.release_keys();
                }
            }))
            .on_action(cx.listener(Self::copy))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.selecting = false),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.selecting = false),
            )
            // First, so that its capture listener runs before any other.
            .child(self.lock_scroll_axis(cx))
            .child(self.header(window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(
                        div()
                            .flex_none()
                            .h_full()
                            .w(px(tree))
                            .child(self.tree_pane()),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .bg(p.surface)
                            .border_l_1()
                            .border_color(p.edge)
                            .child(body)
                            .child(self.tree_edge(cx)),
                    ),
            )
            .child(self.status_pane())
            .children(self.floating_menu(cx))
            .children(which_key)
            .children(overlay)
    }
}

#[cfg(all(test, target_os = "macos"))]
mod bench;
#[cfg(test)]
mod tests;
