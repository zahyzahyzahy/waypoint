//! Running the system's `curl` for FTP, FTPS, WebDAV and S3. It's on every Windows since 2018,
//! every Mac and nearly every Linux, and keeps Waypoint free of a network library. Sign-ins go to
//! it through a pipe (`-K -`), never on its command line where other programs could see them.

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What a call to curl is told beyond its address.
#[derive(Default, Clone)]
pub struct Call {
    pub args: Vec<String>,
    /// Lines of curl's own config, handed over through the pipe: the sign-in, mostly.
    pub config: Vec<String>,
    /// Bytes per second, 0 for no limit.
    pub limit: u64,
}

impl Call {
    pub fn new(url: &str) -> Call {
        Call { args: vec![url.to_owned()], ..Call::default() }
    }

    pub fn arg(mut self, arg: impl Into<String>) -> Call {
        self.args.push(arg.into());
        self
    }


    /// The sign-in, as `user:password` (or an access key and secret).
    pub fn sign_in(mut self, user: &str, secret: &str) -> Call {
        if !user.is_empty() || !secret.is_empty() {
            self.config.push(format!("user = \"{}\"", quoted(&format!("{user}:{secret}"))));
        }
        self
    }

    pub fn config(mut self, line: impl Into<String>) -> Call {
        self.config.push(line.into());
        self
    }
}

/// Text inside a curl config line's quotes. Line breaks would end the line and start another of
/// curl's settings, so they're written as curl's escapes.
pub fn quoted(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\r', "\\r")
}

fn program() -> &'static str {
    if cfg!(windows) {
        "curl.exe"
    } else {
        "curl"
    }
}

/// What every call gets: no progress chatter, errors told, and a call that stops getting anywhere
/// is given up on rather than waited on for ever.
fn base(call: &Call, command: &mut Command) {
    // --path-as-is: a path is sent exactly as given, never tidied ("a/.." would otherwise become
    // the folder above, a different place from the one meant).
    command.args(["--silent", "--show-error", "--connect-timeout", "20", "--speed-limit", "1", "--speed-time", "90", "-K", "-"]);
    // curl won't sign S3 requests with it; S3 names never hold ".." here anyway (`remote::split`).
    if !call.config.iter().any(|line| line.starts_with("aws-sigv4")) {
        command.arg("--path-as-is");
    }
    if call.limit > 0 {
        command.arg("--limit-rate").arg(call.limit.to_string());
    }
    command.args(&call.args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // No console window flashing up.
    }
}

/// Runs curl and gives back what it printed. A failure is described plainly.
pub fn run(call: &Call) -> Result<Vec<u8>, String> {
    let mut command = Command::new(program());
    base(call, &mut command);
    let mut child = command.spawn().map_err(|_| "This needs the curl program, which wasn't found.".to_owned())?;
    send_config(&mut child, call);
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(describe(output.status.code(), &String::from_utf8_lossy(&output.stderr)))
    }
}

fn send_config(child: &mut std::process::Child, call: &Call) {
    if let Some(mut stdin) = child.stdin.take() {
        let text: String = call.config.iter().map(|line| format!("{line}\n")).collect();
        let _ = stdin.write_all(text.as_bytes());
    }
}

/// Runs curl for an HTTP request and gives back the status and the body. Statuses aren't failures
/// here; the caller says what each means.
pub fn http(call: &Call) -> Result<(u16, Vec<u8>), String> {
    const MARK: &str = "\n\u{1}waypoint-status:";
    let call = call.clone().arg("-w").arg(format!("{MARK}%{{http_code}}"));
    let out = run(&call)?;
    let text_at = out.windows(MARK.len()).rposition(|window| window == MARK.as_bytes()).ok_or("The server's answer couldn't be read.")?;
    let status = String::from_utf8_lossy(&out[text_at + MARK.len()..]).trim().parse::<u16>().unwrap_or(0);
    Ok((status, out[..text_at].to_vec()))
}

/// Runs a transfer, telling `progress` how many bytes are done and stopping if it says so.
/// `watch` is a local file whose size is the progress (a download); otherwise curl's own progress
/// bar is read, as a share of `total`.
pub fn transfer(call: &Call, watch: Option<&Path>, total: u64, progress: &mut dyn FnMut(u64) -> bool) -> Result<Vec<u8>, String> {
    let mut command = Command::new(program());
    base(call, &mut command);
    if watch.is_none() {
        // The bar is the only progress curl gives for an upload. --silent above hides it, so it's
        // turned back on here.
        command.args(["--no-silent", "--progress-bar"]);
    }
    let mut child = command.spawn().map_err(|_| "This needs the curl program, which wasn't found.".to_owned())?;
    send_config(&mut child, call);
    let errors = Arc::new(Mutex::new(Vec::<u8>::new()));
    let stderr = child.stderr.take();
    let collected = errors.clone();
    let reader = std::thread::spawn(move || {
        let Some(mut stderr) = stderr else { return };
        let mut piece = [0u8; 4096];
        while let Ok(read) = stderr.read(&mut piece) {
            if read == 0 {
                break;
            }
            if let Ok(mut all) = collected.lock() {
                all.extend_from_slice(&piece[..read]);
                // Only the end matters for the bar; keep the rest small.
                if all.len() > 64 << 10 {
                    let cut = all.len() - (16 << 10);
                    all.drain(..cut);
                }
            }
        }
    });
    let mut stdout = child.stdout.take();
    let output = std::thread::spawn(move || {
        let mut all = Vec::new();
        if let Some(stdout) = stdout.as_mut() {
            let _ = stdout.read_to_end(&mut all);
        }
        all
    });
    let mut last_told = Instant::now();
    let status = loop {
        if let Ok(Some(status)) = child.try_wait() {
            break status;
        }
        if last_told.elapsed() >= Duration::from_millis(100) {
            last_told = Instant::now();
            let done = match watch {
                Some(file) => std::fs::metadata(file).map_or(0, |meta| meta.len()),
                None => errors.lock().ok().and_then(|all| percent_of(&all)).map_or(0, |share| (total as f64 * share / 100.0) as u64),
            };
            if !progress(done) {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                let _ = output.join();
                return Err(crate::fsops::STOPPED.to_owned());
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let _ = reader.join();
    let out = output.join().unwrap_or_default();
    if status.success() {
        progress(total);
        Ok(out)
    } else {
        let text = errors.lock().map(|all| String::from_utf8_lossy(&all).into_owned()).unwrap_or_default();
        Err(describe(status.code(), &text))
    }
}

/// The last percentage on curl's progress bar ("####   45.6%").
fn percent_of(bar: &[u8]) -> Option<f64> {
    let text = String::from_utf8_lossy(bar);
    let end = text.rfind('%')?;
    let start = text[..end].rfind(|c: char| !(c.is_ascii_digit() || c == '.')).map_or(0, |at| at + 1);
    text[start..end].parse().ok()
}

/// curl's exit codes, said plainly. What curl printed is kept only when it adds something, and
/// never holds a password (curl doesn't print them).
pub fn describe(code: Option<i32>, said: &str) -> String {
    let plain = match code {
        Some(6) => "The server's name couldn't be found. Check the address.",
        Some(7) => "The server couldn't be reached. It may be off, or the port may be wrong.",
        Some(9) | Some(78) => "That isn't on the server, or this sign-in may not open it.",
        Some(67) => "The server refused the sign-in. Check the user name and password.",
        Some(28) => "The server stopped answering, so this was given up on.",
        Some(35) | Some(60) | Some(51) | Some(58) | Some(83) => "The secure connection couldn't be set up: the server's certificate wasn't trusted, or it doesn't offer one.",
        Some(64) => "The server doesn't offer a secure connection. Choose plain FTP only if you accept that everything, the password included, is sent readable.",
        Some(21) => "The server refused that.",
        Some(23) => "It couldn't be written here. The disk may be full.",
        Some(25) => "The server wouldn't take the file. It may be out of space, or this sign-in may not write there.",
        Some(18) => "The connection dropped part way.",
        Some(56) | Some(55) => "The connection dropped.",
        Some(26) => "The file couldn't be read.",
        _ => "",
    };
    // curl's own line, without its "curl: (7)" start.
    let line = said
        .lines()
        .rev()
        .find(|line| line.starts_with("curl:"))
        .map(|line| line.split_once(") ").map_or(line, |(_, rest)| rest).trim().to_owned())
        .unwrap_or_default();
    match (plain.is_empty(), line.is_empty()) {
        (false, _) => plain.to_owned(),
        (true, false) => line,
        (true, true) => "The server didn't answer as expected.".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_bars_and_errors_are_read() {
        assert_eq!(percent_of(b"\r####     12.5%\r########   45.0%"), Some(45.0));
        assert_eq!(percent_of(b"nothing yet"), None);
        assert!(describe(Some(67), "curl: (67) Access denied: 530").contains("refused the sign-in"));
        assert_eq!(describe(Some(99), "curl: (99) Something odd"), "Something odd");
        assert_eq!(quoted(r#"a"b\c"#), r#"a\"b\\c"#);
    }
}
