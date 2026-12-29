use std::sync::{Arc, RwLock};
use std::time::Duration;

use anyhow::Result;
use datamile_fs::{lock_read, lock_write};
use mpd_client::Client;
use mpd_client::client::{ConnectionEvent, Subsystem};
use mpd_client::commands::SetBinaryLimit;
use tokio::net::TcpStream;
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::commands::{MpdCommand, execute_command};
use crate::sample::{MpdSample, take_sample};

/// How long the actor waits before it retries a failed connection.
const RECONNECT_DELAY: Duration = Duration::from_secs(2);
/// How many pending commands the actor holds.
const COMMAND_QUEUE: usize = 32;
/// How many samples the broadcast channel holds.
const SAMPLE_QUEUE: usize = 64;
/// The binary limit the actor sets on connect.
const BINARY_LIMIT: usize = 131_072;

struct ActorRequest {
    command: MpdCommand,
    reply: oneshot::Sender<Result<()>>,
}

/// One ordered update from a run to its sample bridge.
#[derive(Clone, Debug)]
pub enum MpdEvent {
    Sample(MpdSample),
    Disconnected,
}

/// The daemon's one MPD connection handle.
///
/// The actor owns the connection. A command asks it to run one `MpdCommand`
/// and waits for success or failure; a successful command publishes one raw
/// sample on the feed.
#[derive(Clone)]
pub struct MpdEngine {
    tx: Option<mpsc::Sender<ActorRequest>>,
    sample: Arc<RwLock<Option<MpdSample>>>,
}

impl MpdEngine {
    /// An engine for a disabled service.
    #[must_use]
    pub fn unavailable() -> Self {
        Self {
            tx: None,
            sample: Arc::new(RwLock::new(None)),
        }
    }

    /// Runs one command on the actor and waits for its answer.
    ///
    /// Call this from a blocking thread, never directly from an async task.
    /// A failed connection or command returns a message that names the
    /// operation; the actor sends no sample for a failed command.
    pub fn execute(&self, command: MpdCommand) -> Result<(), String> {
        let operation = command.operation();
        let Some(tx) = &self.tx else {
            return Err(format!("MPD connection is down for {operation}"));
        };

        let (reply, response) = oneshot::channel();
        tx.blocking_send(ActorRequest { command, reply })
            .map_err(|_| format!("MPD connection is down for {operation}"))?;

        response
            .blocking_recv()
            .map_err(|_| format!("MPD connection is down for {operation}"))?
            .map_err(|error| format!("{operation} failed: {error:#}"))
    }

    /// The last raw sample the actor received, in arrival order.
    #[must_use]
    pub fn latest_sample(&self) -> Option<MpdSample> {
        lock_read(&self.sample, "MPD sample").clone()
    }
}

/// A prepared MPD run with its engine and sample receiver before its task
/// starts.
///
/// The caller can install the engine in the active MPD service first, then
/// call [`Self::start`] so the first sample cannot miss the active run.
pub struct MpdPrepared {
    addr: String,
    shutdown: CancellationToken,
    rx: mpsc::Receiver<ActorRequest>,
    engine: MpdEngine,
    sample_tx: broadcast::Sender<MpdEvent>,
    samples: broadcast::Receiver<MpdEvent>,
}

impl MpdPrepared {
    /// The command and sample handle for this run.
    #[must_use]
    pub fn engine(&self) -> MpdEngine {
        self.engine.clone()
    }

    /// Starts the actor task and returns the sample receiver that was created
    /// before the task started.
    #[must_use]
    pub fn start(self) -> broadcast::Receiver<MpdEvent> {
        let MpdPrepared {
            addr,
            shutdown,
            rx,
            engine,
            sample_tx,
            samples,
        } = self;
        spawn_actor(addr, shutdown, rx, &sample_tx, &engine.sample);
        samples
    }
}

/// Creates one actor handle and its sample receiver without starting the task.
#[must_use]
pub fn prepare_actor(addr: String, shutdown: CancellationToken) -> MpdPrepared {
    let (tx, rx) = mpsc::channel::<ActorRequest>(COMMAND_QUEUE);
    let (sample_tx, samples) = broadcast::channel::<MpdEvent>(SAMPLE_QUEUE);
    let engine = MpdEngine {
        tx: Some(tx),
        sample: Arc::new(RwLock::new(None)),
    };

    MpdPrepared {
        addr,
        shutdown,
        rx,
        engine,
        sample_tx,
        samples,
    }
}

/// Starts the reconnecting MPD run actor.
///
/// Returns the command handle plus the raw sample feed.
#[must_use]
pub fn start_actor(
    addr: String,
    shutdown: CancellationToken,
) -> (MpdEngine, broadcast::Receiver<MpdEvent>) {
    let prepared = prepare_actor(addr, shutdown);
    let engine = prepared.engine();
    let samples = prepared.start();

    (engine, samples)
}

fn spawn_actor(
    addr: String,
    shutdown: CancellationToken,
    mut rx: mpsc::Receiver<ActorRequest>,
    sample_tx: &broadcast::Sender<MpdEvent>,
    sample_store: &Arc<RwLock<Option<MpdSample>>>,
) {
    let task_store = Arc::clone(sample_store);
    let task_tx = sample_tx.clone();
    let task_addr = addr;

    tokio::spawn(async move {
        loop {
            if shutdown.is_cancelled() {
                break;
            }

            let connect = connect_attempt(&task_addr, &shutdown, &mut rx).await;
            let Some((client, mut events)) = connect else {
                wait_for_reconnect(&shutdown, &mut rx).await;
                continue;
            };

            log::info!("MPD Connected: {task_addr}");
            if let Err(error) = client.command(SetBinaryLimit(BINARY_LIMIT)).await {
                log::warn!("MPD SetBinaryLimit failed: {error}");
            }
            match initial_sample(&client, &task_store, &task_tx).await {
                InitialSample::Published => {}
                InitialSample::Failed => {
                    wait_for_reconnect(&shutdown, &mut rx).await;
                    continue;
                }
            }

            loop {
                tokio::select! {
                    event = events.next() => {
                        match event {
                            Some(ConnectionEvent::SubsystemChange(sub)) => {
                                if matches!(
                                    sub,
                                    Subsystem::Player | Subsystem::Queue | Subsystem::Options
                                ) {
                                    take_and_publish(&client, &task_store, &task_tx).await;
                                }
                            }
                            Some(ConnectionEvent::ConnectionClosed(error)) => {
                                log::warn!("MPD Connection closed: {error:?}");
                                break;
                            }
                            None => {
                                log::warn!("MPD connection events ended");
                                break;
                            }
                        }
                    }
                    maybe = rx.recv() => {
                        let Some(request) = maybe else {
                            return;
                        };
                        let operation = request.command.operation();
                        let result = execute_command(&client, request.command).await;
                        match result {
                            Ok(()) => {
                                take_and_publish(&client, &task_store, &task_tx).await;
                                let _ = request.reply.send(Ok(()));
                            }
                            Err(error) => {
                                log::error!("MPD command {operation} failed: {error:#}");
                                let _ = request.reply.send(Err(error));
                            }
                        }
                    }
                    () = shutdown.cancelled() => break,
                }
            }

            clear_sample(&task_store);
            if shutdown.is_cancelled() {
                break;
            }
            let _ = task_tx.send(MpdEvent::Disconnected);
            wait_for_reconnect(&shutdown, &mut rx).await;
        }

        clear_sample(&task_store);
    });
}

enum InitialSample {
    Published,
    Failed,
}

async fn initial_sample(
    client: &Client,
    store: &RwLock<Option<MpdSample>>,
    tx: &broadcast::Sender<MpdEvent>,
) -> InitialSample {
    match take_sample(client).await {
        Ok(sample) => {
            publish_sample(sample, store, tx);
            InitialSample::Published
        }
        Err(error) => {
            log::error!("MPD initial sample failed: {error:#}");
            clear_sample(store);
            InitialSample::Failed
        }
    }
}

fn clear_sample(store: &RwLock<Option<MpdSample>>) {
    *lock_write(store, "MPD sample") = None;
}

async fn connect_attempt(
    addr: &str,
    shutdown: &CancellationToken,
    rx: &mut mpsc::Receiver<ActorRequest>,
) -> Option<(Client, mpd_client::client::ConnectionEvents)> {
    let stream = loop {
        if shutdown.is_cancelled() {
            return None;
        }

        tokio::select! {
            result = TcpStream::connect(addr) => {
                match result {
                    Ok(stream) => break stream,
                    Err(error) => {
                        log::error!("MPD Connection Failed: {error}");
                        return None;
                    }
                }
            }
            maybe = rx.recv() => {
                if fail_while_down(maybe) {
                    return None;
                }
            }
            () = shutdown.cancelled() => return None,
        }
    };

    match Client::connect(stream).await {
        Ok((client, events)) => Some((client, events)),
        Err(error) => {
            log::error!("MPD Handshake Failed: {error}");
            None
        }
    }
}

async fn wait_for_reconnect(
    shutdown: &CancellationToken,
    rx: &mut mpsc::Receiver<ActorRequest>,
) {
    if shutdown.is_cancelled() {
        return;
    }

    let deadline = tokio::time::sleep(RECONNECT_DELAY);
    tokio::pin!(deadline);

    loop {
        tokio::select! {
            () = &mut deadline => return,
            maybe = rx.recv() => {
                if fail_while_down(maybe) {
                    return;
                }
            }
            () = shutdown.cancelled() => return,
        }
    }
}

/// Fails one queued command while no connection is active. Returns `true`
/// when the command channel closed, so the caller stops waiting.
fn fail_while_down(maybe: Option<ActorRequest>) -> bool {
    let Some(request) = maybe else {
        return true;
    };
    let operation = request.command.operation();
    let _ = request.reply.send(Err(anyhow::anyhow!(
        "MPD connection is down for {operation}"
    )));
    false
}

async fn take_and_publish(
    client: &Client,
    store: &RwLock<Option<MpdSample>>,
    tx: &broadcast::Sender<MpdEvent>,
) {
    match take_sample(client).await {
        Ok(sample) => publish_sample(sample, store, tx),
        Err(error) => {
            log::error!("MPD sample failed: {error:#}");
        }
    }
}

fn publish_sample(
    sample: MpdSample,
    store: &RwLock<Option<MpdSample>>,
    tx: &broadcast::Sender<MpdEvent>,
) {
    *lock_write(store, "MPD sample") = Some(sample.clone());
    let _ = tx.send(MpdEvent::Sample(sample));
}
