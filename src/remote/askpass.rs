//! Handing a password to `ssh` without it ever being written down, put in the environment or on a
//! command line, where other programs could read it.
//!
//! `ssh` asks a helper program for passwords (`SSH_ASKPASS`). Waypoint is its own helper: started
//! that way, it connects back to the Waypoint that ran `ssh` over a local connection opened just
//! for this, proves it's the helper that Waypoint started with a one-time code, and is handed the
//! password, which it gives to `ssh` and exits.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// The variable that tells a Waypoint it was started as `ssh`'s password helper.
pub const VARIABLE: &str = "WAYPOINT_ASKPASS";

/// Serves one secret to the helper(s) `ssh` starts, for as long as this lives.
pub struct Server {
    port: u16,
    code: String,
    done: Arc<AtomicBool>,
}

impl Server {
    pub fn start(secret: String) -> Option<Server> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).ok()?;
        listener.set_nonblocking(true).ok()?;
        let port = listener.local_addr().ok()?.port();
        let code = one_time_code();
        let done = Arc::new(AtomicBool::new(false));
        let (wanted, finished) = (code.clone(), done.clone());
        std::thread::spawn(move || {
            // A wrong password is asked for again a few times; more than that isn't answered.
            let mut answered = 0;
            while !finished.load(Ordering::Relaxed) && answered < 4 {
                match listener.accept() {
                    Ok((stream, _)) => {
                        if serve(stream, &wanted, &secret) {
                            answered += 1;
                        }
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(30)),
                }
            }
        });
        Some(Server { port, code, done })
    }

    /// Sets up `command` (an `ssh` or `sftp`) to ask this server for the password.
    pub fn apply(&self, command: &mut Command) {
        // Waypoint itself; the self-checks name the built app, as they run from another program.
        let named = if cfg!(test) { std::env::var_os("WAYPOINT_ASKPASS_PROGRAM").map(std::path::PathBuf::from) } else { None };
        let me = named.or_else(|| crate::update::program().map(std::path::Path::to_path_buf)).unwrap_or_default();
        command.env("SSH_ASKPASS", me).env("SSH_ASKPASS_REQUIRE", "force").env(VARIABLE, format!("{}:{}", self.port, self.code));
        // Older versions only use the helper when they think there's a display.
        if std::env::var_os("DISPLAY").is_none() {
            command.env("DISPLAY", ":0");
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Relaxed);
    }
}

fn serve(stream: TcpStream, wanted: &str, secret: &str) -> bool {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let mut reader = BufReader::new(&stream);
    let mut code = String::new();
    if reader.read_line(&mut code).is_err() || code.trim_end() != wanted {
        return false;
    }
    let mut writer = &stream;
    writer.write_all(secret.as_bytes()).is_ok()
}

/// 32 hex digits no other program can guess: the time, this process and a fresh address in memory,
/// mixed through SHA-256.
fn one_time_code() -> String {
    let mut hasher = crate::hashing::Sha256::default();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let place = Box::new(0u8);
    // Seeded by the system's own random source: a fresh one each time, so the code can't be guessed.
    for _ in 0..4 {
        use std::hash::{BuildHasher, Hasher};
        let mut seeded = std::collections::hash_map::RandomState::new().build_hasher();
        seeded.write_u64(0);
        hasher.update(&seeded.finish().to_le_bytes());
    }
    hasher.update(&now.as_nanos().to_le_bytes());
    hasher.update(&std::process::id().to_le_bytes());
    hasher.update(&(std::ptr::from_ref(&*place) as usize).to_le_bytes());
    hasher.update(format!("{:?}", std::thread::current().id()).as_bytes());
    hasher.finish().iter().take(16).map(|byte| format!("{byte:02x}")).collect()
}

/// Run as `ssh`'s helper: fetches the password and prints it. Gives back the exit code.
pub fn answer(variable: &str) -> i32 {
    let Some((port, code)) = variable.split_once(':') else { return 1 };
    let Ok(port) = port.parse::<u16>() else { return 1 };
    let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) else { return 1 };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    if stream.write_all(format!("{code}\n").as_bytes()).is_err() {
        return 1;
    }
    let mut secret = String::new();
    if stream.read_to_string(&mut secret).is_err() || secret.is_empty() {
        return 1;
    }
    println!("{secret}");
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_password_goes_only_to_the_helper_with_the_right_code() {
        let server = Server::start("s3cret".into()).unwrap();
        let ask = |code: &str| -> String {
            let mut stream = TcpStream::connect(("127.0.0.1", server.port)).unwrap();
            stream.write_all(format!("{code}\n").as_bytes()).unwrap();
            let mut got = String::new();
            let _ = stream.read_to_string(&mut got);
            got
        };
        assert_eq!(ask("wrong"), "");
        assert_eq!(ask(&server.code.clone()), "s3cret");
        assert_ne!(one_time_code(), one_time_code());
    }
}
