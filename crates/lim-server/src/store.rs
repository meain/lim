//! SQLite: the event log, and projections updated in the same transaction.

use std::path::Path;

use lim_core::Replica;
use lim_proto::*;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::{Side, content_node, subtree};

/// Bumped with a migration in [`Store::open`].
const SCHEMA_VERSION: i64 = 1;
pub(crate) const PAGE: u32 = 100;

const SCHEMA: &str = "
CREATE TABLE events(seq INTEGER PRIMARY KEY, at INTEGER NOT NULL, v INTEGER NOT NULL,
    command TEXT, node TEXT, payload TEXT NOT NULL);
CREATE TABLE commands(id TEXT PRIMARY KEY, result TEXT NOT NULL);
CREATE TABLE nodes(id TEXT PRIMARY KEY, parent TEXT, pos INTEGER NOT NULL, json TEXT NOT NULL);
CREATE TABLE asks(ord INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT UNIQUE, json TEXT NOT NULL);
CREATE TABLE schedules(id TEXT PRIMARY KEY, json TEXT NOT NULL);
CREATE TABLE items(ord INTEGER PRIMARY KEY AUTOINCREMENT, node TEXT NOT NULL,
    id TEXT UNIQUE, json TEXT NOT NULL);
CREATE INDEX items_node ON items(node, ord);
CREATE TABLE notes(node TEXT, revision INTEGER, markdown TEXT NOT NULL,
    PRIMARY KEY(node, revision));
CREATE TABLE comments(ord INTEGER PRIMARY KEY AUTOINCREMENT, node TEXT NOT NULL,
    id TEXT UNIQUE, to_agent TEXT, delivered INTEGER NOT NULL DEFAULT 0, json TEXT NOT NULL);
CREATE TABLE turns(ord INTEGER PRIMARY KEY AUTOINCREMENT, node TEXT NOT NULL,
    id TEXT UNIQUE, start_tree TEXT, end_tree TEXT, json TEXT NOT NULL);
CREATE TABLE reviews(node TEXT PRIMARY KEY, json TEXT NOT NULL);
CREATE TABLE review_cache(hash TEXT PRIMARY KEY, json TEXT NOT NULL);
CREATE TABLE agents(node TEXT PRIMARY KEY, session TEXT, review_base TEXT, decided TEXT);
";

pub(crate) struct Store {
    pub(crate) db: Connection,
}

pub(crate) fn json<T: Serialize>(value: &T) -> rusqlite::Result<String> {
    serde_json::to_string(value).map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))
}

pub(crate) fn parse<T: DeserializeOwned>(text: String) -> rusqlite::Result<T> {
    serde_json::from_str(&text).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
    })
}

fn all<T: DeserializeOwned>(
    db: &Connection,
    sql: &str,
    args: impl rusqlite::Params,
) -> rusqlite::Result<Vec<T>> {
    let mut statement = db.prepare(sql)?;
    let rows = statement.query_map(args, |r| parse(r.get(0)?))?;
    rows.collect()
}

fn one<T: DeserializeOwned>(
    db: &Connection,
    sql: &str,
    args: impl rusqlite::Params,
) -> rusqlite::Result<Option<T>> {
    db.query_row(sql, args, |r| parse(r.get(0)?)).optional()
}

impl Store {
    pub(crate) fn open(data_dir: &Path) -> Result<Self, Box<dyn std::error::Error>> {
        let db = Connection::open(data_dir.join("lim.db"))?;
        db.pragma_update(None, "journal_mode", "wal")?;
        db.pragma_update(None, "synchronous", "normal")?;
        let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        match version {
            0 => db.execute_batch(&format!(
                "BEGIN; {SCHEMA} PRAGMA user_version = {SCHEMA_VERSION}; COMMIT;"
            ))?,
            SCHEMA_VERSION => {}
            v => return Err(format!("the database has schema {v}, newer than this server").into()),
        }
        // Added since version 1. Additions an older server can ignore do not
        // move the version, so that it can still open the database.
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT);
             CREATE TABLE IF NOT EXISTS changes(node TEXT PRIMARY KEY, json TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS viewed(node TEXT NOT NULL, path TEXT NOT NULL,
                 hash TEXT NOT NULL, PRIMARY KEY(node, path));
             CREATE TABLE IF NOT EXISTS slash_commands(harness TEXT NOT NULL, cwd TEXT NOT NULL,
                 json TEXT NOT NULL, PRIMARY KEY(harness, cwd));
             UPDATE comments SET json =
                     json_set(json, '$.sent', json('true'), '$.delivery', 'delivered')
                 WHERE delivered = 1 AND json_extract(json, '$.delivery') IS NULL;
             UPDATE comments SET json = json_set(json, '$.to', to_agent)
                 WHERE to_agent IS NOT NULL AND json_extract(json, '$.to') IS NULL;",
        )?;
        // Tasks are notes now; a ticked one keeps that as its mark. Events are
        // rewritten too, since a client catching up is sent them again.
        db.execute_batch(
            "BEGIN;
             UPDATE nodes SET json = json_set(json, '$.mark',
                     json_set(coalesce(json_extract(json, '$.mark'), '{}'), '$.emoji', '\u{2705}'))
                 WHERE json_extract(json, '$.kind.type') = 'task'
                 AND json_extract(json, '$.kind.done') AND json_extract(json, '$.mark.emoji') IS NULL;
             UPDATE nodes SET json = json_set(json_remove(json, '$.kind.done'), '$.kind.type', 'note')
                 WHERE json_extract(json, '$.kind.type') = 'task';
             UPDATE events SET payload =
                     json_set(json_remove(payload, '$.node.kind.done'), '$.node.kind.type', 'note')
                 WHERE node IS NULL AND json_extract(payload, '$.node.kind.type') = 'task';
             COMMIT;",
        )?;
        // A finished turn no longer asks for a review. The events that opened one
        // keep their place, so that a client catching up misses no number.
        db.execute_batch(
            "BEGIN;
             DELETE FROM asks WHERE json_extract(json, '$.kind.type') = 'review';
             UPDATE events SET payload = json_object('type', 'ask_resolved',
                     'ask', json_extract(payload, '$.ask.id'), 'answer', NULL,
                     'by', json_object('type', 'system'))
                 WHERE node IS NULL AND json_extract(payload, '$.ask.kind.type') = 'review';
             COMMIT;",
        )?;
        let titled: bool = db.query_row(
            "SELECT COUNT(*) > 0 FROM pragma_table_info('agents') WHERE name = 'auto_title'",
            [],
            |r| r.get(0),
        )?;
        if !titled {
            db.execute_batch("ALTER TABLE agents ADD COLUMN auto_title TEXT")?;
        }
        Ok(Self { db })
    }

    /// The tree, inbox and schedules.
    pub(crate) fn load(&mut self) -> rusqlite::Result<Replica> {
        let seq: i64 = self
            .db
            .query_row("SELECT COALESCE(MAX(seq), 0) FROM events", [], |r| r.get(0))?;
        let nodes: Vec<Node> = all(&self.db, "SELECT json FROM nodes ORDER BY pos", [])?;
        // Parents first, as a snapshot requires; siblings stay in `pos` order.
        let mut children = std::collections::HashMap::<Option<NodeId>, Vec<Node>>::new();
        for node in nodes {
            children.entry(node.parent.clone()).or_default().push(node);
        }
        let mut ordered = Vec::new();
        let mut stack: Vec<Node> = children.remove(&None).unwrap_or_default();
        stack.reverse();
        while let Some(node) = stack.pop() {
            let mut kids = children.remove(&Some(node.id.clone())).unwrap_or_default();
            kids.reverse();
            stack.extend(kids);
            ordered.push(node);
        }
        Ok(Replica::from_snapshot(Snapshot {
            seq: Seq(seq as u64),
            nodes: ordered,
            asks: all(&self.db, "SELECT json FROM asks ORDER BY ord", [])?,
            schedules: all(&self.db, "SELECT json FROM schedules ORDER BY rowid", [])?,
            harnesses: Vec::new(),
            start_options: one(
                &self.db,
                "SELECT value FROM meta WHERE key = 'start_options'",
                [],
            )?
            .unwrap_or_default(),
            details: Vec::new(),
        }))
    }

    pub(crate) fn write(
        &mut self,
        replica: &mut Replica,
        at: Timestamp,
        command: Option<&CommandId>,
        events: Vec<Event>,
        side: Vec<Side>,
    ) -> rusqlite::Result<Vec<Envelope>> {
        let tx = self.db.transaction()?;
        let mut envelopes = Vec::with_capacity(events.len());
        for event in events {
            let seq = replica.seq().0 + 1;
            let mut envelope = Envelope::new(Some(Seq(seq)), at, event);
            envelope.command = command.cloned();
            tx.execute(
                "INSERT INTO events(seq, at, v, command, node, payload) VALUES(?,?,?,?,?,?)",
                params![
                    seq as i64,
                    at.0,
                    envelope.v,
                    command.map(CommandId::as_str),
                    content_node(&envelope.event).map(NodeId::as_str),
                    json(&envelope.event)?
                ],
            )?;
            project(&tx, replica, &envelope)?;
            envelopes.push(envelope);
        }
        for write in side {
            write(&tx)?;
        }
        tx.commit()?;
        Ok(envelopes)
    }

    /// Events every client gets, after `seq`. `None` if a snapshot is cheaper
    /// or `seq` is not in this log.
    pub(crate) fn tail(&self, seq: Seq, head: Seq) -> rusqlite::Result<Option<Vec<Envelope>>> {
        if seq > head || head.0 - seq.0 > 5_000 {
            return Ok(None);
        }
        let mut statement = self.db.prepare(
            "SELECT seq, at, v, command, payload FROM events
             WHERE seq > ? AND node IS NULL ORDER BY seq",
        )?;
        let rows = statement.query_map([seq.0 as i64], |r| {
            Ok(Envelope {
                seq: Some(Seq(r.get::<_, i64>(0)? as u64)),
                at: Timestamp(r.get(1)?),
                v: r.get(2)?,
                command: r.get::<_, Option<String>>(3)?.map(CommandId::new),
                event: parse(r.get(4)?)?,
            })
        })?;
        rows.collect::<rusqlite::Result<_>>().map(Some)
    }

    pub(crate) fn command_result(
        &self,
        id: &CommandId,
    ) -> rusqlite::Result<Option<Result<Option<NodeId>, Error>>> {
        one(
            &self.db,
            "SELECT result FROM commands WHERE id = ?",
            [id.as_str()],
        )
    }

    pub(crate) fn detail(&self, node: &NodeId) -> rusqlite::Result<NodeDetail> {
        let (items, more_before) = self.page(node, None, PAGE)?;
        let id = [node.as_str()];
        Ok(NodeDetail {
            node: node.clone(),
            items,
            more_before,
            note: self.note(node)?,
            comments: self.comments(node)?,
            turns: all(
                &self.db,
                "SELECT json FROM turns WHERE node = ? ORDER BY ord",
                id,
            )?,
            review: self.review(node)?,
            changes: self.changes(node)?,
            viewed: self.viewed(node)?,
        })
    }

    /// Up to `limit` items older than `before`, oldest first, and whether there
    /// are more.
    pub(crate) fn page(
        &self,
        node: &NodeId,
        before: Option<&ItemId>,
        limit: u32,
    ) -> rusqlite::Result<(Vec<Item>, bool)> {
        let before: i64 = match before {
            None => i64::MAX,
            Some(item) => self
                .db
                .query_row(
                    "SELECT ord FROM items WHERE id = ? AND node = ?",
                    [item.as_str(), node.as_str()],
                    |r| r.get(0),
                )
                .optional()?
                .unwrap_or(0),
        };
        let mut items: Vec<Item> = all(
            &self.db,
            "SELECT json FROM items WHERE node = ? AND ord < ? ORDER BY ord DESC LIMIT ?",
            params![node.as_str(), before, limit + 1],
        )?;
        let more = items.len() > limit as usize;
        items.truncate(limit as usize);
        items.reverse();
        Ok((items, more))
    }

    pub(crate) fn items(&self, node: &NodeId) -> rusqlite::Result<Vec<Item>> {
        all(
            &self.db,
            "SELECT json FROM items WHERE node = ? ORDER BY ord",
            [node.as_str()],
        )
    }

    pub(crate) fn item(&self, id: &ItemId) -> rusqlite::Result<Option<Item>> {
        one(
            &self.db,
            "SELECT json FROM items WHERE id = ?",
            [id.as_str()],
        )
    }

    pub(crate) fn note(&self, node: &NodeId) -> rusqlite::Result<Option<NoteDoc>> {
        self.db
            .query_row(
                "SELECT revision, markdown FROM notes WHERE node = ?
                 ORDER BY revision DESC LIMIT 1",
                [node.as_str()],
                |r| {
                    Ok(NoteDoc {
                        revision: r.get::<_, i64>(0)? as u64,
                        markdown: r.get(1)?,
                    })
                },
            )
            .optional()
    }

    pub(crate) fn note_at(&self, node: &NodeId, revision: u64) -> rusqlite::Result<Option<String>> {
        self.db
            .query_row(
                "SELECT markdown FROM notes WHERE node = ? AND revision = ?",
                params![node.as_str(), revision as i64],
                |r| r.get(0),
            )
            .optional()
    }

    pub(crate) fn comments(&self, node: &NodeId) -> rusqlite::Result<Vec<Comment>> {
        all(
            &self.db,
            "SELECT json FROM comments WHERE node = ? ORDER BY ord",
            [node.as_str()],
        )
    }

    /// The comments on a node that nothing is carrying to an agent.
    pub(crate) fn drafts(&self, node: &NodeId) -> rusqlite::Result<Vec<Comment>> {
        let mut comments = self.comments(node)?;
        comments.retain(|c| c.delivery == Delivery::Draft);
        Ok(comments)
    }

    /// The comments waiting in some agent's queue, with the nodes they are on.
    pub(crate) fn queued_comments(&self) -> rusqlite::Result<Vec<(NodeId, CommentId)>> {
        let mut statement = self.db.prepare(
            "SELECT node, id FROM comments
             WHERE json_extract(json, '$.delivery') = 'queued' ORDER BY ord",
        )?;
        let rows = statement.query_map([], |r| {
            let (node, id) = (r.get::<_, String>(0)?, r.get::<_, String>(1)?);
            Ok((NodeId::new(node), CommentId::new(id)))
        })?;
        rows.collect()
    }

    /// Whether a turn of `agent` has had the comment in its prompt.
    pub(crate) fn has_received(&self, id: &CommentId, agent: &NodeId) -> rusqlite::Result<bool> {
        Ok(self.delivered_to(id, agent)?.is_some())
    }

    pub(crate) fn comment_node(&self, id: &CommentId) -> rusqlite::Result<Option<NodeId>> {
        let node: Option<String> = self
            .db
            .query_row(
                "SELECT node FROM comments WHERE id = ?",
                [id.as_str()],
                |r| r.get(0),
            )
            .optional()?;
        Ok(node.map(NodeId::new))
    }

    pub(crate) fn comment_target(&self, id: &CommentId) -> rusqlite::Result<Option<NodeId>> {
        let to: Option<Option<String>> = self
            .db
            .query_row(
                "SELECT to_agent FROM comments WHERE id = ?",
                [id.as_str()],
                |r| r.get(0),
            )
            .optional()?;
        Ok(to.flatten().map(NodeId::new))
    }

    /// The node a comment is on, if the comment was sent to `agent`.
    pub(crate) fn delivered_to(
        &self,
        id: &CommentId,
        agent: &NodeId,
    ) -> rusqlite::Result<Option<NodeId>> {
        let node: Option<String> = self
            .db
            .query_row(
                "SELECT node FROM comments WHERE id = ? AND to_agent = ? AND delivered = 1",
                [id.as_str(), agent.as_str()],
                |r| r.get(0),
            )
            .optional()?;
        Ok(node.map(NodeId::new))
    }

    pub(crate) fn turns(&self, node: &NodeId) -> rusqlite::Result<Vec<TurnRow>> {
        let mut statement = self
            .db
            .prepare("SELECT start_tree, end_tree, json FROM turns WHERE node = ? ORDER BY ord")?;
        let rows = statement.query_map([node.as_str()], |r| {
            Ok(TurnRow {
                start_tree: r.get(0)?,
                end_tree: r.get(1)?,
                turn: parse(r.get(2)?)?,
            })
        })?;
        rows.collect()
    }

    pub(crate) fn review(&self, node: &NodeId) -> rusqlite::Result<Option<ReviewState>> {
        one(
            &self.db,
            "SELECT json FROM reviews WHERE node = ?",
            [node.as_str()],
        )
    }

    pub(crate) fn changes(&self, node: &NodeId) -> rusqlite::Result<Option<Changes>> {
        one(
            &self.db,
            "SELECT json FROM changes WHERE node = ?",
            [node.as_str()],
        )
    }

    fn viewed(&self, node: &NodeId) -> rusqlite::Result<Vec<Viewed>> {
        let mut statement = self
            .db
            .prepare("SELECT path, hash FROM viewed WHERE node = ? ORDER BY path")?;
        let rows = statement.query_map([node.as_str()], |r| {
            Ok(Viewed {
                path: r.get(0)?,
                hash: r.get(1)?,
            })
        })?;
        rows.collect()
    }

    /// Reviews that were being written when the server stopped.
    pub(crate) fn generating(&self) -> rusqlite::Result<Vec<NodeId>> {
        let mut statement = self.db.prepare("SELECT node, json FROM reviews")?;
        let rows = statement.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, parse::<ReviewState>(r.get(1)?)?))
        })?;
        let mut nodes = Vec::new();
        for row in rows {
            let (node, review) = row?;
            if review.progress == ReviewProgress::Generating {
                nodes.push(NodeId::new(node));
            }
        }
        Ok(nodes)
    }

    pub(crate) fn cached_review(&self, hash: &str) -> rusqlite::Result<Option<ReviewDoc>> {
        one(
            &self.db,
            "SELECT json FROM review_cache WHERE hash = ?",
            [hash],
        )
    }

    /// The `/` commands a harness last had in a directory.
    pub(crate) fn slash_commands(
        &self,
        harness: &str,
        cwd: &str,
    ) -> rusqlite::Result<Vec<SlashCommand>> {
        let sql = "SELECT json FROM slash_commands WHERE harness = ? AND cwd = ?";
        Ok(one(&self.db, sql, [harness, cwd])?.unwrap_or_default())
    }

    pub(crate) fn save_slash_commands(
        &self,
        harness: &str,
        cwd: &str,
        commands: &[SlashCommand],
    ) -> rusqlite::Result<()> {
        self.db.execute(
            "INSERT OR REPLACE INTO slash_commands(harness, cwd, json) VALUES (?, ?, ?)",
            [harness, cwd, &json(&commands)?],
        )?;
        Ok(())
    }

    pub(crate) fn agent(&self, node: &NodeId) -> rusqlite::Result<AgentRow> {
        let row = self
            .db
            .query_row(
                "SELECT session, review_base, decided, auto_title
                 FROM agents WHERE node = ?",
                [node.as_str()],
                |r| {
                    Ok(AgentRow {
                        session: r.get(0)?,
                        review_base: r.get(1)?,
                        decided: r.get(2)?,
                        auto_title: r.get(3)?,
                    })
                },
            )
            .optional()?;
        Ok(row.unwrap_or_default())
    }
}

pub(crate) struct TurnRow {
    pub(crate) turn: Turn,
    pub(crate) start_tree: Option<String>,
    pub(crate) end_tree: Option<String>,
}

#[derive(Default)]
pub(crate) struct AgentRow {
    pub(crate) session: Option<String>,
    pub(crate) review_base: Option<String>,
    /// The end tree of the last accept or send back.
    pub(crate) decided: Option<String>,
    /// The name Lim gave the node. The agent's title replaces it only while the
    /// node still has it.
    pub(crate) auto_title: Option<String>,
}

/// Sets one column of an agent's private row.
pub(crate) fn set_agent(node: &NodeId, column: &'static str, value: String) -> Side {
    let node = node.clone();
    Box::new(move |db| {
        db.execute(
            &format!(
                "INSERT INTO agents(node, {column}) VALUES(?1, ?2)
                 ON CONFLICT(node) DO UPDATE SET {column} = ?2"
            ),
            params![node.as_str(), value],
        )?;
        Ok(())
    })
}

fn save_node(db: &Connection, replica: &Replica, id: &NodeId) -> rusqlite::Result<()> {
    if let Some(node) = replica.node(id) {
        let pos = replica
            .children(node.parent.as_ref())
            .iter()
            .position(|n| n == id);
        db.execute(
            "INSERT OR REPLACE INTO nodes(id, parent, pos, json) VALUES(?,?,?,?)",
            params![
                id.as_str(),
                node.parent.as_ref().map(NodeId::as_str),
                pos.unwrap_or(0) as i64,
                json(node)?
            ],
        )?;
    }
    Ok(())
}

fn save_siblings(
    db: &Connection,
    replica: &Replica,
    parent: Option<&NodeId>,
) -> rusqlite::Result<()> {
    for id in replica.children(parent) {
        save_node(db, replica, id)?;
    }
    Ok(())
}

fn parent_of(replica: &Replica, id: &NodeId) -> Option<NodeId> {
    replica.node(id).and_then(|n| n.parent.clone())
}

fn save_comment(
    db: &Connection,
    node: &NodeId,
    id: &CommentId,
    change: impl FnOnce(&mut Comment),
) -> rusqlite::Result<()> {
    let found: Option<Comment> = one(
        db,
        "SELECT json FROM comments WHERE id = ? AND node = ?",
        [id.as_str(), node.as_str()],
    )?;
    if let Some(mut comment) = found {
        change(&mut comment);
        db.execute(
            "UPDATE comments SET json = ? WHERE id = ?",
            params![json(&comment)?, id.as_str()],
        )?;
    }
    Ok(())
}

fn save_review(db: &Connection, node: &NodeId, review: &ReviewState) -> rusqlite::Result<()> {
    db.execute(
        "INSERT OR REPLACE INTO reviews(node, json) VALUES(?,?)",
        params![node.as_str(), json(review)?],
    )?;
    Ok(())
}

/// Applies one event to the replica and the projection tables.
fn project(db: &Connection, replica: &mut Replica, envelope: &Envelope) -> rusqlite::Result<()> {
    let removed = match &envelope.event {
        Event::NodeRemoved { node } => Some((parent_of(replica, node), subtree(replica, node))),
        _ => None,
    };
    let old_parent = match &envelope.event {
        Event::NodeMoved { node, .. } => Some(parent_of(replica, node)),
        _ => None,
    };
    replica.apply(envelope);
    if let Some(node) = content_node(&envelope.event) {
        replica.unload(node);
    }
    match &envelope.event {
        Event::NodeAdded { node, .. } => save_siblings(db, replica, node.parent.as_ref())?,
        Event::NodeMoved { node, .. } => {
            if let Some(old) = &old_parent {
                save_siblings(db, replica, old.as_ref())?;
            }
            save_siblings(db, replica, parent_of(replica, node).as_ref())?;
        }
        Event::NodeRemoved { .. } => {
            let (parent, gone) = removed.expect("computed above");
            for id in gone {
                for table in [
                    "items", "notes", "comments", "turns", "reviews", "agents", "changes",
                    "viewed", "nodes",
                ] {
                    let key = if table == "nodes" { "id" } else { "node" };
                    db.execute(
                        &format!("DELETE FROM {table} WHERE {key} = ?"),
                        [id.as_str()],
                    )?;
                }
                db.execute(
                    "DELETE FROM asks WHERE json_extract(json, '$.agent') = ?",
                    [id.as_str()],
                )?;
            }
            save_siblings(db, replica, parent.as_ref())?;
        }
        Event::NodeRenamed { node, .. }
        | Event::NodePinned { node, .. }
        | Event::NodeMarked { node, .. }
        | Event::NodeArchived { node, .. }
        | Event::WidgetUpdated { node, .. }
        | Event::TerminalStatusChanged { node, .. }
        | Event::AgentStatusChanged { node, .. }
        | Event::AgentStepped { node, .. }
        | Event::AgentSeen { node, .. }
        | Event::AgentConfigured { node, .. }
        | Event::UsageUpdated { node, .. }
        | Event::JobChanged { node, .. } => save_node(db, replica, node)?,
        Event::AskOpened { ask } => {
            db.execute(
                "INSERT INTO asks(id, json) VALUES(?1, ?2)
                 ON CONFLICT(id) DO UPDATE SET json = ?2",
                params![ask.id.as_str(), json(ask)?],
            )?;
        }
        Event::AskResolved { ask, .. } => {
            db.execute("DELETE FROM asks WHERE id = ?", [ask.as_str()])?;
        }
        Event::ScheduleSaved { schedule } => {
            db.execute(
                "INSERT INTO schedules(id, json) VALUES(?1, ?2)
                 ON CONFLICT(id) DO UPDATE SET json = ?2",
                params![schedule.id.as_str(), json(schedule)?],
            )?;
        }
        Event::ScheduleRemoved { schedule } => {
            db.execute("DELETE FROM schedules WHERE id = ?", [schedule.as_str()])?;
        }
        Event::ItemAdded { node, item } | Event::ItemUpdated { node, item } => {
            db.execute(
                "INSERT INTO items(node, id, json) VALUES(?1, ?2, ?3)
                 ON CONFLICT(id) DO UPDATE SET json = ?3",
                params![node.as_str(), item.id.as_str(), json(item)?],
            )?;
        }
        Event::NoteRevised { node, note, .. } => {
            db.execute(
                "INSERT OR REPLACE INTO notes(node, revision, markdown) VALUES(?,?,?)",
                params![node.as_str(), note.revision as i64, note.markdown],
            )?;
        }
        Event::CommentAdded { comment } => {
            // A thread an agent starts is one it already has.
            db.execute(
                "INSERT INTO comments(node, id, json, to_agent, delivered)
                 VALUES(?1, ?2, ?3, ?4, ?5) ON CONFLICT(id) DO UPDATE SET json = ?3",
                params![
                    comment.node.as_str(),
                    comment.id.as_str(),
                    json(comment)?,
                    comment.to.as_ref().map(NodeId::as_str),
                    comment.delivery == Delivery::Delivered
                ],
            )?;
        }
        Event::CommentReplied {
            node,
            comment,
            reply,
        } => save_comment(db, node, comment, |c| c.replies.push(reply.clone()))?,
        Event::CommentResolved { node, comment, by } => save_comment(db, node, comment, |c| {
            c.resolved = true;
            c.resolved_by = Some(by.clone());
        })?,
        Event::CommentReopened { node, comment } => save_comment(db, node, comment, |c| {
            c.resolved = false;
            c.resolved_by = None;
        })?,
        Event::TurnStarted { node, turn } => {
            db.execute(
                "INSERT INTO turns(node, id, json) VALUES(?1, ?2, ?3)
                 ON CONFLICT(id) DO UPDATE SET json = ?3",
                params![node.as_str(), turn.id.as_str(), json(turn)?],
            )?;
        }
        Event::TurnFinished {
            node,
            turn,
            summary,
            files,
        } => {
            let found: Option<Turn> = one(
                db,
                "SELECT json FROM turns WHERE id = ? AND node = ?",
                [turn.as_str(), node.as_str()],
            )?;
            if let Some(mut t) = found {
                t.summary = summary.clone();
                t.files = files.clone();
                t.ended_at = Some(envelope.at);
                db.execute(
                    "UPDATE turns SET json = ? WHERE id = ?",
                    params![json(&t)?, turn.as_str()],
                )?;
            }
        }
        Event::ReviewChanged { node, progress } => {
            // As the reducer does: a new diff has not been decided on.
            let old: Option<ReviewState> = one(
                db,
                "SELECT json FROM reviews WHERE node = ?",
                [node.as_str()],
            )?;
            let verdict = match progress {
                ReviewProgress::Generating => None,
                _ => old.and_then(|r| r.verdict),
            };
            save_review(
                db,
                node,
                &ReviewState {
                    progress: progress.clone(),
                    verdict,
                },
            )?;
        }
        Event::ReviewDecided { node, verdict } => {
            let old: Option<ReviewState> = one(
                db,
                "SELECT json FROM reviews WHERE node = ?",
                [node.as_str()],
            )?;
            if let Some(mut review) = old {
                review.verdict = Some(*verdict);
                save_review(db, node, &review)?;
            }
        }
        Event::ChangesChanged { node, changes } => {
            // As the reducer does: a new snapshot has not been decided on.
            let old: Option<Changes> = one(
                db,
                "SELECT json FROM changes WHERE node = ?",
                [node.as_str()],
            )?;
            let review: Option<ReviewState> = one(
                db,
                "SELECT json FROM reviews WHERE node = ?",
                [node.as_str()],
            )?;
            if let Some(mut review) = review
                && old.is_some_and(|old| old.end != changes.end)
            {
                review.verdict = None;
                save_review(db, node, &review)?;
            }
            db.execute(
                "INSERT OR REPLACE INTO changes(node, json) VALUES(?,?)",
                params![node.as_str(), json(changes)?],
            )?;
        }
        Event::FileViewed { node, path, hash } => match hash {
            Some(hash) => {
                db.execute(
                    "INSERT OR REPLACE INTO viewed(node, path, hash) VALUES(?,?,?)",
                    params![node.as_str(), path, hash],
                )?;
            }
            None => {
                db.execute(
                    "DELETE FROM viewed WHERE node = ? AND path = ?",
                    [node.as_str(), path.as_str()],
                )?;
            }
        },
        Event::CommentDelivered { node, comment } => {
            db.execute(
                "UPDATE comments SET delivered = 1 WHERE id = ? AND node = ?",
                [comment.as_str(), node.as_str()],
            )?;
            save_comment(db, node, comment, |c| {
                c.sent = true;
                c.delivery = Delivery::Delivered;
            })?
        }
        Event::CommentQueued { node, comment, to } => {
            // Handed over, the earlier agent can no longer reply.
            db.execute(
                "UPDATE comments SET delivered = delivered AND to_agent IS ?1, to_agent = ?1
                 WHERE id = ?2 AND node = ?3",
                [to.as_str(), comment.as_str(), node.as_str()],
            )?;
            save_comment(db, node, comment, |c| {
                c.to = Some(to.clone());
                c.sent = true;
                c.delivery = Delivery::Queued;
            })?
        }
        Event::CommentReturned { node, comment } => save_comment(db, node, comment, |c| {
            c.sent = false;
            c.delivery = Delivery::Draft;
        })?,
        Event::StartOptionsChanged { options } => {
            db.execute(
                "INSERT OR REPLACE INTO meta(key, value) VALUES('start_options', ?)",
                [json(options)?],
            )?;
        }
        Event::TextAppended { .. } | Event::Unknown => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stored_review_ask_is_dropped_on_opening() {
        let dir = tempfile::tempdir().unwrap();
        let open = || Store::open(dir.path()).unwrap();
        let store = open();
        store
            .db
            .execute_batch(
                r#"INSERT INTO asks(id, json) VALUES('a', '{"kind":{"type":"review"}}');
                INSERT INTO events(seq, at, v, command, node, payload) VALUES(1, 0, 1, NULL, NULL,
                    '{"type":"ask_opened","ask":{"id":"a","kind":{"type":"review"}}}');"#,
            )
            .unwrap();
        drop(store);
        let store = open();
        let asks: i64 = store
            .db
            .query_row("SELECT COUNT(*) FROM asks", [], |r| r.get(0))
            .unwrap();
        assert_eq!(asks, 0);
        let payload: String = store
            .db
            .query_row("SELECT payload FROM events", [], |r| r.get(0))
            .unwrap();
        let event: Event = serde_json::from_str(&payload).unwrap();
        assert!(matches!(event, Event::AskResolved { .. }), "{event:?}");
    }
}
