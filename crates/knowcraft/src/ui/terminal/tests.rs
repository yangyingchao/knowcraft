// SPDX-License-Identifier: MIT

use super::*;
use std::time::{Duration, Instant};

#[test]
fn spawn_reaped_starts_children_off_the_ui_thread_and_reaps_them() {
    let (started_on_ui_thread, pid, missing) = std::thread::spawn(|| {
        crate::util::ui_thread::mark();
        let (sender, receiver) = std::sync::mpsc::channel();
        let exited = futures_lite::future::block_on(spawn_reaped(move || {
            let on_ui_thread = crate::util::ui_thread::is_current();
            let child = Command::new("/bin/sh")
                .args(["-c", "exit 0"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|error| error.to_string())?;
            let _ = sender.send((on_ui_thread, child.id()));
            Ok(child)
        }));
        assert_eq!(exited, Ok(()));
        let (started_on_ui_thread, pid) = receiver.recv().expect("started child");
        let missing = futures_lite::future::block_on(spawn_reaped(|| {
            Command::new("/nonexistent/knowcraft-terminal")
                .spawn()
                .map_err(|error| format!("{:?}", error.kind()))
        }));
        (started_on_ui_thread, pid, missing)
    })
    .join()
    .expect("UI thread");
    assert!(!started_on_ui_thread, "children start on the reaper thread");
    assert_eq!(missing, Err("NotFound".to_owned()));

    let parent = format!("PPid:\t{}\n", std::process::id());
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let Ok(status) = std::fs::read_to_string(format!("/proc/{pid}/status")) else {
            return;
        };
        if !status.contains(&parent) {
            return;
        }
        if Instant::now() >= deadline {
            let state = status
                .lines()
                .find(|line| line.starts_with("State:"))
                .unwrap_or("State: unknown");
            panic!("child {pid} was not reaped; last {state}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
