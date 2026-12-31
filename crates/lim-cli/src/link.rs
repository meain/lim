//! A client that blocks until the server has said what is waited for.

use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use lim_client::{Client, Endpoint, LocalServer, Update};
use lim_proto::*;

use crate::args::Args;

const REPLY_TIMEOUT: Duration = Duration::from_secs(30);
/// Between one turn and the queued next one the agent is briefly idle, for as
/// long as it takes to snapshot the working directory.
const DROPPED_AFTER: Duration = Duration::from_secs(10);

pub struct Link {
    client: Client,
    wake: Receiver<()>,
}

/// How a turn that was waited for stands.
pub enum Outcome {
    Done,
    /// A permission or a question.
    Waiting(Ask),
}

impl Link {
    /// Connects, starting the server if none is running, and waits for the tree.
    pub fn open(args: &Args) -> Result<Self, String> {
        let data_dir = match &args.data_dir {
            Some(dir) => dir.clone(),
            None => lim_client::default_data_dir().ok_or("there is no home directory")?,
        };
        let port = args.port.unwrap_or(lim_client::DEFAULT_ADDRESS.port());
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        lim_client::ensure_server(&LocalServer {
            binary: args.server_bin.clone().unwrap_or_else(find_server),
            args: vec![
                "--data-dir".into(),
                data_dir.to_string_lossy().into_owned(),
                "--port".into(),
                port.to_string(),
            ],
            // This shell's environment is the one to run agents in.
            env: Vec::new(),
            address,
        })
        .map_err(|e| e.message)?;
        let endpoint = Endpoint {
            url: format!("ws://{address}"),
            token: lim_client::read_token(&data_dir).map_err(|e| e.message)?,
            client: "cli".into(),
        };
        let (woken, wake) = channel();
        let client = Client::connect(
            endpoint,
            Box::new(move || {
                let _ = woken.send(());
            }),
        )
        .map_err(|e| e.message)?;
        let mut link = Self { client, wake };
        link.until("the tree", |updates, _| {
            updates.contains(&Update::Reset).then_some(())
        })?;
        Ok(link)
    }

    pub fn replica(&self) -> &lim_client::Replica {
        self.client.replica()
    }

    /// Takes what has arrived, waiting up to `patience` for something.
    fn step(&mut self, patience: Duration) -> Result<Vec<Update>, String> {
        let _ = self.wake.recv_timeout(patience);
        let updates = self.client.poll();
        for update in &updates {
            match update {
                Update::Refused { error } => return Err(error.message.clone()),
                Update::Disconnected => return Err("lost the server".into()),
                _ => {}
            }
        }
        Ok(updates)
    }

    fn until<T>(
        &mut self,
        what: &str,
        mut check: impl FnMut(&[Update], &Client) -> Option<T>,
    ) -> Result<T, String> {
        let deadline = Instant::now() + REPLY_TIMEOUT;
        loop {
            let updates = self.step(Duration::from_millis(100))?;
            if let Some(found) = check(&updates, &self.client) {
                return Ok(found);
            }
            if Instant::now() > deadline {
                return Err(format!("the server did not send {what}"));
            }
        }
    }

    /// Waits up to `patience` for `check` to find something in the tree.
    pub fn wait_for<T>(
        &mut self,
        patience: Duration,
        what: &str,
        check: impl Fn(&lim_client::Replica) -> Option<T>,
    ) -> Result<T, String> {
        let deadline = Instant::now() + patience;
        loop {
            if let Some(found) = check(self.replica()) {
                return Ok(found);
            }
            if Instant::now() > deadline {
                return Err(format!("the server did not send {what}"));
            }
            self.step(Duration::from_millis(100))?;
        }
    }

    /// Sends a command and returns the node it made.
    pub fn run(&mut self, command: Command) -> Result<Option<NodeId>, String> {
        let id = self.client.send(command);
        self.until("a reply", |updates, _| {
            updates.iter().find_map(|u| match u {
                Update::Done { command, created } if *command == id => Some(Ok(created.clone())),
                Update::Failed { command, error } if *command == id => {
                    Some(Err(error.message.clone()))
                }
                _ => None,
            })
        })?
    }

    pub fn create(&mut self, parent: Option<NodeId>, node: NewNode) -> Result<NodeId, String> {
        self.run(Command::AddNode {
            parent,
            index: None,
            title: String::new(),
            node,
        })?
        .ok_or_else(|| "the server made no node".into())
    }

    /// Loads a node's content and follows it.
    pub fn load(&mut self, node: &NodeId) -> Result<(), String> {
        self.client.subscribe(node.clone());
        self.until("the node", |_, client| {
            client.replica().content(node).map(|_| ())
        })
    }

    /// The node `name` means: an id, the start of one, or a title.
    pub fn node(&self, name: &str) -> Result<NodeId, String> {
        let nodes: Vec<_> = self.replica().walk().map(|(_, node)| node).collect();
        if let Some(node) = nodes.iter().find(|n| n.id.as_str() == name) {
            return Ok(node.id.clone());
        }
        let lower = name.to_lowercase();
        let matches: [&dyn Fn(&Node) -> bool; 3] = [
            &|n| n.id.as_str().starts_with(name),
            &|n| n.title == name,
            &|n| n.title.to_lowercase() == lower,
        ];
        for is in matches {
            let found: Vec<_> = nodes.iter().filter(|n| !name.is_empty() && is(n)).collect();
            match found.as_slice() {
                [] => {}
                [node] => return Ok(node.id.clone()),
                many => {
                    let list: Vec<_> = many
                        .iter()
                        .map(|n| format!("  {}  {}", n.id, n.title))
                        .collect();
                    return Err(format!("{name} matches several:\n{}", list.join("\n")));
                }
            }
        }
        Err(format!("there is no node {name}"))
    }

    /// The schedule `name` means, as [`Link::node`] reads a name.
    pub fn schedule(&self, name: &str) -> Result<Schedule, String> {
        let all = self.replica().schedules();
        if let Some(found) = all.iter().find(|s| s.id.as_str() == name) {
            return Ok(found.clone());
        }
        let lower = name.to_lowercase();
        let matches: [&dyn Fn(&Schedule) -> bool; 3] = [
            &|s| s.id.as_str().starts_with(name),
            &|s| s.title == name,
            &|s| s.title.to_lowercase() == lower,
        ];
        for is in matches {
            let found: Vec<_> = all.iter().filter(|s| !name.is_empty() && is(s)).collect();
            match found.as_slice() {
                [] => {}
                [schedule] => return Ok((*schedule).clone()),
                many => {
                    let list: Vec<_> = many
                        .iter()
                        .map(|s| format!("  {}  {}", s.id, s.title))
                        .collect();
                    return Err(format!("{name} matches several:\n{}", list.join("\n")));
                }
            }
        }
        Err(format!("there is no schedule {name}"))
    }

    pub fn agent(&self, name: &str) -> Result<NodeId, String> {
        let id = self.node(name)?;
        match self.replica().node(&id).and_then(Node::agent) {
            Some(_) => Ok(id),
            None => Err(format!("{name} is not an agent")),
        }
    }

    /// What waits for an answer: by its id, or by the agent asking.
    pub fn ask(&self, name: &str) -> Result<Ask, String> {
        let asks = self.replica().asks();
        let by_id: Vec<_> = asks
            .iter()
            .filter(|a| !name.is_empty() && a.id.as_str().starts_with(name))
            .collect();
        match by_id.as_slice() {
            [ask] => return Ok((*ask).clone()),
            [] => {}
            _ => return Err(format!("{name} matches several asks")),
        }
        let node = self.node(name)?;
        self.replica()
            .ask_of(&node)
            .cloned()
            .ok_or_else(|| format!("{name} is not asking anything"))
    }

    /// The turn of the newest prompt in the loaded transcript.
    pub fn last_prompt(&self, node: &NodeId) -> Option<TurnId> {
        self.replica().items(node).iter().rev().find_map(|item| {
            matches!(
                item.body,
                ItemBody::Message {
                    role: Role::User,
                    ..
                }
            )
            .then(|| item.turn.clone())?
        })
    }

    /// The turn that `text`, just sent, will run as.
    pub fn prompt_turn(&self, node: &NodeId, text: &str) -> Option<TurnId> {
        self.replica().items(node).iter().rev().find_map(|item| {
            matches!(&item.body, ItemBody::Message { role: Role::User, text: t } if t == text)
                .then(|| item.turn.clone())?
        })
    }

    /// Waits until `turn` ends, or the agent is idle if there is none, or it
    /// asks for something.
    pub fn follow(&mut self, node: &NodeId, turn: Option<&TurnId>) -> Result<Outcome, String> {
        let mut idle_since = None;
        loop {
            let replica = self.replica();
            let status = replica
                .node(node)
                .and_then(Node::agent)
                .map(|a| a.status.clone())
                .ok_or("the agent was removed")?;
            if let Some(ask) = replica.ask_of(node) {
                return Ok(Outcome::Waiting(ask.clone()));
            }
            let started = turn.and_then(|id| {
                let turns = replica.content(node)?.turns();
                turns.iter().find(|t| t.id == *id)
            });
            let ended = started.is_some_and(|t| t.ended_at.is_some());
            match status {
                AgentStatus::Failed { error } if ended || started.is_none() => return Err(error),
                AgentStatus::Interrupted => return Err("the agent was interrupted".into()),
                _ if ended => return Ok(Outcome::Done),
                AgentStatus::Idle if turn.is_none() => return Ok(Outcome::Done),
                // Its turn has not begun and nothing else is running.
                AgentStatus::Idle if started.is_none() => {
                    let since = *idle_since.get_or_insert_with(Instant::now);
                    if since.elapsed() > DROPPED_AFTER {
                        return Err("the prompt was dropped before it ran".into());
                    }
                }
                _ => idle_since = None,
            }
            self.step(Duration::from_millis(100))?;
        }
    }
}

/// The id of the option `given` means: its number, id or label.
pub fn option(ask: &Ask, given: &str) -> Result<String, String> {
    let options: Vec<(&str, &str)> = match &ask.kind {
        AskKind::Permission { options, .. } => options
            .iter()
            .map(|o| (o.id.as_str(), o.label.as_str()))
            .collect(),
        AskKind::Question { options, .. } => options
            .iter()
            .map(|o| (o.id.as_str(), o.label.as_str()))
            .collect(),
    };
    options
        .iter()
        .find(|(id, label)| *id == given || label.eq_ignore_ascii_case(given))
        .or_else(|| {
            let number: usize = given.parse().ok()?;
            options.get(number.checked_sub(1)?)
        })
        .map(|(id, _)| (*id).to_owned())
        .ok_or_else(|| format!("there is no option {given}"))
}

/// The server beside this program, as in the app's bundle, else the one in
/// `PATH`.
fn find_server() -> PathBuf {
    std::env::current_exe()
        // Followed, as this program is usually run through a link.
        .and_then(|exe| exe.canonicalize())
        .ok()
        .map(|exe| exe.with_file_name("lim-server"))
        .filter(|server| server.is_file())
        .unwrap_or_else(|| "lim-server".into())
}
