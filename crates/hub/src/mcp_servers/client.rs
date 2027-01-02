//! Internal only. Agents reach tools through the policy gate in `gate.rs`, never through this.
mod process;
mod protocol;

use super::{CALL_TIMEOUT, Launch, ProcessFailed, STARTUP_TIMEOUT};
use crate::Hub;
use anyhow::{Result, anyhow, bail, ensure};
use rmcp::model::CallToolRequestParams;
use serde_json::Value;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Weak},
    time::Duration,
};
use tokio::{
    sync::{Mutex, mpsc, oneshot, watch},
    task::JoinHandle,
    time::timeout,
};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy)]
struct Limits {
    startup: Duration,
    call: Duration,
    idle: Duration,
    /// How long an approval card waits for the user.
    card: Duration,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            startup: STARTUP_TIMEOUT,
            call: CALL_TIMEOUT,
            idle: Duration::from_secs(600),
            card: crate::permissions::PERMISSION_PROMPT_WAIT,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Status {
    Starting,
    Connected,
    Failed(String),
    Stopped,
}

#[derive(Default)]
pub(crate) struct Manager {
    #[cfg(test)]
    pub(super) disconnect_before_dispatch: bool,
    #[cfg(test)]
    lookup_gate: std::sync::Mutex<Option<LookupGate>>,
    #[cfg(test)]
    teardown_gate: std::sync::Mutex<Option<(i64, Arc<tokio::sync::Semaphore>)>>,
    servers: Mutex<HashMap<i64, Arc<ServerPool>>>,
    shutdown: CancellationToken,
    limits: Limits,
}

#[cfg(test)]
struct LookupGate {
    folder: PathBuf,
    loaded: oneshot::Sender<()>,
    release: std::sync::mpsc::Receiver<()>,
}

// A pool leaves the registry only after its processes have ended.
#[derive(Default)]
struct ServerPool {
    // Serialize starting and retiring the processes of one server. Definitions load and calls run
    // outside this lock.
    processes: Mutex<HashMap<PathBuf, Process>>,
    stop: CancellationToken,
}

struct Process {
    probe: Option<Arc<()>>,
    revision: i64,
    requests: mpsc::Sender<Request>,
    status: watch::Receiver<Status>,
    stop: CancellationToken,
    task: JoinHandle<()>,
}

/// What a request requires of the process it starts or reuses.
#[derive(Default)]
struct Launching {
    /// Send only to a process of this server revision.
    revision: Option<i64>,
    /// Marks the process that a Test starts, so the Test stops only that one.
    probe: Option<Arc<()>>,
}

/// One `tools/call`, with the definition it may be sent under.
struct ToolCall {
    params: CallToolRequestParams,
    /// Fingerprint of the approved definition. Only tests send a call without one.
    approved: Option<String>,
}

enum Response {
    Unsent(Option<ToolCall>),
    Finished(Result<Value>),
}

struct Request {
    probe: Option<Arc<()>>,
    tool: Option<ToolCall>,
    cancel: CancellationToken,
    reply: oneshot::Sender<Response>,
}

impl Hub {
    #[cfg(test)]
    pub(crate) async fn mcp_tools(self: &Arc<Self>, id: i64, folder: &Path) -> Result<Value> {
        self.mcp_request(
            id,
            folder,
            None,
            CancellationToken::new(),
            Launching::default(),
        )
        .await
    }
    /// Call a tool without an approval. Only tests may: agents go through the gate.
    #[cfg(test)]
    pub(crate) async fn mcp_call(
        self: &Arc<Self>,
        id: i64,
        folder: &Path,
        params: CallToolRequestParams,
        cancel: CancellationToken,
    ) -> Result<Value> {
        let call = ToolCall {
            params,
            approved: None,
        };
        self.mcp_request(id, folder, Some(call), cancel, Launching::default())
            .await
    }
    /// Like `mcp_tools`, but start nothing unless the server is still at `revision`.
    pub(crate) async fn mcp_tools_revision(
        self: &Arc<Self>,
        id: i64,
        revision: i64,
        folder: &Path,
    ) -> Result<Value> {
        let launching = Launching {
            revision: Some(revision),
            probe: None,
        };
        self.mcp_request(id, folder, None, CancellationToken::new(), launching)
            .await
    }
    /// Call a tool only if the server is still at `revision` and the process that sends lists
    /// the definition with the fingerprint `approved`.
    pub(crate) async fn mcp_call_approved(
        self: &Arc<Self>,
        (id, revision): (i64, i64),
        approved: &str,
        folder: &Path,
        params: CallToolRequestParams,
        cancel: CancellationToken,
    ) -> Result<Value> {
        let launching = Launching {
            revision: Some(revision),
            probe: None,
        };
        let call = ToolCall {
            params,
            approved: Some(approved.to_owned()),
        };
        self.mcp_request(id, folder, Some(call), cancel, launching)
            .await
    }
    pub(crate) async fn test_mcp_server(self: &Arc<Self>, id: i64, folder: &Path) -> Result<()> {
        let probe = Arc::new(());
        let result = self
            .mcp_request(
                id,
                folder,
                None,
                CancellationToken::new(),
                Launching {
                    revision: None,
                    probe: Some(probe.clone()),
                },
            )
            .await;
        self.mcp_clients.finish_probe(id, &probe).await;
        result.map(|_| ())
    }

    async fn mcp_request(
        self: &Arc<Self>,
        id: i64,
        folder: &Path,
        tool: Option<ToolCall>,
        cancel: CancellationToken,
        launching: Launching,
    ) -> Result<Value> {
        ensure!(folder.is_absolute(), "MCP requires a project folder");
        let cancel = cancel.child_token();
        let _guard = cancel.clone().drop_guard();
        let manager = &self.mcp_clients;
        let pool = tokio::select! {
            biased;
            _ = cancel.cancelled() => bail!("MCP call cancelled"),
            pool = manager.live_pool(id) => pool?,
        };
        let mut pending = tool;
        // A replacement can also disconnect before reading its first request.
        let mut retried = false;
        loop {
            let (reply, result) = oneshot::channel();
            let request = Request {
                tool: pending,
                probe: launching.probe.clone(),
                cancel: cancel.clone(),
                reply,
            };
            let mut status = tokio::select! {
                biased;
                _ = cancel.cancelled() => bail!("MCP call cancelled"),
                _ = pool.stop.cancelled() => bail!("MCP server stopped"),
                state = pool.dispatch(self, id, folder, launching.revision, request) => state?,
            };
            // A queued request may still be waiting for initialization. Once sent,
            // the call task also observes this token and sends notifications/cancelled.
            let response = tokio::select! {
                result = result => result,
                _ = cancel.cancelled() => bail!("MCP call cancelled"),
            };
            match response {
                Ok(Response::Unsent(tool)) if !retried => {
                    pending = tool;
                    retried = true;
                }
                Ok(Response::Finished(result)) => return result,
                Ok(Response::Unsent(_)) | Err(_) => {
                    // Wait until the owner has reaped the process and recorded its final state.
                    let final_state = status
                        .wait_for(|s| matches!(s, Status::Stopped | Status::Failed(_)))
                        .await
                        .map_err(|_| anyhow!("MCP process supervisor lost"))?;
                    return match final_state.clone() {
                        Status::Failed(error) => Err(ProcessFailed(error).into()),
                        Status::Starting | Status::Connected | Status::Stopped => {
                            Err(anyhow!("MCP server stopped"))
                        }
                    };
                }
            }
        }
    }
}

impl ServerPool {
    async fn dispatch(
        &self,
        hub: &Arc<Hub>,
        id: i64,
        folder: &Path,
        expected: Option<i64>,
        request: Request,
    ) -> Result<watch::Receiver<Status>> {
        let limits = hub.mcp_clients.limits;
        let (mut processes, launch, key, cwd) = loop {
            let project = folder.to_owned();
            let (launch, key, cwd) = timeout(
                limits.startup,
                hub.run_blocking(move |hub| {
                    let launch = hub.launch_definition(id)?;
                    #[cfg(test)]
                    hub.mcp_clients.pause_lookup(&project);
                    ensure!(launch.server.enabled, "MCP server disabled");
                    let key = if launch.server.shared {
                        dirs::home_dir()
                            .ok_or_else(|| anyhow!("No home directory for shared MCP server"))?
                    } else {
                        project
                            .canonicalize()
                            .map_err(|_| anyhow!("MCP project folder unavailable"))?
                    };
                    // Windows canonical paths can carry a verbatim prefix rejected by cmd.
                    let cwd = if launch.server.shared {
                        key.clone()
                    } else {
                        project
                    };
                    Ok((launch, key, cwd))
                }),
            )
            .await
            .map_err(|_| anyhow!("MCP credential lookup timed out"))??;
            ensure!(
                expected.is_none_or(|revision| revision == launch.server.revision),
                "MCP server changed. The tool did not run."
            );
            let processes = self.processes.lock().await;
            ensure!(!self.stop.is_cancelled(), "MCP server stopped");
            // Loads finish out of order. Revisions only rise, so reload instead of letting an
            // older definition retire a newer process.
            if processes
                .values()
                .all(|p| p.revision <= launch.server.revision)
            {
                break (processes, launch, key, cwd);
            }
        };
        let revision = launch.server.revision;
        for process in processes
            .values_mut()
            .filter(|p| p.revision != revision && !p.task.is_finished())
        {
            process.stop.cancel();
            process.join().await;
        }
        processes.retain(|_, p| p.revision == revision);
        let request = if let Some(process) = processes.get_mut(&key) {
            match process.requests.send(request).await {
                Ok(()) => return Ok(process.status.clone()),
                Err(unsent) => {
                    if !process.task.is_finished() {
                        process.join().await;
                    }
                    unsent.0
                }
            }
        } else {
            request
        };
        let process = Process::start(hub, launch, cwd, self.stop.child_token(), request)?;
        let status = process.status.clone();
        processes.insert(key, process);
        Ok(status)
    }
}

impl Process {
    async fn join(&mut self) {
        if (&mut self.task).await.is_err() {
            tracing::warn!(
                revision = self.revision,
                "MCP supervisor did not exit cleanly"
            );
        }
    }

    fn start(
        hub: &Arc<Hub>,
        launch: Launch,
        cwd: PathBuf,
        stop: CancellationToken,
        first: Request,
    ) -> Result<Self> {
        let (requests, inbox) = mpsc::channel(64);
        // Queue the first request before the owner can report startup failure.

        let probe = first.probe.clone();
        if requests.try_send(first).is_err() {
            bail!("New MCP queue unavailable");
        }
        let (state, status) = watch::channel(Status::Starting);
        let revision = launch.server.revision;
        let owner = Owner {
            deadline: tokio::time::Instant::now() + hub.mcp_clients.limits.startup,
            hub: Arc::downgrade(hub),
            limits: hub.mcp_clients.limits,
            stop: stop.clone(),
            state,
            inbox,
        };
        let task = tokio::spawn(owner.run(launch, cwd));
        Ok(Self {
            probe,
            revision,
            requests,
            status,
            stop,
            task,
        })
    }
}
struct Owner {
    deadline: tokio::time::Instant,
    hub: Weak<Hub>,
    limits: Limits,
    stop: CancellationToken,
    state: watch::Sender<Status>,
    inbox: mpsc::Receiver<Request>,
}

impl Manager {
    // Only the request that started a process owns its cleanup, even if the
    // folder has since reconnected or a different pool replaced this one.
    async fn finish_probe(&self, id: i64, probe: &Arc<()>) {
        let pool = self.servers.lock().await.get(&id).cloned();
        let Some(pool) = pool else { return };
        let mut processes = pool.processes.lock().await;
        for process in processes.values_mut().filter(|p| {
            p.probe
                .as_ref()
                .is_some_and(|owner| Arc::ptr_eq(owner, probe))
        }) {
            process.stop.cancel();
            if !process.task.is_finished() {
                process.join().await;
            }
        }
    }

    pub(super) fn card_wait(&self) -> Duration {
        self.limits.card
    }

    async fn live_pool(&self, id: i64) -> Result<Arc<ServerPool>> {
        loop {
            let pool = {
                let mut servers = self.servers.lock().await;
                ensure!(!self.shutdown.is_cancelled(), "MCP client shut down");
                servers.entry(id).or_default().clone()
            };
            if !pool.stop.is_cancelled() {
                return Ok(pool);
            }
            // A dropped `stop` can leave its pool behind. Finish it before replacing it.
            self.retire(id, &pool).await;
        }
    }
    async fn retire(&self, id: i64, pool: &Arc<ServerPool>) {
        pool.stop.cancel();
        pool.join().await;
        let mut servers = self.servers.lock().await;
        if servers
            .get(&id)
            .is_some_and(|current| Arc::ptr_eq(current, pool))
        {
            servers.remove(&id);
        }
    }
    pub(crate) async fn status(&self, id: i64) -> Vec<(PathBuf, Status)> {
        let Some(pool) = self.servers.lock().await.get(&id).cloned() else {
            return Vec::new();
        };
        pool.processes
            .lock()
            .await
            .iter()
            .map(|(folder, p)| (folder.clone(), p.status.borrow().clone()))
            .collect()
    }
    pub(crate) async fn stop(&self, id: i64) {
        let pool = self.servers.lock().await.get(&id).cloned();
        if let Some(pool) = pool {
            self.retire(id, &pool).await;
        }
    }
    /// Whether no server has a process or has started one since the last stop.
    #[cfg(test)]
    pub(crate) async fn is_empty(&self) -> bool {
        self.servers.lock().await.is_empty()
    }

    pub(crate) async fn stop_all(&self) {
        // `live_pool` checks this under the registry lock, so no pool is added after the snapshot.
        self.shutdown.cancel();
        let pools: Vec<_> = self.servers.lock().await.values().cloned().collect();
        for pool in &pools {
            pool.stop.cancel();
        }
        for pool in &pools {
            pool.join().await;
        }
        self.servers.lock().await.clear();
    }
}
impl ServerPool {
    async fn join(&self) {
        for process in self.processes.lock().await.values_mut() {
            if !process.task.is_finished() {
                process.join().await;
            }
        }
    }
}

#[cfg(test)]
impl Manager {
    pub(super) fn test_limits(&mut self, startup: u64, call: u64, idle: u64) {
        self.limits = Limits {
            startup: Duration::from_millis(startup),
            call: Duration::from_millis(call),
            idle: Duration::from_millis(idle),
            card: self.limits.card,
        };
    }
    pub(super) fn test_card_wait(&mut self, millis: u64) {
        self.limits.card = Duration::from_millis(millis);
    }
    /// Hold the next lookup for `folder` after it has loaded its definition.
    pub(super) fn pause_next_lookup(
        &self,
        folder: &Path,
    ) -> (oneshot::Receiver<()>, std::sync::mpsc::Sender<()>) {
        let (loaded, wait_loaded) = oneshot::channel();
        let (release, wait_release) = std::sync::mpsc::channel();
        *self.lookup_gate.lock().unwrap() = Some(LookupGate {
            folder: folder.to_owned(),
            loaded,
            release: wait_release,
        });
        (wait_loaded, release)
    }
    fn pause_lookup(&self, folder: &Path) {
        let gate = self
            .lookup_gate
            .lock()
            .unwrap()
            .take_if(|gate| gate.folder == folder);
        if let Some(gate) = gate {
            // rules-check: allow rust-7-discarded-result a test that gave up drops its end
            let _ = gate.loaded.send(());
            // rules-check: allow rust-7-discarded-result a test that gave up drops its end
            let _ = gate.release.recv();
        }
    }
    /// Keep the supervisor of server `id` from finishing until a permit is added.
    pub(super) fn hold_teardown(&self, id: i64) -> Arc<tokio::sync::Semaphore> {
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        *self.teardown_gate.lock().unwrap() = Some((id, gate.clone()));
        gate
    }
    pub(super) async fn wait_for_teardown(&self, id: i64) {
        let gate = self.teardown_gate.lock().unwrap().clone();
        if let Some((held, gate)) = gate
            && held == id
        {
            drop(gate.acquire().await);
        }
    }
}

#[cfg(test)]
impl Manager {
    pub(super) async fn wait_for_close(&self, id: i64) {
        let pool = self.servers.lock().await[&id].clone();
        let tx = pool
            .processes
            .lock()
            .await
            .values()
            .next()
            .unwrap()
            .requests
            .clone();
        tx.closed().await;
    }
}
