// SPDX-License-Identifier: GPL-3.0-or-later
//! Keeps the persistent ExifTool process on its own thread, so starting it never holds up the
//! window. Phase 0 only starts it and reports the version; later phases send it work.

use std::path::PathBuf;
use std::sync::mpsc::{self, Sender};
use std::thread::{self, JoinHandle};

use rgscan_metadata::{ExifTool, bundled_dirs, locate};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Starting,
    Running { version: String, program: PathBuf },
    Failed(String),
}

enum Message {
    /// (Re)start with this Settings override (`None` = bundled).
    Start(Option<PathBuf>),
    Stop,
}

pub struct ExifToolService {
    tx: Sender<Message>,
    thread: Option<JoinHandle<()>>,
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
                let mut tool: Option<ExifTool> = None;
                while let Ok(message) = rx.recv() {
                    match message {
                        Message::Start(path) => {
                            if let Some(old) = tool.take() {
                                old.close();
                            }
                            on_status(Status::Starting);
                            let started = locate(path.as_deref(), &bundled_dirs())
                                .and_then(|cmd| ExifTool::start(&cmd).map(|t| (t, cmd.program)));
                            match started {
                                Ok((t, program)) => {
                                    on_status(Status::Running {
                                        version: t.version().to_string(),
                                        program,
                                    });
                                    tool = Some(t);
                                }
                                Err(e) => {
                                    tracing::error!("ExifTool: {e}");
                                    on_status(Status::Failed(e.to_string()));
                                }
                            }
                        }
                        Message::Stop => break,
                    }
                }
                if let Some(t) = tool {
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

    /// Stops ExifTool and waits for the thread to finish.
    pub fn stop(mut self) {
        let _ = self.tx.send(Message::Stop);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
