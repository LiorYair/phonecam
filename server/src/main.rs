//! Command-line receiver, mainly for development and diagnostics.
//!
//! `phonecam-server [--connect HOST[:PORT]] [--test] [--status FILE]`
//! prints one JSON event per line and forwards JSON lines from stdin to the
//! phone as control messages. Phones can also dial the PC on port 8090; a new
//! one waits for `{"approve": true}` (or `false`) on stdin.

use std::io::BufRead;
use std::sync::{Arc, OnceLock};

use phonecam_core::Engine;
use serde_json::Value;

static CONSOLE_ENGINE: OnceLock<Engine> = OnceLock::new();

unsafe extern "system" fn console_shutdown(signal: u32) -> windows::Win32::Foundation::BOOL {
    use windows::Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT, CTRL_CLOSE_EVENT, CTRL_SHUTDOWN_EVENT};
    if matches!(signal, CTRL_C_EVENT | CTRL_BREAK_EVENT | CTRL_CLOSE_EVENT | CTRL_SHUTDOWN_EVENT) {
        if let Some(engine) = CONSOLE_ENGINE.get() {
            engine.shutdown();
        }
    }
    // Continue to the default Windows handler after best-effort cleanup.
    windows::Win32::Foundation::BOOL(0)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let value = |key: &str| args.iter().position(|a| a == key).and_then(|i| args.get(i + 1)).cloned();
    let status_file = value("--status");
    let events = Arc::new(move |event: Value| {
        println!("{event}");
        if let (Some(path), Some(text)) = (&status_file, event.get("text").and_then(Value::as_str)) {
            let _ = std::fs::write(path, text);
        }
    });

    let address = match value("--connect").or_else(|| value("--url")).as_deref().map(phonecam_core::proto::parse_address) {
        Some(Ok(a)) => Some(a),
        Some(Err(e)) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
        None => None,
    };
    let engine = match Engine::start(address, events, None) {
        Ok(e) => e,
        Err(e) => {
            println!("{}", serde_json::json!({ "event": "status", "text": e }));
            std::process::exit(1);
        }
    };
    if args.iter().any(|a| a == "--test") {
        engine.set_test_pattern(true);
    }
    let _ = CONSOLE_ENGINE.set(engine.clone());
    // Windows invokes this on a dedicated thread; the engine's shutdown is
    // synchronized with the background ADB monitor.
    if let Err(error) = unsafe { windows::Win32::System::Console::SetConsoleCtrlHandler(Some(console_shutdown), true) } {
        eprintln!("Could not install USB cleanup handler: {error}");
    }
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        match serde_json::from_str::<Value>(&line) {
            Ok(v) if v.get("quit").and_then(Value::as_bool) == Some(true) => {
                engine.shutdown();
                return;
            }
            Ok(v) if v.get("approve").is_some() => engine.approve(v["approve"].as_bool() == Some(true)),
            Ok(_) => {
                engine.send_control(&line);
            }
            Err(_) => {}
        }
    }
    // stdin closed (e.g. started without a console): keep serving the camera.
    loop {
        std::thread::park();
    }
}
