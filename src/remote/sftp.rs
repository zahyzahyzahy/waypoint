//! SFTP through the system's OpenSSH `sftp`, which comes with Windows 10 and later, every Mac and
//! nearly every Linux. Your own SSH setup is used as it is: keys, the agent, `~/.ssh/config` and
//! known hosts. A password goes to it through `askpass`, never on a command line.
//!
//! A server's key is trusted the first time (and remembered in your known hosts, as `ssh` does);
//! a server whose key has changed since is refused, which is what protects against someone
//! pretending to be it.

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::askpass;
use super::{listing, split_last, Item, Profile, Provider};

pub struct Sftp {
    target: String,
    port: u16,
    key_file: String,
    secret: String,
}

impl Sftp {
    pub fn new(profile: &Profile, secret: String) -> Sftp {
        let target = if profile.user.is_empty() { profile.host.clone() } else { format!("{}@{}", profile.user, profile.host) };
        Sftp { target, port: profile.port_or_default(), key_file: profile.key_file.clone(), secret }
    }

    fn command(&self, password: Option<&askpass::Server>) -> Command {
        let mut command = Command::new(if cfg!(windows) { "sftp.exe" } else { "sftp" });
        // Before -b, which turns "batch mode" on: ssh keeps the first value it's given, and batch
        // mode would refuse to ask for a password at all.
        if password.is_some() {
            command.args(["-o", "BatchMode=no"]);
        }
        command.args(["-b", "-", "-P", &self.port.to_string()]);
        // One password try per connection, so a wrong one can't lock an account by itself.
        command.args(["-o", "StrictHostKeyChecking=accept-new", "-o", "ConnectTimeout=20", "-o", "ServerAliveInterval=15", "-o", "ServerAliveCountMax=4", "-o", "NumberOfPasswordPrompts=1"]);
        if !self.key_file.trim().is_empty() {
            command.arg("-i").arg(self.key_file.trim());
        }
        // "--": the server is never taken for an option, whatever it's called.
        command.arg("--").arg(&self.target).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        if let Some(server) = password {
            server.apply(&mut command);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        command
    }

    /// Runs a few sftp commands in one connection. `watch` and `progress` follow a download.
    fn run(&self, commands: &[String], watch: Option<(&Path, &mut dyn FnMut(u64) -> bool)>) -> Result<String, String> {
        let server = (!self.secret.is_empty()).then(|| askpass::Server::start(self.secret.clone())).flatten();
        let mut child = self.command(server.as_ref()).spawn().map_err(|_| "This needs the sftp program (part of OpenSSH), which wasn't found.".to_owned())?;
        if let Some(mut stdin) = child.stdin.take() {
            let script: String = commands.iter().map(|command| format!("{command}\n")).collect();
            let _ = stdin.write_all(script.as_bytes());
        }
        let mut stdout = child.stdout.take();
        let mut stderr = child.stderr.take();
        let out = std::thread::spawn(move || {
            let mut text = String::new();
            if let Some(stdout) = stdout.as_mut() {
                let _ = stdout.read_to_string(&mut text);
            }
            text
        });
        let err = std::thread::spawn(move || {
            let mut text = String::new();
            if let Some(stderr) = stderr.as_mut() {
                let _ = stderr.read_to_string(&mut text);
            }
            text
        });
        let mut watch = watch;
        let mut told = Instant::now();
        let status = loop {
            if let Ok(Some(status)) = child.try_wait() {
                break status;
            }
            if let Some((file, progress)) = watch.as_mut() {
                if told.elapsed() >= Duration::from_millis(100) {
                    told = Instant::now();
                    if !progress(std::fs::metadata(file).map_or(0, |meta| meta.len())) {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(crate::fsops::STOPPED.to_owned());
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let (out, err) = (out.join().unwrap_or_default(), err.join().unwrap_or_default());
        if status.success() {
            Ok(out)
        } else {
            Err(describe(&err))
        }
    }
}

/// A path as sftp's commands take it: in quotes, which also keeps * and ? from being patterns.
fn quoted(path: &str) -> Result<String, String> {
    if path.contains(['\r', '\n']) {
        return Err("That name can't be used over SFTP.".into());
    }
    Ok(format!("\"{}\"", path.replace('\\', "\\\\").replace('"', "\\\"")))
}

/// A local path for sftp: forward slashes, which it takes on every system.
fn local(path: &Path) -> Result<String, String> {
    // Windows paths with forward slashes, which sftp takes; on Mac and Linux a backslash is part
    // of a name and stays.
    let text = path.to_string_lossy();
    quoted(&if cfg!(windows) { text.replace('\\', "/") } else { text.into_owned() })
}

/// What went wrong, from what ssh and sftp said.
fn describe(said: &str) -> String {
    let lower = said.to_lowercase();
    let plain = if lower.contains("permission denied (") || lower.contains("too many authentication failures") {
        "The server refused the sign-in. Check the user name, password or key."
    } else if lower.contains("host key verification failed") || lower.contains("remote host identification has changed") {
        "The server's identity has changed since it was last connected to, so it wasn't trusted. If it was changed on purpose, remove its old key from your known hosts."
    } else if lower.contains("could not resolve hostname") {
        "The server's name couldn't be found. Check the address."
    } else if lower.contains("connection refused") {
        "The server refused the connection. Check the port, and that it offers SFTP."
    } else if lower.contains("timed out") {
        "The server didn't answer, so this was given up on."
    } else if lower.contains("no such file") {
        "That isn't on the server."
    } else if lower.contains("permission denied") {
        "This sign-in isn't allowed to do that here."
    } else if lower.contains("failure") && lower.contains("rename") {
        "Something with that name already exists, or the server wouldn't rename it."
    } else if lower.contains("connection closed") || lower.contains("broken pipe") || lower.contains("connection reset") {
        "The connection dropped."
    } else {
        ""
    };
    if !plain.is_empty() {
        return plain.to_owned();
    }
    said.lines().map(str::trim).rfind(|line| !line.is_empty() && !line.starts_with("sftp>")).unwrap_or("The server didn't answer as expected.").to_owned()
}

impl Provider for Sftp {
    fn list(&self, dir: &str) -> Result<Vec<Item>, String> {
        let out = self.run(&[format!("ls -la {}", quoted(dir)?)], None)?;
        Ok(out
            .lines()
            .filter(|line| !line.starts_with("sftp>"))
            .filter_map(listing::ls_line)
            .map(|mut item| {
                // Some versions give each name with its folder in front.
                if let Some((_, name)) = item.name.rsplit_once('/') {
                    item.name = name.to_owned();
                }
                item
            })
            .filter(|item| !matches!(item.name.as_str(), "." | ".."))
            .collect())
    }

    fn download(&self, path: &str, to: &Path, _size: u64, progress: &mut dyn FnMut(u64) -> bool) -> Result<(), String> {
        self.run(&[format!("get {} {}", quoted(path)?, local(to)?)], Some((to, progress))).map(|_| ())
    }

    fn upload(&self, from: &Path, path: &str, progress: &mut dyn FnMut(u64) -> bool) -> Result<(), String> {
        let (dir, name) = split_last(path);
        let partial = super::join(dir, &format!(".{name}.waypoint-partial"));
        if !progress(0) {
            return Err(crate::fsops::STOPPED.to_owned());
        }
        // Sent under a temporary name, then renamed in the same connection once whole. A name
        // taken meanwhile is checked just before (some servers' rename replaces).
        if let Err(error) = self.run(&[format!("put {} {}", local(from)?, quoted(&partial)?)], None) {
            let _ = self.run(&[format!("rm {}", quoted(&partial)?)], None);
            return Err(error);
        }
        let renamed = self.rename(&partial, path);
        if renamed.is_err() {
            let _ = self.run(&[format!("rm {}", quoted(&partial)?)], None);
        }
        progress(std::fs::metadata(from).map_or(0, |meta| meta.len()));
        renamed
    }

    fn make_folder(&self, path: &str) -> Result<(), String> {
        self.run(&[format!("mkdir {}", quoted(path)?)], None).map(|_| ())
    }

    fn rename(&self, from: &str, to: &str) -> Result<(), String> {
        // A file gets its new name as a second name ("hard link"), which the server refuses if the
        // name is taken, and then loses the old one: never replacing anything, in one connection.
        // sftp's own rename can replace on servers that offer it, so it's only used where that
        // can't be done (folders, servers without links), after checking the name is free.
        if self.run(&[format!("ln {} {}", quoted(from)?, quoted(to)?), format!("rm {}", quoted(from)?)], None).is_ok() {
            return Ok(());
        }
        if self.stat(to)?.is_some() {
            return Err("Something with that name already exists.".into());
        }
        if self.stat(from)?.is_none() {
            // The link was made and the old name removed, but the answer was lost.
            return Ok(());
        }
        self.run(&[format!("rename {} {}", quoted(from)?, quoted(to)?)], None).map(|_| ())
    }

    fn remove(&self, path: &str, is_dir: bool) -> Result<(), String> {
        self.run(&[format!("{} {}", if is_dir { "rmdir" } else { "rm" }, quoted(path)?)], None).map(|_| ())
    }
}
