//! Workspace changes made from outside the window, by the MCP server.
//!
//! The running app owns the workspace: it keeps it in memory and saves it on
//! its own schedule, so another process must not rewrite `workspace.json`
//! behind its back. Instead the app listens on a Unix socket in the data
//! directory and applies each [`Op`] itself, which also shows the change in
//! the window right away. When the app is not running, ops are applied to the
//! file directly, under a lock.
//!
//! Wire format: one JSON [`Op`] per connection, answered by one JSON line
//! holding `{"Ok": workspace}` or `{"Err": message}`.

use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::model::{KeyValue, Request, Workspace};
use crate::store;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    /// Read the workspace without changing it.
    Snapshot,
    /// Add a request, or replace the one with the same id.
    PutRequest {
        request: Box<Request>,
    },
    DeleteRequest {
        id: Uuid,
    },
    SetEnvironment {
        environment: Vec<KeyValue>,
    },
}

impl Op {
    fn changes_workspace(&self) -> bool {
        !matches!(self, Op::Snapshot)
    }
}

/// Apply `op` to an in-memory workspace.
pub fn apply(workspace: &mut Workspace, op: Op) -> Result<()> {
    match op {
        Op::Snapshot => {}
        Op::PutRequest { request } => match workspace.request_mut(request.id) {
            Some(slot) => *slot = *request,
            None => workspace.requests.push(*request),
        },
        Op::DeleteRequest { id } => {
            let before = workspace.requests.len();
            workspace.requests.retain(|r| r.id != id);
            if workspace.requests.len() == before {
                bail!("No request with id {id}");
            }
            if workspace.selected == Some(id) {
                workspace.selected = workspace.requests.first().map(|r| r.id);
            }
        }
        Op::SetEnvironment { environment } => workspace.environment = environment,
    }
    Ok(())
}

pub fn socket_path() -> PathBuf {
    store::data_dir().join("intesomnia.sock")
}

/// Where an op was applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    /// The running app applied it, so the window already shows it.
    App,
    /// The app is closed; the op was applied to `workspace.json`.
    File,
}

/// Apply `op` through the running app when there is one, otherwise to the
/// workspace file. Returns the workspace after the change.
pub fn call(op: Op) -> Result<(Workspace, Backend)> {
    match UnixStream::connect(socket_path()) {
        Ok(stream) => call_app(stream, &op).map(|w| (w, Backend::App)),
        Err(_) => apply_to_file(op).map(|w| (w, Backend::File)),
    }
}

fn call_app(stream: UnixStream, op: &Op) -> Result<Workspace> {
    stream.set_read_timeout(Some(Duration::from_secs(15)))?;
    let mut line = serde_json::to_vec(op)?;
    line.push(b'\n');
    (&stream).write_all(&line)?;
    let mut reply = String::new();
    BufReader::new(&stream)
        .read_line(&mut reply)
        .context("Intesomnia did not answer")?;
    let reply: Result<Workspace, String> =
        serde_json::from_str(&reply).context("Intesomnia sent an unreadable answer")?;
    reply.map_err(|message| anyhow!(message))
}

fn apply_to_file(op: Op) -> Result<Workspace> {
    let dir = store::data_dir();
    std::fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
    // Serializes writers when several agents run their own MCP server.
    let lock = std::fs::File::create(dir.join("workspace.lock"))?;
    lock.lock().context("lock the workspace")?;
    let changes = op.changes_workspace();
    let mut workspace = store::load();
    apply(&mut workspace, op)?;
    if changes {
        store::save(&workspace)?;
    }
    Ok(workspace)
}

/// An op from a client, and where to send the result.
pub type Incoming = (Op, mpsc::Sender<Result<Workspace, String>>);

static OWNS_SOCKET: AtomicBool = AtomicBool::new(false);

/// Listen for ops on the socket. Each one arrives on the returned channel
/// and waits for the app's reply.
pub fn listen() -> Result<async_channel::Receiver<Incoming>> {
    let path = socket_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    }
    if UnixStream::connect(&path).is_ok() {
        bail!(
            "another Intesomnia window already listens on {}",
            path.display()
        );
    }
    // A socket left behind by a crash refuses connections; replace it.
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).with_context(|| format!("bind {}", path.display()))?;
    OWNS_SOCKET.store(true, Ordering::SeqCst);
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }

    let (tx, rx) = async_channel::unbounded();
    std::thread::Builder::new()
        .name("intesomnia-ops".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let tx = tx.clone();
                std::thread::spawn(move || {
                    if let Err(err) = serve(stream, &tx) {
                        eprintln!("intesomnia: MCP connection failed: {err:#}");
                    }
                });
            }
        })?;
    Ok(rx)
}

fn serve(stream: UnixStream, tx: &async_channel::Sender<Incoming>) -> Result<()> {
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line)?;
    let reply = match serde_json::from_str::<Op>(&line) {
        Ok(op) => {
            let (reply_tx, reply_rx) = mpsc::channel();
            tx.send_blocking((op, reply_tx))
                .map_err(|_| anyhow!("the window is closed"))?;
            reply_rx
                .recv_timeout(Duration::from_secs(10))
                .unwrap_or_else(|_| Err("Intesomnia did not apply the change".into()))
        }
        Err(err) => Err(format!("Invalid op: {err}")),
    };
    let mut out = serde_json::to_vec(&reply)?;
    out.push(b'\n');
    (&stream).write_all(&out)?;
    Ok(())
}

/// Remove the socket on quit, if this process created it.
pub fn remove_socket() {
    if OWNS_SOCKET.swap(false, Ordering::SeqCst) {
        let _ = std::fs::remove_file(socket_path());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn puts_replaces_and_deletes_requests() {
        let mut workspace = Workspace::default();
        let mut request = Request::new_http();
        apply(
            &mut workspace,
            Op::PutRequest {
                request: Box::new(request.clone()),
            },
        )
        .unwrap();
        request.url = "https://changed.test".into();
        apply(
            &mut workspace,
            Op::PutRequest {
                request: Box::new(request.clone()),
            },
        )
        .unwrap();
        assert_eq!(workspace.requests.len(), 1);
        assert_eq!(workspace.requests[0].url, "https://changed.test");

        workspace.selected = Some(request.id);
        apply(&mut workspace, Op::DeleteRequest { id: request.id }).unwrap();
        assert!(workspace.requests.is_empty());
        assert_eq!(workspace.selected, None);
        assert!(apply(&mut workspace, Op::DeleteRequest { id: request.id }).is_err());
    }

    #[test]
    fn ops_round_trip_as_json() {
        let op = Op::SetEnvironment {
            environment: vec![KeyValue::new("host", "api.test")],
        };
        let json = serde_json::to_string(&op).unwrap();
        assert!(json.starts_with(r#"{"op":"set_environment""#));
        assert!(matches!(
            serde_json::from_str::<Op>(&json).unwrap(),
            Op::SetEnvironment { .. }
        ));
    }
}
