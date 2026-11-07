//! Copying, moving and deleting where a server is involved, for the transfer worker. The same
//! promises hold as for local copies: nothing is ever copied over something that's there (a taken
//! name gets a copy name), a file only takes its name once it's whole, what a failed copy made
//! itself is taken away again, and a move only removes its original once the copy is complete.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::{child, is_remote, join, open, split_last, Provider};
use crate::fsops::{self, STOPPED};

/// Told the bytes done so far in this step and the item's name; says whether to go on.
pub type Tick<'a> = &'a mut dyn FnMut(u64, &str) -> bool;

/// Where a remote item lands under a free name in a remote folder: its own, or a copy name.
fn free_remote_name(provider: &dyn Provider, dir: &str, name: &str, is_dir: bool) -> Result<String, String> {
    let taken: HashSet<String> = provider.list(dir)?.into_iter().map(|item| item.name).collect();
    if !taken.contains(name) {
        return Ok(name.to_owned());
    }
    let as_path = Path::new(name);
    let (stem, extension) = match (is_dir, as_path.file_stem(), as_path.extension()) {
        (false, Some(stem), Some(extension)) => (stem.to_string_lossy().into_owned(), format!(".{}", extension.to_string_lossy())),
        _ => (name.to_owned(), String::new()),
    };
    (0..=fsops::MOST_COPY_NAMES).map(|attempt| fsops::copy_name(&stem, &extension, attempt)).find(|candidate| !taken.contains(candidate)).ok_or_else(|| "Every copy name is taken there.".to_owned())
}

/// Copies `source` into the folder `dest` (either or both remote) under `wanted` or its own
/// name, made free if taken. Gives back where it went.
pub fn copy(source: &Path, dest: &Path, wanted: Option<&str>, durable: bool, tick: Tick) -> Result<PathBuf, String> {
    let name = match wanted {
        Some(wanted) => fsops::checked_name(wanted)?.to_string_lossy().into_owned(),
        None => remote_or_local_name(source).ok_or("This can't be copied.")?,
    };
    match (is_remote(source), is_remote(dest)) {
        (false, true) => upload_into(source, dest, &name, tick),
        (true, false) => download_into(source, dest, &name, durable, tick),
        (true, true) => between(source, dest, &name, tick),
        (false, false) => Err("Neither side is remote.".into()),
    }
}

fn remote_or_local_name(path: &Path) -> Option<String> {
    if is_remote(path) {
        let (_, server) = super::split(path)?;
        let name = split_last(&server).1;
        (!name.is_empty()).then(|| name.to_owned())
    } else {
        path.file_name().map(|name| name.to_string_lossy().into_owned())
    }
}

// --- Up ------------------------------------------------------------------------------------------

fn upload_into(source: &Path, dest: &Path, name: &str, tick: Tick) -> Result<PathBuf, String> {
    let meta = fs::symlink_metadata(source).map_err(|e| fsops::describe_error(&e))?;
    let (provider, _, dir) = open(dest)?;
    let name = free_remote_name(provider.as_ref(), &dir, name, meta.is_dir())?;
    let target = join(&dir, &name);
    let mut made = false;
    let result = upload_tree(provider.as_ref(), source, &target, &mut made, tick);
    if result.is_err() && made {
        // A folder this made is taken away again; a file never took its name.
        let _ = remove_tree(provider.as_ref(), &target, true);
    }
    result.map(|()| child(dest, &name))
}

fn upload_tree(provider: &dyn Provider, source: &Path, target: &str, made: &mut bool, tick: Tick) -> Result<(), String> {
    let meta = fs::symlink_metadata(source).map_err(|e| fsops::describe_error(&e))?;
    let label = source.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    if !tick(0, &label) {
        return Err(STOPPED.into());
    }
    if meta.is_dir() {
        provider.make_folder(target)?;
        *made = true;
        let mut first_error = None;
        for item in fs::read_dir(source).map_err(|e| fsops::describe_error(&e))? {
            let item = item.map_err(|e| fsops::describe_error(&e))?;
            let name = item.file_name().to_string_lossy().into_owned();
            if let Err(error) = upload_tree(provider, &item.path(), &join(target, &name), &mut false, tick) {
                if error == STOPPED {
                    return Err(error);
                }
                first_error.get_or_insert(format!("{name}: {error}"));
            }
        }
        return first_error.map_or(Ok(()), Err);
    }
    if !meta.is_file() {
        return Err(format!("\"{label}\" is a link or special file, which isn't sent to servers."));
    }
    let mut sent = 0;
    provider.upload(source, target, &mut |now| {
        let more = now.saturating_sub(sent);
        sent = sent.max(now);
        tick(more, &label)
    })?;
    *made = true;
    Ok(())
}

// --- Down ----------------------------------------------------------------------------------------

fn download_into(source: &Path, dest: &Path, name: &str, durable: bool, tick: Tick) -> Result<PathBuf, String> {
    let (provider, _, path) = open(source)?;
    let item = provider.stat(&path)?.ok_or("That isn't on the server any more.")?;
    let target = fsops::copy_path(dest, std::ffi::OsStr::new(name), item.is_dir);
    let mut made = false;
    let result = download_tree(provider.as_ref(), &path, item.is_dir, item.size, &target, durable, &mut made, tick);
    if result.is_err() && made {
        fsops::remove_unfinished(&target);
    }
    result.map(|()| target)
}

#[allow(clippy::too_many_arguments)]
fn download_tree(provider: &dyn Provider, path: &str, is_dir: bool, size: u64, target: &Path, durable: bool, made: &mut bool, tick: Tick) -> Result<(), String> {
    let label = split_last(path).1.to_owned();
    if !tick(0, &label) {
        return Err(STOPPED.into());
    }
    if is_dir {
        fs::create_dir(target).map_err(|e| fsops::describe_error(&e))?;
        *made = true;
        let mut first_error = None;
        for item in provider.list(path)? {
            if item.is_link {
                continue;
            }
            let Ok(name) = fsops::checked_name(&item.name).map(|name| name.to_owned()) else {
                first_error.get_or_insert(format!("\"{}\" can't be a name here, so it was left on the server.", item.name));
                continue;
            };
            if let Err(error) = download_tree(provider, &join(path, &item.name), item.is_dir, item.size, &target.join(&name), durable, &mut false, tick) {
                if error == STOPPED {
                    return Err(error);
                }
                first_error.get_or_insert(format!("{}: {error}", item.name));
            }
        }
        return first_error.map_or(Ok(()), Err);
    }
    // Written under a temporary name, which only becomes the real one once it's whole.
    let partial = fsops::partial_path(target);
    let _active = fsops::Active::new(&partial);
    let mut got = 0;
    let fetched = provider
        .download(path, &partial, size, &mut |now| {
            let more = now.saturating_sub(got);
            got = got.max(now);
            tick(more, &label)
        })
        .and_then(|()| if durable { fsops::flush_to_disk(&partial) } else { Ok(()) })
        .and_then(|()| crate::fsguard::place_new(&partial, target).map_err(|e| fsops::describe_error(&e)));
    if fetched.is_err() {
        let _ = fs::remove_file(&partial);
    }
    fetched?;
    *made = true;
    Ok(())
}

// --- Server to server ----------------------------------------------------------------------------

/// From one server (or connection) to another, by way of a temporary local copy of each file.
fn between(source: &Path, dest: &Path, name: &str, tick: Tick) -> Result<PathBuf, String> {
    let staging = std::env::temp_dir().join(format!("waypoint-relay-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos())));
    fs::create_dir_all(&staging).map_err(|e| fsops::describe_error(&e))?;
    let result = download_into(source, &staging, name, false, tick).and_then(|local| upload_into(&local, dest, name, tick));
    let _ = fs::remove_dir_all(&staging);
    result
}

// --- Removing and measuring ---------------------------------------------------------------------

fn remove_tree(provider: &dyn Provider, path: &str, is_dir: bool) -> Result<(), String> {
    if is_dir && !provider.removes_whole_folders() {
        for item in provider.list(path)? {
            remove_tree(provider, &join(path, &item.name), item.is_dir && !item.is_link)?;
        }
    }
    provider.remove(path, is_dir)
}

/// Deletes something on a server, a folder with all that's in it. Servers have no trash.
pub fn delete(path: &Path) -> Result<(), String> {
    let (provider, _, server) = open(path)?;
    if server == "/" {
        return Err("The top of a connection can't be deleted.".into());
    }
    let item = provider.stat(&server)?.ok_or("That isn't on the server any more.")?;
    remove_tree(provider.as_ref(), &server, item.is_dir && !item.is_link)
}

/// After a move's copy is complete: removes the original, a local one only if it hasn't changed
/// meanwhile (as local moves do).
pub fn remove_original(source: &Path, before: Option<&fsops::Snapshot>, copy: &Path) -> Result<(), String> {
    if is_remote(source) {
        delete(source)
    } else {
        fsops::remove_if_unchanged(source, before, copy)
    }
}

/// The bytes below a remote place plus one per item, for the progress bar. Stops counting past
/// a hundred thousand items.
pub fn measure(path: &Path) -> u64 {
    let Ok((provider, _, server)) = open(path) else { return 1 };
    let Ok(Some(item)) = provider.stat(&server) else { return 1 };
    if !item.is_dir {
        return item.size + 1;
    }
    let mut total = 1;
    let mut seen = 0;
    let mut waiting = vec![server];
    while let Some(dir) = waiting.pop() {
        let Ok(items) = provider.list(&dir) else { continue };
        for item in items {
            seen += 1;
            total += item.size + 1;
            if item.is_dir && !item.is_link {
                waiting.push(join(&dir, &item.name));
            }
        }
        if seen > 100_000 {
            break;
        }
    }
    total
}
