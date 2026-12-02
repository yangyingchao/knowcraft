// SPDX-License-Identifier: MIT

//! The shell behind an embedded terminal: a pty, the threads that read it and
//! reap it, and the events a pane drains each frame.

use std::{
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::Duration,
};

use pty_process::blocking::{Command as PtyCommand, Pty};
use rustix::process::{Pid, Signal, kill_process_group};

/// How the shell reported its end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ExitReport {
    /// The shell exited with this status.
    Code(i32),
    /// The shell was killed by this signal.
    Signal(i32),
}

/// What a session reports to its pane.
pub(super) enum SessionEvent {
    Output(Vec<u8>),
    Exited(ExitReport),
}

/// One read's worth of output; a screen redraw never exceeds it.
const READ_BUFFER: usize = 16 * 1024;
/// What a shell is told to expect, when the terminfo database has it: the pane
/// paints direct color, and this entry is the one written for it.
const PREFERRED_TERMINAL_TYPE: &str = "xterm-24bits";
const FALLBACK_TERMINAL_TYPE: &str = "xterm-256color";
/// Where ncurses looks for the terminfo database after `TERMINFO_DIRS`.
const TERMINFO_DIRECTORIES: [&str; 3] = ["/etc/terminfo", "/lib/terminfo", "/usr/share/terminfo"];
/// How long a shell that ignored `SIGHUP` keeps running before it is killed.
pub(super) const HANGUP_GRACE: Duration = Duration::from_secs(2);

pub(super) struct Session {
    pty: Pty,
    /// Absent only if the spawn reported no usable process id.
    pid: Option<Pid>,
    events: Receiver<SessionEvent>,
}

impl Session {
    /// Starts `program` on a pty sized `rows` by `cols`, in `directory`, with the
    /// launcher's environment plus the variables a terminal sets.
    pub(super) fn spawn(
        program: &Path,
        directory: Option<&Path>,
        rows: u16,
        cols: u16,
    ) -> std::io::Result<Self> {
        let (pty, pts) = pty_process::blocking::open().map_err(io_error)?;
        let mut command = PtyCommand::new(program)
            .env("TERM", terminal_type())
            .env("COLORTERM", "truecolor");
        if let Some(directory) = directory {
            command = command.current_dir(directory);
        }
        let command = restore_gdk_debug(command);
        pty.resize(pty_process::Size::new(rows, cols))
            .map_err(io_error)?;
        let child = command.spawn(pts).map_err(io_error)?;
        // A session leader's process group is its own pid, which is what the
        // hangup and the kill address.
        let pid = i32::try_from(child.id()).ok().and_then(Pid::from_raw);
        let (sender, events) = mpsc::channel();
        spawn_reader(&pty, sender.clone())?;
        spawn_reaper(child, sender);
        Ok(Self { pty, pid, events })
    }

    /// The next output or exit the shell produced, when one is waiting.
    pub(super) fn poll(&self) -> Option<SessionEvent> {
        match self.events.try_recv() {
            Ok(event) => Some(event),
            Err(TryRecvError::Empty | TryRecvError::Disconnected) => None,
        }
    }

    pub(super) fn write(&self, bytes: &[u8]) {
        let mut pty = &self.pty;
        if let Err(error) = pty.write_all(bytes) {
            tracing::warn!(%error, "unable to write to the terminal");
        }
    }

    pub(super) fn resize(&self, rows: u16, cols: u16) {
        if let Err(error) = self.pty.resize(pty_process::Size::new(rows, cols)) {
            tracing::warn!(%error, "unable to resize the terminal");
        }
    }

    /// Asks the shell's session to hang up, as closing a terminal window does.
    pub(super) fn hang_up(&self) {
        self.signal(Signal::HUP);
    }

    /// Ends a shell that ignored the hangup.
    pub(super) fn kill(&self) {
        self.signal(Signal::KILL);
    }

    fn signal(&self, signal: Signal) {
        let Some(pid) = self.pid else {
            return;
        };
        if let Err(error) = kill_process_group(pid, signal) {
            // A shell that already exited is the common case, not a failure.
            tracing::debug!(%error, signal = ?signal, "terminal shell is gone");
        }
    }
}

/// The child is a session leader, so its process group is its own pid.
fn spawn_reader(pty: &Pty, sender: mpsc::Sender<SessionEvent>) -> std::io::Result<()> {
    // The duplicate shares the pty's open file description, so the pane keeps
    // writing and resizing through its own handle.
    let reader = File::from(rustix::io::dup(pty)?);
    thread::Builder::new()
        .name("knowcraft-terminal-reader".into())
        .spawn(move || {
            let mut buffer = vec![0u8; READ_BUFFER];
            loop {
                match (&reader).read(&mut buffer) {
                    Ok(0) => break,
                    Ok(read) => {
                        if sender
                            .send(SessionEvent::Output(buffer[..read].to_vec()))
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                    // Linux reports the slave's exit as EIO on the master.
                    Err(_) => break,
                }
            }
        })
        .map(|_| ())
}

fn spawn_reaper(child: std::process::Child, sender: mpsc::Sender<SessionEvent>) {
    let spawned = thread::Builder::new()
        .name("knowcraft-terminal-reaper".into())
        .spawn(move || {
            let mut child = child;
            let report = exit_report(child.wait());
            let _ = sender.send(SessionEvent::Exited(report));
        });
    if let Err(error) = spawned {
        tracing::warn!(%error, "unable to watch the terminal shell");
    }
}

/// The reaper's report. A status that cannot be read at all is reported the
/// way a signalled child is, so the banner never claims a made-up code.
fn exit_report(result: std::io::Result<std::process::ExitStatus>) -> ExitReport {
    use std::os::unix::process::ExitStatusExt;
    match result.map(|status| (status.code(), status.signal())) {
        Ok((Some(code), _)) => ExitReport::Code(code),
        Ok((None, Some(signal))) => ExitReport::Signal(signal),
        Ok((None, None)) | Err(_) => ExitReport::Signal(0),
    }
}

/// Launched programs get the `GDK_DEBUG` Knowcraft started with, not the
/// `no-portals` override it added for its own D-Bus service activation. This is
/// the rule `child_environment::restore_command` applies to `std` commands,
/// which cannot reach the command type `pty-process` spawns.
fn restore_gdk_debug(command: PtyCommand) -> PtyCommand {
    const GDK_DEBUG: &str = "GDK_DEBUG";
    let name = knowcraft_core::file_providers::ORIGINAL_GDK_DEBUG;
    let Some(original) = std::env::var_os(name) else {
        return command;
    };
    let command = command.env_remove(name);
    if original.is_empty() {
        command.env_remove(GDK_DEBUG)
    } else {
        command.env(GDK_DEBUG, original)
    }
}

fn io_error(error: pty_process::Error) -> std::io::Error {
    std::io::Error::other(error)
}

/// The direct-color entry when the database has it, so programs that color by
/// `TERM` get the color the pane can paint; otherwise the 256-color entry.
fn terminal_type() -> &'static str {
    if terminfo_exists(PREFERRED_TERMINAL_TYPE) {
        PREFERRED_TERMINAL_TYPE
    } else {
        FALLBACK_TERMINAL_TYPE
    }
}

/// Whether the terminfo database holds `name`, as ncurses would find it.
fn terminfo_exists(name: &str) -> bool {
    let Some(first) = name.as_bytes().first() else {
        return false;
    };
    let letter = char::from(*first).to_string();
    let hashed = format!("{first:02x}");
    terminfo_roots().into_iter().any(|root| {
        root.join(&letter).join(name).exists() || root.join(&hashed).join(name).exists()
    })
}

/// The directories ncurses reads, in its own order: an explicit `TERMINFO`, the
/// user's own entries, `TERMINFO_DIRS`, then the compiled-in list.
fn terminfo_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(root) = std::env::var_os("TERMINFO") {
        roots.push(PathBuf::from(root));
    }
    if let Some(home) = std::env::var_os("HOME") {
        roots.push(Path::new(&home).join(".terminfo"));
    }
    if let Some(list) = std::env::var_os("TERMINFO_DIRS") {
        roots.extend(
            list.to_string_lossy()
                .split(':')
                .filter(|entry| !entry.is_empty())
                .map(PathBuf::from),
        );
    }
    // A hashed database names the same subdirectory after the first byte in hex.
    roots.extend(TERMINFO_DIRECTORIES.map(PathBuf::from));
    roots
}
