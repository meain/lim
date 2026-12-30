//! Snapshots of a working directory in a bare repository Lim owns, with its own
//! `GIT_DIR` and index. The user's repository is never read for writing or
//! changed.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use lim_proto::{DiffLine, FileChange, FileDiff, Hunk, LineKind};
use sha2::{Digest as _, Sha256};

use crate::{Inner, config, private_dir};

/// Lines kept per file; a longer diff is cut.
const MAX_LINES: usize = 4_000;

struct Repo {
    dir: PathBuf,
    work: PathBuf,
}

fn repo(inner: &Inner, cwd: &Path) -> (Repo, Arc<Mutex<()>>) {
    let hash = hex(&Sha256::digest(cwd.as_os_str().as_encoded_bytes()));
    let dir = inner
        .config
        .data_dir
        .join("snapshots")
        .join(format!("{}.git", &hash[..24]));
    let lock = inner
        .git_locks
        .lock()
        .expect("not poisoned")
        .entry(dir.clone())
        .or_default()
        .clone();
    (
        Repo {
            dir,
            work: cwd.to_owned(),
        },
        lock,
    )
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

impl Repo {
    fn git(&self, args: &[&str]) -> Result<Vec<u8>, String> {
        let mut command = Command::new("git");
        // Nothing inherited may point git at another repository.
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("GIT_") {
                command.env_remove(name);
            }
        }
        for setting in [
            "core.autocrlf=false",
            "core.quotePath=false",
            "core.hooksPath=/dev/null",
            "core.fsmonitor=false",
            "core.bare=false",
            "gc.auto=0",
        ] {
            command.args(["-c", setting]);
        }
        let out = command
            .arg("--git-dir")
            .arg(&self.dir)
            .arg("--work-tree")
            .arg(&self.work)
            .args(args)
            .current_dir(&self.work)
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|e| format!("could not run git: {e}"))?;
        // `add` reports files it had to skip through its exit status.
        if out.status.success() || args.contains(&"add") {
            Ok(out.stdout)
        } else {
            Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
        }
    }

    fn init(&self) -> Result<(), String> {
        if !self.dir.join("HEAD").exists() {
            private_dir(&self.dir).map_err(|e| e.to_string())?;
            self.git(&["init", "--quiet"])?;
        }
        let info = self.dir.join("info");
        std::fs::create_dir_all(&info).map_err(|e| e.to_string())?;
        // The user's private ignores count too.
        let theirs = std::fs::read_to_string(self.work.join(".git/info/exclude"));
        let exclude = format!(
            "/.jj/\n{}{}",
            outer_ignores(&self.work),
            theirs.unwrap_or_default()
        );
        std::fs::write(info.join("exclude"), exclude).map_err(|e| e.to_string())
    }
}

/// When `work` is inside a repository, the rules above it that are not tied to
/// a place, such as `node_modules/`.
fn outer_ignores(work: &Path) -> String {
    let Some(root) = work.ancestors().find(|d| d.join(".git").exists()) else {
        return String::new();
    };
    let mut rules = String::new();
    for dir in work.ancestors().skip(1).take_while(|d| d.starts_with(root)) {
        let ignore = std::fs::read_to_string(dir.join(".gitignore")).unwrap_or_default();
        for line in ignore.lines() {
            if !line.trim_end().trim_end_matches('/').contains('/') {
                rules.push_str(line);
                rules.push('\n');
            }
        }
    }
    rules
}

/// A file of a snapshot as text; `None` if it is binary or too large to show.
pub(crate) fn file(
    inner: &Inner,
    cwd: &Path,
    tree: &str,
    path: &str,
) -> Result<Option<Vec<String>>, String> {
    const MOST: usize = 2 << 20;
    let (repo, lock) = repo(inner, cwd);
    let _held = lock.lock().unwrap_or_else(|e| e.into_inner());
    let object = format!("{tree}:{path}");
    let size = repo.git(&["cat-file", "-s", &object])?;
    let size: usize = String::from_utf8_lossy(&size)
        .trim()
        .parse()
        .map_err(|e| format!("{path}: {e}"))?;
    if size > MOST {
        return Ok(None);
    }
    let bytes = repo.git(&["cat-file", "blob", &object])?;
    if bytes.contains(&0) {
        return Ok(None);
    }
    let text = String::from_utf8_lossy(&bytes);
    Ok(Some(text.lines().map(str::to_owned).collect()))
}

/// Records the directory as it is now and returns the tree's hash.
pub(crate) fn snapshot(inner: &Inner, cwd: &Path) -> Result<String, String> {
    let home = config::expand("~");
    if cwd.parent().is_none() || cwd == home || home.starts_with(cwd) {
        return Err(format!("{} is too large to snapshot", cwd.display()));
    }
    let (repo, lock) = repo(inner, cwd);
    let _held = lock.lock().unwrap_or_else(|e| e.into_inner());
    repo.init()?;
    let add = ["add", "--all", "--ignore-errors", "."];
    if repo.dir.join("index").exists() {
        repo.git(&add)?;
    } else {
        // What counts as big goes into one pack, which for all of a large tree
        // is about twice as fast as a file for each object.
        repo.git(&[&["-c", "core.bigFileThreshold=1"], &add[..]].concat())?;
    }
    let tree = String::from_utf8_lossy(&repo.git(&["write-tree"])?)
        .trim()
        .to_owned();
    // A ref keeps the objects from being pruned. Nothing changed if it is there.
    let name = format!("refs/lim/{tree}");
    if !repo.dir.join(&name).exists() {
        repo.git(&["update-ref", &name, &tree])?;
    }
    Ok(tree)
}

/// What changed between two snapshots of `cwd`.
pub(crate) fn diff(
    inner: &Inner,
    cwd: &Path,
    from: &str,
    to: &str,
) -> Result<Vec<FileDiff>, String> {
    if from == to {
        return Ok(Vec::new());
    }
    let (repo, lock) = repo(inner, cwd);
    let _held = lock.lock().unwrap_or_else(|e| e.into_inner());
    let run = |output: [&str; 2]| {
        let common = ["diff-tree", "-r", "-M", "--no-ext-diff", "--no-textconv"];
        repo.git(&[&common[..], &output, &[from, to]].concat())
    };
    // Both only read, so they need not wait for each other.
    let (names, patch) = std::thread::scope(|s| {
        let names = s.spawn(|| run(["--name-status", "-z"]));
        let patch = run(["-p", "--no-color"]);
        (names.join().expect("does not panic"), patch)
    });
    let (names, patch) = (names?, patch?);
    let mut files = parse(&names, &String::from_utf8_lossy(&patch));
    for file in &mut files {
        // A binary file shows no lines, so only the snapshot tells versions apart.
        let shown = if file.hunks.is_empty() {
            to.to_owned()
        } else {
            serde_json::to_string(&file.hunks).map_err(|e| e.to_string())?
        };
        let mut digest = Sha256::new();
        digest.update(format!("{:?}\0{}\0", file.change, file.path));
        digest.update(shown);
        file.hash = hex(&digest.finalize())[..16].to_owned();
    }
    Ok(files)
}

fn parse(names: &[u8], patch: &str) -> Vec<FileDiff> {
    let mut fields = names
        .split(|b| *b == 0)
        .filter(|f| !f.is_empty())
        .map(|f| String::from_utf8_lossy(f).into_owned());
    let mut sections = sections(patch).into_iter();
    let mut files = Vec::new();
    while let Some(status) = fields.next() {
        let Some(first) = fields.next() else { break };
        let (change, path, old_path) = match status.as_bytes().first() {
            Some(b'A') => (FileChange::Added, first, None),
            Some(b'D') => (FileChange::Deleted, first, None),
            Some(b'R' | b'C') => {
                let Some(new) = fields.next() else { break };
                (FileChange::Renamed, new, Some(first))
            }
            _ => (FileChange::Modified, first, None),
        };
        let mut hunks = sections.next().unwrap_or_default();
        // A change of type is a deletion and an addition in the patch.
        if status.starts_with('T') {
            hunks.extend(sections.next().unwrap_or_default());
        }
        files.push(FileDiff {
            path,
            old_path,
            change,
            hunks,
            hash: String::new(),
        });
    }
    files
}

/// The hunks of each file in a patch.
fn sections(patch: &str) -> Vec<Vec<Hunk>> {
    let mut files: Vec<Vec<Hunk>> = Vec::new();
    let mut kept = 0;
    let mut in_hunk = false;
    for line in patch.split('\n') {
        if line.starts_with("diff --git ") {
            files.push(Vec::new());
            kept = 0;
            in_hunk = false;
            continue;
        }
        let Some(hunks) = files.last_mut() else {
            continue;
        };
        if let Some(range) = line.strip_prefix("@@ -") {
            let start = |s: &str| s.split([',', ' ']).next()?.parse().ok();
            let new = range.split_once('+').and_then(|(_, rest)| start(rest));
            hunks.push(Hunk {
                old_start: start(range).unwrap_or(0),
                new_start: new.unwrap_or(0),
                lines: Vec::new(),
            });
            in_hunk = true;
            continue;
        }
        if !in_hunk || kept >= MAX_LINES {
            continue;
        }
        let kind = match line.as_bytes().first() {
            Some(b'+') => LineKind::Add,
            Some(b'-') => LineKind::Remove,
            Some(b' ') => LineKind::Context,
            _ => continue,
        };
        if let Some(hunk) = hunks.last_mut() {
            hunk.lines.push(DiffLine {
                kind,
                text: line[1..].to_owned(),
            });
            kept += 1;
        }
    }
    files
}
