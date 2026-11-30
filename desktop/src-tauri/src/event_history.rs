use serde_json::Value;

/// A current-state snapshot, not a rolling log that can evict HELLO while
/// leaving the camera streaming. Sequence numbers reconcile live IPC events
/// with a snapshot requested at the same time.
#[derive(Default)]
pub struct EventHistory {
    sequence: u64,
    events: Vec<Value>,
}

fn connection(kind: &str) -> bool {
    matches!(
        kind,
        "searching" | "connecting" | "pairing" | "connected" | "disconnected" | "fatal"
    )
}

fn session(kind: &str) -> bool {
    matches!(kind, "hello" | "state" | "stats" | "decoder" | "approve")
}

impl EventHistory {
    pub fn push(&mut self, mut event: Value) -> Value {
        self.sequence += 1;
        event["_sequence"] = self.sequence.into();
        let kind = event["event"].as_str().unwrap_or("");
        self.events.retain(|old| {
            let previous = old["event"].as_str().unwrap_or("");
            if previous == kind || (connection(kind) && connection(previous)) {
                return false;
            }
            if matches!(kind, "connecting" | "disconnected" | "fatal") && session(previous) {
                return false;
            }
            if kind == "connected" && previous == "approve" {
                return false;
            }
            // HELLO contains a complete state, superseding older STATE.
            !(kind == "hello" && previous == "state")
        });
        // Discovery advertisements are transient and not needed to restore UI.
        if kind != "found" {
            self.events.push(event.clone());
        }
        event
    }

    pub fn snapshot(&self) -> Vec<Value> {
        self.events.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn preserves_controls_and_live_phase_through_long_streams() {
        let mut h = EventHistory::default();
        h.push(json!({"event":"connected"}));
        h.push(json!({"event":"hello", "data":{"lenses":[{"id":"0"}]}}));
        for n in 0..1000 {
            h.push(json!({"event":"stats", "fps":n}));
            h.push(json!({"event":"usb", "state":"ready"}));
        }
        assert_eq!(h.snapshot().len(), 4);
        assert!(h.snapshot().iter().any(|e| e["event"] == "hello"));
        assert!(h
            .snapshot()
            .windows(2)
            .all(|p| p[0]["_sequence"].as_u64() < p[1]["_sequence"].as_u64()));
    }

    #[test]
    fn disconnect_drops_old_phone_but_keeps_global_state() {
        let mut h = EventHistory::default();
        for kind in [
            "camera",
            "identity",
            "usb",
            "connected",
            "hello",
            "state",
            "stats",
            "approve",
            "disconnected",
        ] {
            h.push(json!({"event":kind}));
        }
        assert_eq!(
            h.snapshot()
                .iter()
                .map(|e| e["event"].as_str().unwrap())
                .collect::<Vec<_>>(),
            vec!["camera", "identity", "usb", "disconnected"]
        );
    }
}
