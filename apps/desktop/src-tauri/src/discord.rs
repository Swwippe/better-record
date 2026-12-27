//! Shows the app on the person's Discord profile ("Rich Presence").
//!
//! The Discord program listens on a local pipe. Nothing is sent over the
//! network from here, and closing the pipe takes the activity off the profile.

use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

/// The application registered with Discord for this app.
const CLIENT_ID: &str = "1586551813778178050";
const HANDSHAKE: u32 = 0;
const FRAME: u32 = 1;

/// What to show: 0 nothing, 1 open, 2 instant replay on, 3 recording.
#[derive(Default, Debug)]
pub(crate) struct Presence {
    wanted: Arc<AtomicU8>,
    started: OnceLock<()>,
}

impl Presence {
    pub(crate) fn set(&self, state: u8) {
        self.wanted.store(state, Ordering::Release);
        self.started.get_or_init(|| {
            let wanted = Arc::clone(&self.wanted);
            let spawned = std::thread::Builder::new()
                .name("discord".into())
                .spawn(move || run(&wanted));
            if let Err(e) = spawned {
                tracing::warn!("Discord presence is off: {e}");
            }
        });
    }
}

/// Keeps Discord up to date, and tries again while it is not running.
fn run(wanted: &AtomicU8) {
    let mut pipe = None;
    let mut shown = 0;
    let mut waited = 0_u32;
    loop {
        let state = wanted.load(Ordering::Acquire);
        // Sent again now and then, to notice a Discord that was restarted.
        waited += 1;
        if state == 0 {
            pipe = None;
            shown = 0;
        } else if state != shown || waited >= 30 {
            waited = 0;
            let mut open = pipe.take().or_else(connect);
            if let Some(link) = open.as_mut() {
                match send(link, FRAME, &activity(state)) {
                    Ok(()) => {
                        shown = state;
                        pipe = open;
                    }
                    Err(e) => {
                        tracing::debug!("Discord: {e}");
                        shown = 0;
                    }
                }
            } else {
                shown = 0;
            }
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

fn connect() -> Option<std::fs::File> {
    if !cfg!(windows) {
        return None;
    }
    (0..10).find_map(|i| {
        let mut pipe = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(format!(r"\\.\pipe\discord-ipc-{i}"))
            .ok()?;
        let hello = serde_json::json!({ "v": 1, "client_id": CLIENT_ID });
        send(&mut pipe, HANDSHAKE, &hello).ok()?;
        tracing::info!("Discord presence connected");
        Some(pipe)
    })
}

fn activity(state: u8) -> serde_json::Value {
    let doing = match state {
        3 => "Recording",
        2 => "Instant replay on",
        _ => "Ready to record",
    };
    serde_json::json!({
        "cmd": "SET_ACTIVITY",
        "nonce": format!("{state}"),
        "args": {
            "pid": std::process::id(),
            "activity": {
                "details": doing,
                "assets": { "large_image": "logo", "large_text": "Better Record" },
            },
        },
    })
}

/// One message and its answer. Both are a kind, a length, then JSON.
fn send(pipe: &mut (impl Read + Write), kind: u32, body: &serde_json::Value) -> io::Result<()> {
    pipe.write_all(&frame(kind, body))?;
    let mut head = [0; 8];
    pipe.read_exact(&mut head)?;
    let [a, b, c, d, e, f, g, h] = head;
    let length = u32::from_le_bytes([e, f, g, h]);
    let mut answer = Vec::new();
    (&mut *pipe).take(u64::from(length)).read_to_end(&mut answer)?;
    // Kind 2 is Discord hanging up.
    if u32::from_le_bytes([a, b, c, d]) == 2 {
        let why = String::from_utf8_lossy(&answer).into_owned();
        return Err(io::Error::other(why));
    }
    Ok(())
}

fn frame(kind: u32, body: &serde_json::Value) -> Vec<u8> {
    let json = body.to_string().into_bytes();
    let length = u32::try_from(json.len()).unwrap_or(u32::MAX);
    [&kind.to_le_bytes()[..], &length.to_le_bytes(), &json].concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_says_its_kind_and_length() {
        let bytes = frame(FRAME, &activity(3));
        assert_eq!(bytes[..4], [1, 0, 0, 0]);
        assert_eq!(bytes.len() - 8, usize::from(u16::from_le_bytes([bytes[4], bytes[5]])));
        assert!(String::from_utf8_lossy(&bytes[8..]).contains("Recording"));
    }
}
