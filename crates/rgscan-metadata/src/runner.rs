// SPDX-License-Identifier: GPL-3.0-or-later
//! The persistent ExifTool process (SPECIFICATION §11).
//!
//! ExifTool is started once with `-stay_open True -@ -` and reads its arguments from standard
//! input, one per line. Each command ends with `-echo4 {readyN}` and `-executeN`; ExifTool then
//! prints `{readyN}` on standard output when the command is done, and `-echo4` prints the same
//! marker on standard error once that is done too, so both outputs of a command are read
//! completely. Every command gets `-charset filename=utf8`, so paths with spaces, apostrophes
//! and accents work on Windows.
//!
//! Every command has a time limit ([`command_timeout`]). If ExifTool does not finish in time,
//! it is stopped, and the command fails with [`Error::Timeout`]; the caller starts a new one.
//!
//! All commands, output and errors go to the application log.

use std::ffi::OsStr;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use crate::error::Error;
use crate::locate::ExifToolCommand;

/// How long to wait for ExifTool to exit after asking it to stop.
const EXIT_WAIT: Duration = Duration::from_secs(3);
/// How long to wait for a command's standard error after its standard output is complete.
const STDERR_WAIT: Duration = Duration::from_secs(10);

/// The time limit for a command on `files` files: 30 seconds, plus 200 ms per file, which
/// leaves room for slow USB drives. Only a hung ExifTool should ever reach it.
pub fn command_timeout(files: usize) -> Duration {
    Duration::from_secs(30)
        + Duration::from_millis(200).saturating_mul(u32::try_from(files).unwrap_or(u32::MAX))
}

/// Output of one command.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Output {
    pub stdout: String,
    pub stderr: String,
}

pub struct ExifTool {
    child: Child,
    /// `None` once ExifTool has stopped or been stopped.
    stdin: Option<ChildStdin>,
    stdout: Receiver<String>,
    stderr: Receiver<String>,
    counter: u32,
    version: String,
    program: String,
}

/// Reads `pipe` line by line on its own thread, so the caller can wait with a time limit.
/// Text that is not valid UTF-8 is replaced rather than lost.
fn line_reader(pipe: impl Read + Send + 'static, name: &str) -> Result<Receiver<String>, Error> {
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            let mut reader = BufReader::new(pipe);
            let mut buf = Vec::new();
            loop {
                buf.clear();
                match reader.read_until(b'\n', &mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let line = String::from_utf8_lossy(&buf).into_owned();
                        if tx.send(line).is_err() {
                            break;
                        }
                    }
                }
            }
        })
        .map_err(Error::Io)?;
    Ok(rx)
}

impl ExifTool {
    /// Starts ExifTool and asks for its version, which confirms it works.
    pub fn start(command: &ExifToolCommand) -> Result<Self, Error> {
        Self::start_with_timeout(command, command_timeout(0))
    }

    pub(crate) fn start_with_timeout(
        command: &ExifToolCommand,
        timeout: Duration,
    ) -> Result<Self, Error> {
        let mut cmd = Command::new(&command.program);
        cmd.args(&command.pre_args)
            .args(["-stay_open", "True", "-@", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // No console window for ExifTool: RGScan is a GUI program.
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let program = format!("{} {:?}", command.program.display(), command.pre_args);
        tracing::info!("starting ExifTool: {program}");
        let mut child = cmd
            .spawn()
            .map_err(|source| Error::Start { program: command.program.clone(), source })?;
        let stdin = child.stdin.take().expect("piped");
        let stdout = line_reader(child.stdout.take().expect("piped"), "exiftool-stdout")?;
        let stderr = line_reader(child.stderr.take().expect("piped"), "exiftool-stderr")?;
        let mut tool = Self {
            child,
            stdin: Some(stdin),
            stdout,
            stderr,
            counter: 0,
            version: String::new(),
            program,
        };
        let out = tool.execute(["-ver"], timeout)?;
        let version = out.stdout.trim().to_string();
        if version.is_empty() || !version.starts_with(|c: char| c.is_ascii_digit()) {
            return Err(Error::NoVersion(out.stdout));
        }
        tracing::info!("ExifTool {version} is running");
        tool.version = version;
        Ok(tool)
    }

    /// The version ExifTool reported, such as `13.64`.
    pub fn version(&self) -> &str {
        &self.version
    }

    /// False once ExifTool has stopped, crashed or been stopped after a timeout. Start a new
    /// one then.
    pub fn is_running(&self) -> bool {
        self.stdin.is_some()
    }

    /// Runs one command. Each argument is passed to ExifTool as it is (no shell, no quoting).
    /// If the command takes longer than `timeout`, ExifTool is stopped and
    /// [`Error::Timeout`] returned.
    pub fn execute<I, S>(&mut self, args: I, timeout: Duration) -> Result<Output, Error>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let mut lines = vec!["-charset".to_string(), "filename=utf8".to_string()];
        for arg in args {
            let arg = arg.as_ref();
            let text = arg.to_str().ok_or_else(|| Error::NotUnicode(arg.into()))?;
            if text.contains(['\n', '\r']) {
                return Err(Error::LineBreak(text.to_string()));
            }
            lines.push(text.to_string());
        }
        self.counter += 1;
        let marker = format!("{{ready{}}}", self.counter);
        tracing::debug!("ExifTool command {}: {:?}", self.counter, &lines[2..]);
        lines.extend(["-echo4".to_string(), marker.clone(), format!("-execute{}", self.counter)]);

        let mut input = lines.join("\n");
        input.push('\n');
        let deadline = Instant::now() + timeout;
        let stdin = self.stdin.as_mut().ok_or_else(|| Error::Exited { stderr: String::new() })?;
        if let Err(e) = stdin.write_all(input.as_bytes()).and_then(|()| stdin.flush()) {
            tracing::error!("ExifTool input failed: {e}");
            return Err(self.exited());
        }

        let mut stdout = String::new();
        loop {
            match self.stdout.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(line) if line.trim_end() == marker => break,
                Ok(line) => stdout.push_str(&line),
                Err(RecvTimeoutError::Disconnected) => return Err(self.exited()),
                Err(RecvTimeoutError::Timeout) => return Err(self.timed_out(timeout)),
            }
        }

        let mut stderr = String::new();
        let stderr_deadline = Instant::now() + STDERR_WAIT;
        loop {
            match self
                .stderr
                .recv_timeout(stderr_deadline.saturating_duration_since(Instant::now()))
            {
                Ok(line) if line.trim_end() == marker => break,
                Ok(line) => stderr.push_str(&line),
                Err(RecvTimeoutError::Timeout) => {
                    tracing::warn!(
                        "ExifTool's error output for command {} did not finish",
                        self.counter
                    );
                    break;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        tracing::debug!("ExifTool output {}: {}", self.counter, stdout.trim_end());
        if !stderr.is_empty() {
            tracing::warn!("ExifTool errors {}: {}", self.counter, stderr.trim_end());
        }
        Ok(Output { stdout, stderr })
    }

    /// The process has gone: collect what it said on standard error.
    fn exited(&mut self) -> Error {
        self.stdin = None;
        let mut stderr = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(1);
        while let Ok(line) =
            self.stderr.recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            stderr.push(line.trim_end().to_string());
        }
        let stderr = stderr.join(" ").trim().to_string();
        tracing::error!("ExifTool ({}) stopped: {stderr}", self.program);
        Error::Exited { stderr }
    }

    /// The command took too long: stop ExifTool.
    fn timed_out(&mut self, timeout: Duration) -> Error {
        tracing::error!(
            "ExifTool ({}) did not finish command {} within {} s; stopping it",
            self.program,
            self.counter,
            timeout.as_secs()
        );
        self.stdin = None;
        let _ = self.child.kill();
        let _ = self.child.wait();
        Error::Timeout { seconds: timeout.as_secs() }
    }

    /// Asks ExifTool to stop, waiting briefly before ending it.
    pub fn close(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        if let Some(mut stdin) = self.stdin.take() {
            let _ = stdin.write_all(b"-stay_open\nFalse\n").and_then(|()| stdin.flush());
        }
        let deadline = Instant::now() + EXIT_WAIT;
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => {
                    tracing::info!("ExifTool exited ({status})");
                    return;
                }
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
                _ => break,
            }
        }
        tracing::warn!("ExifTool did not exit; ending it");
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for ExifTool {
    fn drop(&mut self) {
        if self.stdin.is_some() {
            self.shutdown();
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::locate::{bundled_dirs, locate};
    use std::path::Path;

    const T: Duration = Duration::from_secs(30);

    pub(crate) fn bundled_version() -> String {
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/exiftool/VERSION");
        std::fs::read_to_string(file).unwrap().trim().to_string()
    }

    pub(crate) fn start() -> ExifTool {
        let cmd = locate(None, &bundled_dirs()).expect("bundled ExifTool");
        ExifTool::start(&cmd).expect("ExifTool starts")
    }

    #[test]
    fn bundled_exiftool_reports_its_version() {
        let tool = start();
        assert_eq!(tool.version(), bundled_version());
        assert!(tool.is_running());
        tool.close();
    }

    #[test]
    fn several_commands_in_one_session() {
        let mut tool = start();
        for _ in 0..3 {
            let out = tool.execute(["-ver"], T).unwrap();
            assert_eq!(out.stdout.trim(), bundled_version());
            assert_eq!(out.stderr, "");
        }
    }

    #[test]
    fn paths_with_spaces_apostrophes_and_accents() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("Grandma's 80th — Été");
        std::fs::create_dir_all(&sub).unwrap();
        let file = sub.join("Emma's photo Ünïcode 0001.txt");
        std::fs::write(&file, b"not an image").unwrap();
        let mut tool = start();
        let out = tool
            .execute([OsStr::new("-json"), OsStr::new("-FileName"), file.as_os_str()], T)
            .unwrap();
        assert!(out.stdout.contains("Emma's photo Ünïcode 0001.txt"), "{out:?}");
    }

    #[test]
    fn errors_are_returned_and_the_session_continues() {
        let dir = tempfile::tempdir().unwrap();
        let mut tool = start();
        let out = tool.execute([dir.path().join("missing.jpg").as_os_str()], T).unwrap();
        assert!(
            out.stderr.contains("not found") || out.stderr.contains("File not found"),
            "{out:?}"
        );
        assert_eq!(tool.execute(["-ver"], T).unwrap().stdout.trim(), bundled_version());
    }

    #[test]
    fn line_breaks_in_arguments_are_refused() {
        let mut tool = start();
        assert!(matches!(tool.execute(["-ver\n-o"], T), Err(Error::LineBreak(_))));
        assert_eq!(tool.execute(["-ver"], T).unwrap().stdout.trim(), bundled_version());
    }

    #[test]
    fn a_program_that_does_not_exist_cannot_start() {
        let dir = tempfile::tempdir().unwrap();
        let r = ExifTool::start(&ExifToolCommand::direct(dir.path().join("nope.exe")));
        assert!(matches!(r, Err(Error::Start { .. })));
    }

    #[test]
    fn time_limits() {
        assert_eq!(command_timeout(0), Duration::from_secs(30));
        assert_eq!(command_timeout(1000), Duration::from_secs(230));
        assert!(Error::Timeout { seconds: 30 }.to_string().contains("30 seconds"));
    }

    /// A stand-in for ExifTool that never answers. The arguments RGScan adds after it are
    /// ignored (`rem` on Windows, `$1…` on Unix).
    fn silent_program() -> ExifToolCommand {
        if cfg!(windows) {
            ExifToolCommand {
                program: "cmd.exe".into(),
                pre_args: vec!["/d".into(), "/c".into(), "ping -n 20 127.0.0.1 >nul & rem".into()],
            }
        } else {
            ExifToolCommand {
                program: "sh".into(),
                pre_args: vec!["-c".into(), "exec sleep 20".into(), "sh".into()],
            }
        }
    }

    #[test]
    fn a_program_that_never_answers_times_out_and_is_stopped() {
        let started = Instant::now();
        let r = ExifTool::start_with_timeout(&silent_program(), Duration::from_millis(1500));
        let elapsed = started.elapsed();
        assert!(matches!(r, Err(Error::Timeout { .. })), "{:?}", r.err().map(|e| e.to_string()));
        assert!(elapsed >= Duration::from_millis(1500), "{elapsed:?}");
        assert!(elapsed < Duration::from_secs(10), "{elapsed:?}");
    }
}
