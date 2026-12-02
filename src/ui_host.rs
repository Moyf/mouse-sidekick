use serde::{Deserialize, Serialize};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
};

#[derive(Serialize, Deserialize)]
pub enum Request {
    Apply(crate::config::Preferences),
    Command(usize),
    DeleteImage(usize),
    Rename { index: usize, name: String },
    Import { path: String, sound: bool },
}
#[derive(Serialize, Deserialize)]
pub struct Reply {
    pub preferences: crate::config::Preferences,
    pub error: Option<String>,
}

/// UI is a separate process: a GPU/driver or window-loop failure must not block
/// global input or prevent the presentation process from restoring the cursor.
pub struct Host {
    child: Child,
    input: Option<ChildStdin>,
    pub requests: Receiver<Request>,
}
impl Host {
    pub fn start(section: usize) -> Result<Self, Box<dyn std::error::Error>> {
        crate::config::save()?;
        let mut child = Command::new(std::env::current_exe()?)
            .args(["--egui", &section.to_string()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let input = child.stdin.take();
        let output = child.stdout.take().ok_or("UI stdout missing")?;
        let (send, requests) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if let Ok(request) = serde_json::from_str(&line)
                    && send.send(request).is_err()
                {
                    break;
                }
            }
        });
        Ok(Self {
            child,
            input,
            requests,
        })
    }
    pub fn alive(&mut self) -> bool {
        self.child.try_wait().is_ok_and(|status| status.is_none())
    }
    pub fn reply(&mut self, error: Option<String>) {
        let preferences = crate::config::CONFIG
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .clone();
        if let Some(input) = self.input.as_mut()
            && let Ok(json) = serde_json::to_string(&Reply { preferences, error })
        {
            let _ = writeln!(input, "{json}");
            let _ = input.flush();
        }
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        self.input.take(); // EOF closes egui even with a panel open.
        for _ in 0..40 {
            if !self.alive() {
                return;
            }
            thread::sleep(std::time::Duration::from_millis(25));
        }
        let _ = self.child.kill();
        let _ = self.child.wait(); // Only our own UI child.
    }
}
