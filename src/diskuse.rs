//! What's using the space below a folder: each item's total, and totals by type of file. Runs on
//! a background thread; links aren't followed, so nothing is counted twice through them.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering as AtomicOrdering};
use std::sync::mpsc::Receiver;
use std::sync::Arc;

use eframe::egui;

use crate::fsops::describe_error;

#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub name: String,
    pub path: PathBuf,
    pub size: u64,
    pub is_dir: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TypeTotal {
    /// The extension in lower case, or empty for files without one.
    pub extension: String,
    pub size: u64,
    pub files: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Usage {
    /// Biggest first.
    pub parts: Vec<Part>,
    /// Biggest first.
    pub types: Vec<TypeTotal>,
    pub total: u64,
    /// Folders that couldn't be read, which makes the totals a lower bound.
    pub unreadable: u64,
}

#[derive(Default)]
pub struct Counter {
    pub files: AtomicU64,
    pub bytes: AtomicU64,
}

const STOPPED: &str = "Stopped.";

fn extension_of(path: &Path) -> String {
    path.extension().map(|extension| extension.to_string_lossy().to_lowercase()).unwrap_or_default()
}

pub fn measure(dir: &Path, stop: &AtomicBool, counter: &Counter) -> Result<Usage, String> {
    let read = fs::read_dir(dir).map_err(|e| describe_error(&e))?;
    let mut usage = Usage::default();
    let mut types: HashMap<String, (u64, u64)> = HashMap::new();
    let count_file = |path: &Path, size: u64, types: &mut HashMap<String, (u64, u64)>| {
        let total = types.entry(extension_of(path)).or_default();
        total.0 += size;
        total.1 += 1;
        counter.files.fetch_add(1, AtomicOrdering::Relaxed);
        counter.bytes.fetch_add(size, AtomicOrdering::Relaxed);
    };
    // A file with several names takes its space once; a folder reached twice is walked once.
    let mut seen = crate::fsguard::Seen::default();
    let counts = |path: &Path, meta: &fs::Metadata, seen: &mut crate::fsguard::Seen| !crate::fsguard::may_have_other_names(meta) || seen.first_time(path, meta);
    for item in read.flatten() {
        if stop.load(AtomicOrdering::Relaxed) {
            return Err(STOPPED.into());
        }
        let Ok(meta) = item.metadata() else { continue };
        let path = item.path();
        let name = item.file_name().to_string_lossy().into_owned();
        if meta.file_type().is_symlink() {
            continue;
        }
        if !meta.is_dir() {
            if !counts(&path, &meta, &mut seen) {
                continue;
            }
            count_file(&path, meta.len(), &mut types);
            usage.parts.push(Part { name, path, size: meta.len(), is_dir: false });
            continue;
        }
        let mut size = 0;
        let mut pending = vec![(path.clone(), 0)];
        while let Some((folder, depth)) = pending.pop() {
            if stop.load(AtomicOrdering::Relaxed) {
                return Err(STOPPED.into());
            }
            let Ok(inside) = fs::read_dir(&folder) else {
                usage.unreadable += 1;
                continue;
            };
            for inner in inside.flatten() {
                let Ok(meta) = inner.metadata() else { continue };
                if meta.file_type().is_symlink() {
                    continue;
                }
                if meta.is_dir() {
                    if depth < crate::fsguard::MOST_DEPTH && seen.first_folder(&inner.path(), &meta) {
                        pending.push((inner.path(), depth + 1));
                    }
                } else if counts(&inner.path(), &meta, &mut seen) {
                    size += meta.len();
                    count_file(&inner.path(), meta.len(), &mut types);
                }
            }
        }
        usage.parts.push(Part { name, path, size, is_dir: true });
    }
    usage.total = usage.parts.iter().map(|part| part.size).sum();
    usage.parts.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.name.cmp(&b.name)));
    usage.types = types.into_iter().map(|(extension, (size, files))| TypeTotal { extension, size, files }).collect();
    usage.types.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.extension.cmp(&b.extension)));
    Ok(usage)
}

pub struct SpaceRun {
    pub rx: Receiver<Result<Usage, String>>,
    pub stop: Arc<AtomicBool>,
    pub counter: Arc<Counter>,
}

impl Drop for SpaceRun {
    fn drop(&mut self) {
        self.stop.store(true, AtomicOrdering::Relaxed);
    }
}

pub fn spawn_measure(dir: PathBuf, ctx: egui::Context) -> SpaceRun {
    let (tx, rx) = std::sync::mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let counter = Arc::new(Counter::default());
    let (halt, count) = (stop.clone(), counter.clone());
    std::thread::spawn(move || {
        let _ = tx.send(measure(&dir, &halt, &count));
        ctx.request_repaint();
    });
    SpaceRun { rx, stop, counter }
}

/// Places rectangles for values, biggest first, so each is as close to square as can be
/// ("squarified" treemaps). The areas are in proportion to the values and fill `rect` exactly.
pub fn treemap(values: &[f32], rect: egui::Rect) -> Vec<egui::Rect> {
    let total: f32 = values.iter().sum();
    let mut out = vec![egui::Rect::NOTHING; values.len()];
    if total <= 0.0 || rect.area() <= 0.0 {
        return out;
    }
    let scale = rect.area() / total;
    let areas: Vec<f32> = values.iter().map(|value| value * scale).collect();
    let mut left = rect;
    let mut start = 0;
    while start < areas.len() {
        let side = left.width().min(left.height()).max(f32::EPSILON);
        let mut end = start + 1;
        let mut best = worst(&areas[start..end], side);
        while end < areas.len() {
            let next = worst(&areas[start..=end], side);
            if next > best {
                break;
            }
            best = next;
            end += 1;
        }
        let row: f32 = areas[start..end].iter().sum();
        if left.width() >= left.height() {
            let width = row / left.height().max(f32::EPSILON);
            let mut y = left.top();
            for index in start..end {
                let height = areas[index] / width.max(f32::EPSILON);
                out[index] = egui::Rect::from_min_size(egui::pos2(left.left(), y), egui::vec2(width, height));
                y += height;
            }
            left.min.x += width;
        } else {
            let height = row / left.width().max(f32::EPSILON);
            let mut x = left.left();
            for index in start..end {
                let width = areas[index] / height.max(f32::EPSILON);
                out[index] = egui::Rect::from_min_size(egui::pos2(x, left.top()), egui::vec2(width, height));
                x += width;
            }
            left.min.y += height;
        }
        start = end;
    }
    out
}

/// How far from square the worst rectangle in a row would be.
fn worst(row: &[f32], side: f32) -> f32 {
    let sum: f32 = row.iter().sum();
    let biggest = row.iter().copied().fold(0.0, f32::max);
    let smallest = row.iter().copied().fold(f32::MAX, f32::min).max(f32::EPSILON);
    let (sum2, side2) = (sum * sum, side * side);
    (side2 * biggest / sum2).max(sum2 / (side2 * smallest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn space_is_added_up_per_item_and_per_type() {
        let root = std::env::temp_dir().join(format!("waypoint-space-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("videos/deeper")).unwrap();
        fs::write(root.join("videos/a.mp4"), vec![0u8; 3000]).unwrap();
        fs::write(root.join("videos/deeper/b.MP4"), vec![0u8; 2000]).unwrap();
        fs::write(root.join("notes.txt"), vec![0u8; 100]).unwrap();
        fs::write(root.join("README"), vec![0u8; 10]).unwrap();
        let usage = measure(&root, &AtomicBool::new(false), &Counter::default()).unwrap();
        let parts: Vec<(&str, u64, bool)> = usage.parts.iter().map(|part| (part.name.as_str(), part.size, part.is_dir)).collect();
        assert_eq!(parts, [("videos", 5000, true), ("notes.txt", 100, false), ("README", 10, false)]);
        assert_eq!(usage.total, 5110);
        assert_eq!(usage.types[0], TypeTotal { extension: "mp4".into(), size: 5000, files: 2 });
        assert_eq!(usage.types[2], TypeTotal { extension: String::new(), size: 10, files: 1 });
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_treemap_fills_its_space_in_proportion() {
        let area = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(600.0, 300.0));
        let values = [50.0, 25.0, 12.0, 8.0, 3.0, 2.0];
        let rects = treemap(&values, area);
        let total: f32 = values.iter().sum();
        for (rect, value) in rects.iter().zip(values) {
            assert!(area.expand(0.01).contains_rect(*rect), "{rect:?} spills out");
            let wanted = area.area() * value / total;
            assert!((rect.area() - wanted).abs() < 0.5, "{rect:?} should cover {wanted}");
        }
        for (index, a) in rects.iter().enumerate() {
            for b in &rects[index + 1..] {
                assert!(a.intersect(*b).area() < 0.01, "{a:?} overlaps {b:?}");
            }
        }
        assert!(treemap(&[0.0, 0.0], area).iter().all(|rect| rect.area() <= 0.0 || !rect.is_positive()));
    }
}
