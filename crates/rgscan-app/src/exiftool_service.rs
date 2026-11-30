// SPDX-License-Identifier: GPL-3.0-or-later
//! Keeps the persistent ExifTool process on its own thread, so ExifTool never holds up the
//! window. Other threads send it work through a [`Reader`] and wait for the answer.
//!
//! If ExifTool stops or does not answer in time, the command fails with a message, and a new
//! ExifTool is started straight away.

use std::path::PathBuf;
use std::sync::mpsc::{self, Sender};
use std::thread::{self, JoinHandle};

use rgscan_metadata::{Error, ExifTool, FolderMetadata, bundled_dirs, locate, read_metadata};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Starting,
    Running { version: String, program: PathBuf },
    Failed(String),
}

type Reply = Sender<Result<FolderMetadata, String>>;

enum Message {
    /// (Re)start with this Settings override (`None` = bundled).
    Start(Option<PathBuf>),
    Read(Vec<PathBuf>, Reply),
    Stop,
}

pub struct ExifToolService {
    tx: Sender<Message>,
    thread: Option<JoinHandle<()>>,
}

/// Sends read requests to the ExifTool thread. Can be cloned and used from any thread.
#[derive(Clone)]
pub struct Reader(Sender<Message>);

impl Reader {
    /// Reads the metadata of `files`, waiting for the answer. Call from a background thread.
    pub fn read(&self, files: Vec<PathBuf>) -> Result<FolderMetadata, String> {
        let (reply, answer) = mpsc::channel();
        self.0.send(Message::Read(files, reply)).map_err(|_| "ExifTool has been stopped.")?;
        answer.recv().map_err(|_| "ExifTool has been stopped.".to_string())?
    }
}

/// The ExifTool thread's state.
struct Worker<F: Fn(Status)> {
    override_path: Option<PathBuf>,
    tool: Option<ExifTool>,
    /// Why ExifTool is not running, if it is not.
    failure: Option<String>,
    on_status: F,
}

impl<F: Fn(Status)> Worker<F> {
    fn start(&mut self) {
        if let Some(old) = self.tool.take() {
            old.close();
        }
        (self.on_status)(Status::Starting);
        let started = locate(self.override_path.as_deref(), &bundled_dirs())
            .and_then(|cmd| ExifTool::start(&cmd).map(|t| (t, cmd.program)));
        match started {
            Ok((t, program)) => {
                (self.on_status)(Status::Running { version: t.version().to_string(), program });
                self.tool = Some(t);
                self.failure = None;
            }
            Err(e) => {
                tracing::error!("ExifTool: {e}");
                self.failure = Some(e.to_string());
                (self.on_status)(Status::Failed(e.to_string()));
            }
        }
    }

    fn read(&mut self, files: &[PathBuf]) -> Result<FolderMetadata, String> {
        let Some(tool) = self.tool.as_mut() else {
            let why = self.failure.clone().unwrap_or_default();
            return Err(format!(
                "The photos' metadata could not be read, because ExifTool is not available. {why}"
            ));
        };
        match read_metadata(tool, files) {
            Ok(m) => Ok(m),
            Err(e) => {
                let message = e.to_string();
                if matches!(e, Error::Timeout { .. } | Error::Exited { .. }) || !tool.is_running() {
                    tracing::warn!("restarting ExifTool after: {message}");
                    self.start();
                }
                Err(message)
            }
        }
    }
}

impl ExifToolService {
    /// Starts the thread and ExifTool. `on_status` is called on that thread.
    pub fn spawn(
        override_path: Option<PathBuf>,
        on_status: impl Fn(Status) + Send + 'static,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("exiftool".into())
            .spawn(move || {
                let mut worker =
                    Worker { override_path: None, tool: None, failure: None, on_status };
                while let Ok(message) = rx.recv() {
                    match message {
                        Message::Start(path) => {
                            worker.override_path = path;
                            worker.start();
                        }
                        Message::Read(files, reply) => {
                            let _ = reply.send(worker.read(&files));
                        }
                        Message::Stop => break,
                    }
                }
                if let Some(t) = worker.tool.take() {
                    t.close();
                }
            })
            .expect("could not start the ExifTool thread");
        let service = Self { tx, thread: Some(thread) };
        service.restart(override_path);
        service
    }

    /// Restarts ExifTool, for example after the Settings choice changed.
    pub fn restart(&self, override_path: Option<PathBuf>) {
        let _ = self.tx.send(Message::Start(override_path));
    }

    pub fn reader(&self) -> Reader {
        Reader(self.tx.clone())
    }

    /// Stops ExifTool and waits for the thread to finish.
    pub fn stop(mut self) {
        let _ = self.tx.send(Message::Stop);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
