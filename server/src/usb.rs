//! Windows ADB discovery and owned USB port forwarding.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

const CALL_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Missing,
    Searching,
    Unauthorized,
    Offline,
    Ready,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Probe {
    pub state: State,
    pub message: Option<String>,
    pub address: Option<String>,
}

impl Probe {
    fn new(state: State, message: impl Into<Option<String>>) -> Self {
        Self {
            state,
            message: message.into(),
            address: None,
        }
    }
}

#[derive(Debug)]
struct Device {
    serial: String,
    state: String,
}

/// Retains ownership of the one forwarding rule created by this instance.
pub struct UsbBackend {
    adb: Option<PathBuf>,
    forward: Option<(String, u16)>,
    runner: Box<dyn AdbRunner>,
}

trait AdbRunner: Send {
    fn run(
        &mut self,
        adb: &Path,
        args: &[&str],
        timeout: Duration,
    ) -> Result<std::process::Output, String>;
}

struct SystemRunner;
impl AdbRunner for SystemRunner {
    fn run(
        &mut self,
        adb: &Path,
        args: &[&str],
        timeout: Duration,
    ) -> Result<std::process::Output, String> {
        run(adb, args, timeout)
    }
}

impl UsbBackend {
    pub fn new() -> Self {
        Self {
            adb: find_adb(),
            forward: None,
            runner: Box::new(SystemRunner),
        }
    }

    #[cfg(test)]
    fn with_runner(adb: Option<PathBuf>, runner: Box<dyn AdbRunner>) -> Self {
        Self {
            adb,
            forward: None,
            runner,
        }
    }

    pub fn clear(&mut self) {
        if let (Some(adb), Some((serial, port))) = (&self.adb, self.forward.take()) {
            let _ = self.runner.run(
                adb,
                &["-s", &serial, "forward", "--remove", &format!("tcp:{port}")],
                CALL_TIMEOUT,
            );
        }
    }

    pub fn probe(&mut self) -> Probe {
        self.clear();
        let Some(adb) = self.adb.clone().or_else(find_adb) else {
            return Probe::new(
                State::Missing,
                Some("Android platform-tools (adb) was not found".into()),
            );
        };
        self.adb = Some(adb.clone());
        let output = match self.runner.run(&adb, &["devices"], CALL_TIMEOUT) {
            Ok(o) if o.status.success() => o,
            Ok(o) => {
                return Probe::new(
                    State::Error,
                    Some(format!(
                        "adb devices failed: {}",
                        String::from_utf8_lossy(&o.stderr).trim()
                    )),
                )
            }
            Err(e) => return Probe::new(State::Error, Some(e)),
        };
        let devices = parse_devices(&String::from_utf8_lossy(&output.stdout));
        let usb: Vec<_> = devices
            .into_iter()
            .filter(|d| looks_like_usb_serial(&d.serial))
            .collect();
        let selected = match self.runner.run(&adb, &["-d", "get-serialno"], CALL_TIMEOUT) {
            Ok(o) if o.status.success() => {
                Some(String::from_utf8_lossy(&o.stdout).trim().to_string())
            }
            Ok(o) => {
                let err = String::from_utf8_lossy(&o.stderr).to_ascii_lowercase();
                if err.contains("more than one device") || err.contains("more than one emulator") {
                    return Probe::new(
                        State::Error,
                        Some("Disconnect all but one USB phone".into()),
                    );
                }
                None
            }
            Err(_) => None,
        };
        if selected.as_deref().is_some_and(str::is_empty) {
            return Probe::new(
                State::Error,
                Some("adb did not identify the USB phone".into()),
            );
        }
        let device = selected.as_ref().and_then(|serial| {
            usb.iter()
                .find(|d| d.serial == *serial && d.state == "device")
        });
        // Only ADB's USB transport selector proves that a ready device is
        // physically attached. A serial-name heuristic is not sufficient.
        let Some(device) = device else {
            if usb.iter().any(|d| d.state == "unauthorized") {
                return Probe::new(
                    State::Unauthorized,
                    Some("Accept the USB debugging prompt on your phone".into()),
                );
            }
            if usb.iter().any(|d| d.state == "offline") {
                return Probe::new(
                    State::Offline,
                    Some(
                        "The USB phone is offline; reconnect the cable or restart USB debugging"
                            .into(),
                    ),
                );
            }
            if selected.is_some() {
                return Probe::new(
                    State::Error,
                    Some("The selected USB phone is not ready in adb".into()),
                );
            }
            return Probe::new(
                State::Missing,
                Some("No Android phone is connected over USB".into()),
            );
        };
        let serial = device.serial.clone();
        let output = match self.runner.run(
            &adb,
            &["-s", &serial, "forward", "tcp:0", "tcp:8080"],
            CALL_TIMEOUT,
        ) {
            Ok(o) if o.status.success() => o,
            Ok(o) => {
                return Probe::new(
                    State::Error,
                    Some(format!(
                        "Could not forward the USB connection: {}",
                        String::from_utf8_lossy(&o.stderr).trim()
                    )),
                )
            }
            Err(e) => return Probe::new(State::Error, Some(e)),
        };
        let port = String::from_utf8_lossy(&output.stdout)
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|p| *p != 0);
        let Some(port) = port else {
            return Probe::new(
                State::Error,
                Some("adb did not return a valid forwarded port".into()),
            );
        };
        self.forward = Some((serial, port));
        Probe {
            state: State::Ready,
            message: None,
            address: Some(format!("127.0.0.1:{port}")),
        }
    }
}

impl Drop for UsbBackend {
    fn drop(&mut self) {
        self.clear();
    }
}

impl Default for UsbBackend {
    fn default() -> Self {
        Self::new()
    }
}

fn parse_devices(text: &str) -> Vec<Device> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() || line.starts_with("List of devices") {
                return None;
            }
            let mut parts = line.split_whitespace();
            let serial = parts.next()?;
            let state = parts.next()?;
            Some(Device {
                serial: serial.to_string(),
                state: state.to_string(),
            })
        })
        .collect()
}

fn looks_like_usb_serial(serial: &str) -> bool {
    !serial.contains(':')
        && !serial.starts_with("emulator-")
        && !serial.contains("._adb-tls-connect._tcp")
        && !serial.starts_with("adb-")
}

fn find_adb() -> Option<PathBuf> {
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
    {
        for candidate in [
            dir.join("adb.exe"),
            dir.join("platform-tools").join("adb.exe"),
        ] {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let candidate = PathBuf::from(local)
            .join("Android")
            .join("Sdk")
            .join("platform-tools")
            .join("adb.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    // Resolve PATH explicitly so absence is reported as `missing`, not as a
    // later process-spawn error. No binary is downloaded or bundled.
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join("adb.exe"))
        .find(|p| p.is_file())
}

fn run(adb: &Path, args: &[&str], timeout: Duration) -> Result<std::process::Output, String> {
    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);
    let make_temp = |suffix: &str| -> Result<(PathBuf, std::fs::File), String> {
        for _ in 0..20 {
            let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("phonecam-adb-{}-{id}.{suffix}", std::process::id()));
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(file) => return Ok((path, file)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("Could not create temporary adb output: {e}")),
            }
        }
        Err("Could not allocate temporary adb output files".into())
    };
    let (stdout_path, stdout_file) = make_temp("out")?;
    let (stderr_path, stderr_file) = match make_temp("err") {
        Ok(v) => v,
        Err(e) => {
            let _ = std::fs::remove_file(stdout_path);
            return Err(e);
        }
    };
    let cleanup = || {
        let _ = std::fs::remove_file(&stdout_path);
        let _ = std::fs::remove_file(&stderr_path);
    };
    let mut command = Command::new(adb);
    let stderr_clone = match stderr_file.try_clone() {
        Ok(f) => f,
        Err(e) => {
            cleanup();
            return Err(format!("Could not prepare adb output: {e}"));
        }
    };
    drop(stderr_file);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout_file))
        .stderr(Stdio::from(stderr_clone));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    let mut child = match command.spawn() {
        Ok(c) => c,
        Err(e) => {
            cleanup();
            return Err(format!("Could not start adb: {e}"));
        }
    };
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let stdout = std::fs::read(&stdout_path)
                    .map_err(|e| format!("Could not read adb output: {e}"));
                let stderr = std::fs::read(&stderr_path)
                    .map_err(|e| format!("Could not read adb error output: {e}"));
                cleanup();
                return Ok(std::process::Output {
                    status,
                    stdout: stdout?,
                    stderr: stderr?,
                });
            }
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                cleanup();
                return Err("adb command timed out".into());
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                cleanup();
                return Err(format!("Could not wait for adb: {e}"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::os::windows::process::ExitStatusExt;

    struct FakeRunner {
        results: VecDeque<Result<std::process::Output, String>>,
        calls: std::sync::Arc<std::sync::Mutex<Vec<Vec<String>>>>,
    }
    impl AdbRunner for FakeRunner {
        fn run(
            &mut self,
            _adb: &Path,
            args: &[&str],
            _timeout: Duration,
        ) -> Result<std::process::Output, String> {
            self.calls
                .lock()
                .unwrap()
                .push(args.iter().map(|s| s.to_string()).collect());
            self.results
                .pop_front()
                .unwrap_or_else(|| Err("unexpected adb call".into()))
        }
    }
    fn output(stdout: &str) -> Result<std::process::Output, String> {
        Ok(std::process::Output {
            status: std::process::ExitStatus::from_raw(0),
            stdout: stdout.as_bytes().to_vec(),
            stderr: vec![],
        })
    }
    fn failed(stderr: &str) -> Result<std::process::Output, String> {
        Ok(std::process::Output {
            status: std::process::ExitStatus::from_raw(1),
            stdout: vec![],
            stderr: stderr.as_bytes().to_vec(),
        })
    }

    #[test]
    fn parses_device_states_and_ignores_header() {
        let devices = parse_devices("List of devices attached\nABC123\tdevice product:x\nABC456 unauthorized\nABC789 offline\n");
        assert_eq!(
            devices
                .iter()
                .map(|d| (d.serial.as_str(), d.state.as_str()))
                .collect::<Vec<_>>(),
            vec![
                ("ABC123", "device"),
                ("ABC456", "unauthorized"),
                ("ABC789", "offline")
            ]
        );
    }

    #[test]
    fn no_devices_produces_missing_state() {
        assert!(parse_devices("List of devices attached\n").is_empty());
    }

    #[test]
    fn excludes_emulators_and_network_adb_serials() {
        assert!(looks_like_usb_serial("R58M123ABC"));
        assert!(!looks_like_usb_serial("emulator-5554"));
        assert!(!looks_like_usb_serial("192.168.1.9:5555"));
        assert!(!looks_like_usb_serial(
            "adb-ABC123-xy._adb-tls-connect._tcp"
        ));
    }

    #[test]
    fn forwards_selected_usb_serial_and_removes_only_owned_port() {
        let calls = std::sync::Arc::new(std::sync::Mutex::new(vec![]));
        let fake = FakeRunner {
            results: [
                output("List of devices attached\nUSB42 device\n192.168.1.2:5555 device\n"),
                output("USB42\n"),
                output("43217\n"),
                output(""),
            ]
            .into(),
            calls: calls.clone(),
        };
        let mut backend = UsbBackend::with_runner(Some("adb.exe".into()), Box::new(fake));
        let probe = backend.probe();
        assert_eq!(probe.state, State::Ready);
        assert_eq!(probe.address.as_deref(), Some("127.0.0.1:43217"));
        backend.clear();
        assert_eq!(
            *calls.lock().unwrap(),
            vec![
                vec!["devices"],
                vec!["-d", "get-serialno"],
                vec!["-s", "USB42", "forward", "tcp:0", "tcp:8080"],
                vec!["-s", "USB42", "forward", "--remove", "tcp:43217"]
            ]
        );
    }

    #[test]
    fn reprobe_removes_old_forward_before_allocating_the_new_owned_port() {
        let calls = std::sync::Arc::new(std::sync::Mutex::new(vec![]));
        let fake = FakeRunner {
            results: [
                output("List of devices attached\nUSB42 device\n"),
                output("USB42\n"),
                output("42001\n"),
                output(""),
                output("List of devices attached\nUSB42 device\n"),
                output("USB42\n"),
                output("42002\n"),
            ]
            .into(),
            calls: calls.clone(),
        };
        let mut backend = UsbBackend::with_runner(Some("adb.exe".into()), Box::new(fake));
        assert_eq!(backend.probe().address.as_deref(), Some("127.0.0.1:42001"));
        assert_eq!(backend.probe().address.as_deref(), Some("127.0.0.1:42002"));
        let calls = calls.lock().unwrap();
        assert_eq!(
            calls[3],
            vec!["-s", "USB42", "forward", "--remove", "tcp:42001"]
        );
        assert_eq!(calls[4], vec!["devices"]);
    }

    #[test]
    fn unauthorized_and_timeout_are_reported() {
        let fake = FakeRunner {
            results: [output("List of devices attached\nUSB42 unauthorized\n")].into(),
            calls: Default::default(),
        };
        let mut backend = UsbBackend::with_runner(Some("adb.exe".into()), Box::new(fake));
        assert_eq!(backend.probe().state, State::Unauthorized);

        let fake = FakeRunner {
            results: [
                output("List of devices attached\nUSB42 offline\n"),
                Err("no device".into()),
            ]
            .into(),
            calls: Default::default(),
        };
        let mut backend = UsbBackend::with_runner(Some("adb.exe".into()), Box::new(fake));
        assert_eq!(backend.probe().state, State::Offline);

        let fake = FakeRunner {
            results: [Err("adb command timed out".into())].into(),
            calls: Default::default(),
        };
        let mut backend = UsbBackend::with_runner(Some("adb.exe".into()), Box::new(fake));
        assert_eq!(backend.probe().state, State::Error);
    }

    #[test]
    fn multiple_usb_devices_and_adb_failures_are_errors() {
        let fake = FakeRunner {
            results: [
                output("List of devices attached\nUSB1 device\nUSB2 device\n"),
                failed("error: more than one device/emulator"),
            ]
            .into(),
            calls: Default::default(),
        };
        let mut backend = UsbBackend::with_runner(Some("adb.exe".into()), Box::new(fake));
        let probe = backend.probe();
        assert_eq!(probe.state, State::Error);
        assert!(probe.message.unwrap().contains("one USB phone"));

        let fake = FakeRunner {
            results: [failed("adb daemon unavailable")].into(),
            calls: Default::default(),
        };
        let mut backend = UsbBackend::with_runner(Some("adb.exe".into()), Box::new(fake));
        assert_eq!(backend.probe().state, State::Error);
    }

    #[test]
    fn failed_usb_selector_never_forwards_a_serial_that_only_looks_like_usb() {
        let calls = std::sync::Arc::new(std::sync::Mutex::new(vec![]));
        let fake = FakeRunner {
            results: [
                output("List of devices attached\nCUSTOM device\n"),
                failed("no USB device"),
            ]
            .into(),
            calls: calls.clone(),
        };
        let mut backend = UsbBackend::with_runner(Some("adb.exe".into()), Box::new(fake));
        assert_ne!(backend.probe().state, State::Ready);
        assert_eq!(calls.lock().unwrap().len(), 2);
    }

    #[test]
    fn real_command_timeout_kills_and_reaps_the_child() {
        let powershell = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join("System32/WindowsPowerShell/v1.0/powershell.exe");
        let started = Instant::now();
        let result = run(
            &powershell,
            &[
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Start-Sleep -Seconds 10",
            ],
            Duration::from_millis(150),
        );
        assert_eq!(result.unwrap_err(), "adb command timed out");
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
