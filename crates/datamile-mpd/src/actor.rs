use std::sync::{Arc, RwLock};
use std::time::Duration;

use anyhow::Result;
use mpd_client::Client;
use mpd_client::client::{ConnectionEvent, Subsystem};
use mpd_client::commands::SetBinaryLimit;
use tokio::net::TcpStream;
use tokio::sync::{broadcast, mpsc, oneshot, watch};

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
    /// An engine with no actor, used when MPD is disabled.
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
        self.sample
            .read()
            .expect("MPD sample lock poisoned")
            .clone()
    }
}

/// Starts the reconnecting MPD actor.
///
/// Returns the command handle plus the raw sample feed.
#[must_use]
pub fn start_actor(
    addr: String,
    mut shutdown: watch::Receiver<bool>,
) -> (MpdEngine, broadcast::Sender<MpdSample>) {
    let (tx, mut rx) = mpsc::channel::<ActorRequest>(COMMAND_QUEUE);
    let (sample_tx, _) = broadcast::channel::<MpdSample>(SAMPLE_QUEUE);
    let sample_store = Arc::new(RwLock::new(None));
    let task_store = Arc::clone(&sample_store);
    let task_tx = sample_tx.clone();
    let task_addr = addr;

    tokio::spawn(async move {
        loop {
            if *shutdown.borrow() {
                break;
            }

            let connect = connect_attempt(&task_addr, &mut shutdown, &mut rx).await;
            let Some((client, mut events)) = connect else {
                wait_for_reconnect(&mut shutdown, &mut rx).await;
                continue;
            };

            log::info!("MPD Connected: {task_addr}");
            if let Err(error) = client.command(SetBinaryLimit(BINARY_LIMIT)).await {
                log::warn!("MPD SetBinaryLimit failed: {error}");
            }
            match take_sample(&client).await {
                Ok(sample) => publish_sample(sample, &task_store, &task_tx),
                Err(error) => {
                    log::error!("MPD initial sample failed: {error:#}");
                    wait_for_reconnect(&mut shutdown, &mut rx).await;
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
                    changed = shutdown.changed() => {
                        if changed.is_err() || *shutdown.borrow() {
                            break;
                        }
                    }
                }
            }

            if *shutdown.borrow() {
                break;
            }
            wait_for_reconnect(&mut shutdown, &mut rx).await;
        }
    });

    (
        MpdEngine {
            tx: Some(tx),
            sample: sample_store,
        },
        sample_tx,
    )
}

async fn connect_attempt(
    addr: &str,
    shutdown: &mut watch::Receiver<bool>,
    rx: &mut mpsc::Receiver<ActorRequest>,
) -> Option<(Client, mpd_client::client::ConnectionEvents)> {
    let stream = loop {
        if *shutdown.borrow() {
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
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    return None;
                }
            }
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
    shutdown: &mut watch::Receiver<bool>,
    rx: &mut mpsc::Receiver<ActorRequest>,
) {
    if *shutdown.borrow() {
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
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    return;
                }
            }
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
    tx: &broadcast::Sender<MpdSample>,
) {
    match take_sample(client).await {
        Ok(sample) => publish_sample(sample, store, tx),
        Err(error) => log::error!("MPD sample failed: {error:#}"),
    }
}

fn publish_sample(
    sample: MpdSample,
    store: &RwLock<Option<MpdSample>>,
    tx: &broadcast::Sender<MpdSample>,
) {
    *store.write().expect("MPD sample lock poisoned") = Some(sample.clone());
    let _ = tx.send(sample);
}
