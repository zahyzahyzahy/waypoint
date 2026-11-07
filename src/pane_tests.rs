use super::*;
use crate::fsops::FolderOrder;

fn no_recents() -> &'static HashMap<PathBuf, u32> {
    static EMPTY: std::sync::OnceLock<HashMap<PathBuf, u32>> = std::sync::OnceLock::new();
    EMPTY.get_or_init(HashMap::new)
}

fn opts() -> ListOptions<'static> {
    ListOptions { show_hidden: false, show_system: false, sort_recents: false, folder_sizes: false, folder_sizes_hard_disk: true, folder_sizes_network: true, recents: no_recents() }
}

fn sandbox() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("waypoint-pane-{}-{id}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn wait(pane: &mut Pane, ctx: &egui::Context) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while (pane.loading || !pane.tree_rx.is_empty()) && Instant::now() < deadline {
        pane.poll(&opts(), ctx, false);
        std::thread::sleep(Duration::from_millis(2));
    }
    pane.poll(&opts(), ctx, false);
    pane.rebuild_view(&opts());
}

fn pane_with(names: &[&str]) -> (Pane, egui::Context) {
    let ctx = egui::Context::default();
    let dir = sandbox();
    for name in names {
        let path = dir.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        if name.ends_with('/') {
            std::fs::create_dir_all(&path).unwrap();
        } else {
            std::fs::write(path, "x").unwrap();
        }
    }
    let mut pane = Pane::new(dir, &ctx);
    wait(&mut pane, &ctx);
    (pane, ctx)
}

fn cleanup(pane: &Pane) {
    let _ = std::fs::remove_dir_all(&pane.dir);
}

fn visible(pane: &Pane) -> Vec<String> {
    pane.view.iter().map(|&i| pane.entries[i as usize].name.clone()).collect()
}

#[test]
fn items_hidden_by_a_filter_are_never_acted_on() {
    let (mut pane, _ctx) = pane_with(&["apple.txt", "banana.txt", "cherry.txt"]);
    pane.select_all();
    assert_eq!(pane.selected_paths().len(), 3);

    pane.filter = "ban".into();
    pane.rebuild_view(&opts());
    assert_eq!(visible(&pane), ["banana.txt"]);
    let selected = pane.selected_paths();
    assert_eq!(selected.len(), 1);
    assert!(selected[0].ends_with("banana.txt"));
    cleanup(&pane);
}

#[test]
fn range_selection_and_invert_follow_the_visible_order() {
    let (mut pane, _ctx) = pane_with(&["a.txt", "b.txt", "c.txt", "d.txt"]);
    pane.select_only(1);
    pane.select_range_to(3);
    assert_eq!(pane.selected_count, 3);
    pane.select_range_to(0);
    assert_eq!(pane.selected_count, 2);
    pane.invert_selection();
    assert_eq!(pane.selected_count, 2);
    pane.toggle(0);
    assert_eq!(pane.selected_count, 3);
    pane.select_none();
    assert_eq!(pane.selected_count, 0);
    cleanup(&pane);
}

#[test]
fn cursor_stops_at_the_ends_of_the_list() {
    let (mut pane, _ctx) = pane_with(&["a.txt", "b.txt"]);
    pane.move_cursor(1, false);
    assert_eq!(pane.cursor, Some(0));
    pane.move_cursor(10, false);
    assert_eq!(pane.cursor, Some(1));
    pane.move_cursor(-10, false);
    assert_eq!(pane.cursor, Some(0));
    assert_eq!(pane.selected_count, 1);
    cleanup(&pane);
}

#[test]
fn moving_the_cursor_alone_leaves_the_selection_alone() {
    let (mut pane, _ctx) = pane_with(&["a.txt", "b.txt", "c.txt"]);
    pane.select_only(0);
    pane.move_cursor_only(2);
    assert_eq!(pane.cursor, Some(2));
    assert_eq!(pane.selected_count, 1);
    pane.toggle(2);
    assert_eq!(pane.selected_count, 2);
    cleanup(&pane);
}

#[test]
fn a_refresh_keeps_the_selection_and_lands_on_a_neighbour_after_a_delete() {
    let (mut pane, ctx) = pane_with(&["a.txt", "b.txt", "c.txt"]);
    pane.select_only(1);
    std::fs::remove_file(pane.dir.join("b.txt")).unwrap();
    pane.refresh(&ctx);
    wait(&mut pane, &ctx);
    assert_eq!(visible(&pane), ["a.txt", "c.txt"]);
    assert_eq!(pane.cursor_entry().map(|e| e.name.as_str()), Some("c.txt"));
    assert_eq!(pane.selected_count, 1);
    cleanup(&pane);
}

#[test]
fn going_up_selects_the_folder_we_came_from() {
    assert_eq!(child_name_within(Path::new("/a/b/c"), Path::new("/a")).as_deref(), Some("b"));
    assert_eq!(child_name_within(Path::new("/x/y"), Path::new("/a")), None);
}

#[test]
fn folders_can_go_first_last_or_mixed() {
    let (mut pane, _ctx) = pane_with(&["b-folder/", "a.txt", "c.txt"]);
    assert_eq!(visible(&pane), ["b-folder", "a.txt", "c.txt"]);
    pane.view_settings.folder_order = FolderOrder::Last;
    pane.rebuild_view(&opts());
    assert_eq!(visible(&pane), ["a.txt", "c.txt", "b-folder"]);
    pane.view_settings.folder_order = FolderOrder::Mixed;
    pane.rebuild_view(&opts());
    assert_eq!(visible(&pane), ["a.txt", "b-folder", "c.txt"]);
    cleanup(&pane);
}

#[test]
fn folders_files_and_types_can_be_hidden() {
    let (mut pane, _ctx) = pane_with(&["sub/", "a.txt", "b.png"]);
    pane.view_settings.show_folders = false;
    pane.rebuild_view(&opts());
    assert_eq!(visible(&pane), ["a.txt", "b.png"]);
    pane.hidden_types.insert("png".to_owned());
    pane.rebuild_view(&opts());
    assert_eq!(visible(&pane), ["a.txt"]);
    assert_eq!(pane.type_counts(), [("png".to_owned(), 1), ("txt".to_owned(), 1)]);
    pane.view_settings.show_files = false;
    pane.view_settings.show_folders = true;
    pane.rebuild_view(&opts());
    assert_eq!(visible(&pane), ["sub"]);
    cleanup(&pane);
}

#[test]
fn groups_gather_items_and_can_be_closed() {
    let (mut pane, _ctx) = pane_with(&["apple.txt", "avocado.txt", "zebra.txt"]);
    pane.view_settings.group = GroupKey::Name;
    pane.rebuild_view(&opts());
    assert_eq!(pane.groups.len(), 2);
    assert_eq!(pane.groups[0].label, "A to H");
    assert_eq!(pane.groups[0].len, 2);

    pane.layout_rows(1, 26.0, 28.0);
    assert_eq!(pane.rows.len(), 5);
    assert_eq!(pane.content_height(), 28.0 * 2.0 + 26.0 * 3.0);
    let zebra = pane.row_of(2).unwrap();
    assert_eq!(zebra.top, 28.0 + 26.0 * 2.0 + 28.0);

    pane.toggle_group("A to H");
    pane.rebuild_view(&opts());
    assert_eq!(visible(&pane), ["zebra.txt"]);
    assert_eq!(pane.groups[0].total, 2);
    pane.layout_rows(1, 26.0, 28.0);
    assert_eq!(pane.rows.len(), 3);

    pane.select_all();
    assert_eq!(pane.selected_paths().len(), 1, "closed groups aren't acted on");
    cleanup(&pane);
}

#[test]
fn rows_wrap_to_the_number_of_columns() {
    let (mut pane, _ctx) = pane_with(&["a", "b", "c", "d", "e"]);
    pane.layout_rows(2, 100.0, 28.0);
    assert_eq!(pane.rows.len(), 3);
    assert_eq!(pane.row_of(4).unwrap().top, 200.0);
    assert!(pane.row_of(5).is_none());
    cleanup(&pane);
}

#[test]
fn the_tree_opens_and_closes_folders_in_place() {
    let (mut pane, ctx) = pane_with(&["top/inner/deep.txt", "top/file.txt", "zed.txt"]);
    pane.view_settings.mode = ViewMode::Tree;
    pane.rebuild_view(&opts());
    assert_eq!(visible(&pane), ["top", "zed.txt"]);

    let top = pane.dir.join("top");
    pane.expand(top.clone(), 0, &ctx);
    wait(&mut pane, &ctx);
    assert_eq!(visible(&pane), ["top", "inner", "file.txt", "zed.txt"]);
    assert_eq!(pane.entries[pane.view[1] as usize].depth, 1);

    pane.collapse(&top);
    pane.rebuild_view(&opts());
    assert_eq!(visible(&pane), ["top", "zed.txt"]);
    cleanup(&pane);
}

#[test]
fn the_tree_can_open_everything_below_a_folder() {
    let (mut pane, ctx) = pane_with(&["top/inner/deep.txt"]);
    pane.view_settings.mode = ViewMode::Tree;
    pane.expand_all_below(pane.dir.join("top"), 0, &ctx);
    wait(&mut pane, &ctx);
    assert_eq!(visible(&pane), ["top", "inner", "deep.txt"]);
    assert_eq!(pane.entries[pane.view[2] as usize].depth, 2);
    pane.collapse_below(&pane.dir.join("top"));
    pane.rebuild_view(&opts());
    assert_eq!(visible(&pane), ["top"]);
    cleanup(&pane);
}

#[test]
fn including_subfolders_lists_everything_below() {
    let (mut pane, ctx) = pane_with(&["one/two/deep.txt", "top.txt"]);
    pane.set_deep(true, &ctx);
    let deadline = Instant::now() + Duration::from_secs(10);
    while (pane.loading || pane.deep_start_at.is_some()) && Instant::now() < deadline {
        pane.poll(&opts(), &ctx, false);
        std::thread::sleep(Duration::from_millis(2));
    }
    pane.rebuild_view(&opts());
    let mut names = visible(&pane);
    names.sort();
    assert_eq!(names, ["deep.txt", "one", "top.txt", "two"]);
    cleanup(&pane);
}

#[test]
fn rows_never_point_past_a_list_that_was_emptied() {
    let (mut pane, ctx) = pane_with(&["a.txt", "b.txt", "c.txt"]);
    pane.view_settings.group = GroupKey::Name;
    pane.rebuild_view(&opts());
    pane.layout_rows(1, 26.0, 28.0);
    assert!(!pane.rows.is_empty());

    // Including subfolders empties the list while the new one is gathered.
    pane.set_deep(true, &ctx);
    pane.poll(&opts(), &ctx, false);
    pane.layout_rows(1, 26.0, 28.0);
    for row in &pane.rows {
        match row.kind {
            RowKind::Items { start, len } => assert!(start + len <= pane.view.len()),
            RowKind::Group(index) => assert!(index < pane.groups.len()),
        }
    }
    cleanup(&pane);
}

#[test]
fn folder_sizes_arrive_and_can_sort_the_list() {
    let (mut pane, ctx) = pane_with(&["big/a.txt", "big/b.txt", "small/c.txt"]);
    let sizes = ListOptions { folder_sizes: true, ..opts() };
    pane.view_settings.sort = SortKey::Size;
    pane.view_settings.ascending = false;
    pane.refresh_stats(None, &sizes, &ctx);
    let deadline = Instant::now() + Duration::from_secs(10);
    while pane.stats_rx.is_some() && Instant::now() < deadline {
        pane.poll(&sizes, &ctx, false);
        std::thread::sleep(Duration::from_millis(2));
    }
    pane.rebuild_view(&sizes);
    assert_eq!(visible(&pane), ["big", "small"]);
    let big = &pane.entries[pane.view[0] as usize];
    assert_eq!(big.effective_size(), 2);
    assert_eq!(big.stats.unwrap().files, 2);
    cleanup(&pane);
}

fn finish_stats(pane: &mut Pane, options: &ListOptions, ctx: &egui::Context) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while (pane.stats_rx.is_some() || pane.loading) && Instant::now() < deadline {
        pane.poll(options, ctx, false);
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn stats_of(pane: &Pane, name: &str) -> Option<fsextra::DirStats> {
    pane.entries.iter().find(|entry| entry.name == name).unwrap().stats
}

#[test]
fn refreshing_sizes_follows_what_is_chosen() {
    let (mut pane, ctx) = pane_with(&["one/a.txt", "two/b.txt", "note.txt"]);
    let off = opts();
    pane.rebuild_view(&off);
    let place = |pane: &Pane, name: &str| pane.view.iter().position(|&i| pane.entries[i as usize].name == name).unwrap();

    // Only files chosen: nothing to do.
    let note = place(&pane, "note.txt");
    pane.select_only(note);
    pane.refresh_chosen_stats(&off, &ctx);
    finish_stats(&mut pane, &off, &ctx);
    assert!(stats_of(&pane, "one").is_none() && stats_of(&pane, "two").is_none());

    // One folder chosen: that one alone.
    let one = place(&pane, "one");
    pane.select_only(one);
    pane.refresh_chosen_stats(&off, &ctx);
    finish_stats(&mut pane, &off, &ctx);
    assert_eq!(stats_of(&pane, "one").unwrap().files, 1);
    assert!(stats_of(&pane, "two").is_none());

    // Nothing chosen: the whole folder.
    pane.select_none();
    pane.refresh_chosen_stats(&off, &ctx);
    finish_stats(&mut pane, &off, &ctx);
    assert_eq!(stats_of(&pane, "two").unwrap().files, 1);
    cleanup(&pane);
}

#[test]
fn a_changed_folder_is_added_up_again_only_if_it_was_quick() {
    let (mut pane, ctx) = pane_with(&["quick/a.txt", "slow/b.txt"]);
    let sizes = ListOptions { folder_sizes: true, ..opts() };
    pane.refresh_stats(None, &sizes, &ctx);
    finish_stats(&mut pane, &sizes, &ctx);
    assert_eq!(stats_of(&pane, "quick").unwrap().files, 1);

    let path_of = |pane: &Pane, name: &str| pane.entries.iter().find(|entry| entry.name == name).unwrap().path.clone();
    let (quick, slow) = (path_of(&pane, "quick"), path_of(&pane, "slow"));
    std::fs::write(quick.join("new.txt"), "x").unwrap();
    std::fs::write(slow.join("new.txt"), "x").unwrap();
    for entry in &mut pane.entries {
        if entry.path == slow {
            entry.stats.as_mut().unwrap().took_ms = fsextra::SLOW_SCAN_MS;
        }
    }

    pane.folders_changed(&HashSet::from([quick, slow]));
    pane.refresh(&ctx);
    finish_stats(&mut pane, &sizes, &ctx);
    assert_eq!(stats_of(&pane, "quick").unwrap().files, 2);
    assert_eq!(stats_of(&pane, "slow").unwrap().files, 1);
    cleanup(&pane);
}

/// Depends on what the system reports, so it's run by hand.
#[test]
#[ignore = "needs the real folder watcher"]
fn the_watcher_names_the_listed_folder_when_something_is_added_inside_it() {
    use notify::Watcher;
    let (mut pane, _ctx) = pane_with(&["child/a.txt"]);
    pane.rebuild_view(&opts());
    let child = pane.entries.iter().find(|entry| entry.name == "child").unwrap().path.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if let Ok(event) = event {
            let _ = tx.send(event.paths);
        }
    })
    .unwrap();
    watcher.watch(&pane.dir, notify::RecursiveMode::NonRecursive).unwrap();
    // As the app does: a Mac reports /var/... (the temporary folder) under /private/var/....
    let aliases = crate::fsguard::LinkAliases::for_paths(std::slice::from_ref(&pane.dir));
    std::thread::sleep(Duration::from_millis(200));
    std::fs::write(child.join("new.txt"), "x").unwrap();
    let mut seen = HashSet::new();
    while let Ok(paths) = rx.recv_timeout(Duration::from_secs(2)) {
        seen.extend(paths.into_iter().map(|path| aliases.shown(path)));
    }
    assert!(seen.contains(&child), "saw {seen:?}");
    cleanup(&pane);
}

fn finish_search(pane: &mut Pane, ctx: &egui::Context) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while (pane.deep_start_at.is_some() || pane.loading) && Instant::now() < deadline {
        pane.poll(&opts(), ctx, false);
        std::thread::sleep(Duration::from_millis(2));
    }
    pane.rebuild_view(&opts());
}

#[test]
fn searching_whole_drives_walks_only_the_chosen_ones_and_only_for_something_typed() {
    let (mut pane, ctx) = pane_with(&["here/apple.txt"]);
    let (far, _far_ctx) = pane_with(&["far/apple pie.txt", "far/pear.txt"]);

    pane.set_search_scope(SearchScope::Drives, std::slice::from_ref(&far.dir), &ctx);
    assert_eq!(pane.search_scope(), SearchScope::Drives);
    finish_search(&mut pane, &ctx);
    assert!(pane.entries.is_empty(), "nothing is walked before something is typed");

    pane.filter = "apple".into();
    pane.filter_changed(&ctx);
    finish_search(&mut pane, &ctx);
    assert_eq!(visible(&pane), ["apple pie.txt"]);

    // Below here again, then back to the folder itself.
    pane.set_search_scope(SearchScope::Subfolders, &[], &ctx);
    finish_search(&mut pane, &ctx);
    assert_eq!(visible(&pane), ["apple.txt"]);
    pane.set_search_scope(SearchScope::Folder, &[], &ctx);
    assert!(!pane.deep && !pane.everywhere);
    cleanup(&pane);
    cleanup(&far);
}

#[test]
fn clicking_a_size_works_out_only_that_folder_even_with_sizes_off() {
    let (mut pane, ctx) = pane_with(&["one/a.txt", "two/b.txt"]);
    let off = opts();
    assert!(!off.folder_sizes);
    pane.rebuild_view(&off);
    assert!(pane.entries.iter().all(|entry| entry.stats.is_none()));

    let one = pane.entries.iter().find(|entry| entry.name == "one").unwrap().path.clone();
    pane.calculate_folder(one.clone(), &off, &ctx);
    assert!(pane.is_calculating(&one));
    let deadline = Instant::now() + Duration::from_secs(10);
    while pane.stats_rx.is_some() && Instant::now() < deadline {
        pane.poll(&off, &ctx, false);
        std::thread::sleep(Duration::from_millis(2));
    }
    let of = |name: &str| pane.entries.iter().find(|entry| entry.name == name).unwrap().stats;
    assert_eq!(of("one").unwrap().files, 1);
    assert!(of("two").is_none());
    cleanup(&pane);
}

#[test]
fn recently_used_items_can_sort_to_the_top() {
    let (mut pane, _ctx) = pane_with(&["a.txt", "m.txt", "z.txt"]);
    let recents: HashMap<PathBuf, u32> = [(pane.dir.join("z.txt"), 1), (pane.dir.join("m.txt"), 0)].into_iter().collect();
    let with_recents = ListOptions { sort_recents: true, recents: &recents, ..opts() };
    pane.rebuild_view(&with_recents);
    assert_eq!(visible(&pane), ["m.txt", "z.txt", "a.txt"]);
    cleanup(&pane);
}

#[test]
fn typing_jumps_to_the_matching_name() {
    let (mut pane, _ctx) = pane_with(&["apple.txt", "banana.txt", "blueberry.txt"]);
    pane.jump_to_typed("b");
    assert_eq!(pane.cursor, Some(1));
    pane.jump_to_typed("l");
    assert_eq!(pane.cursor, Some(2));
    assert_eq!(pane.selected_count, 1);
    cleanup(&pane);
}

#[test]
fn a_rectangle_selects_only_what_it_covers() {
    let (mut pane, _ctx) = pane_with(&["a", "b", "c"]);
    pane.select_only(0);
    pane.select_positions(1..3, false);
    assert_eq!(visible(&pane).len(), 3);
    assert_eq!(pane.selected_count, 2);
    pane.select_positions(0..1, true);
    assert_eq!(pane.selected_count, 3);
    cleanup(&pane);
}

#[test]
fn up_from_the_top_of_a_drive_shows_all_drives() {
    let ctx = egui::Context::default();
    let root = if cfg!(windows) { PathBuf::from("C:\\") } else { PathBuf::from("/") };
    let mut pane = Pane::new(root, &ctx);
    pane.go_up(&ctx);
    assert!(fsextra::is_computer(&pane.dir));
    assert!(!pane.can_go_up());
    assert_eq!(pane.title(), "Computer");
}

#[test]
fn esc_takes_the_filter_back_to_where_typing_began() {
    let ctx = egui::Context::default();
    let mut pane = Pane::new(sandbox(), &ctx);
    pane.filter = "ke".into();
    pane.filter_start = Some("ke".into());
    pane.filter.push('p');
    pane.revert_filter(&ctx);
    assert_eq!(pane.filter, "ke");
    assert_eq!(pane.filter_start, None);

    // Nothing to go back to means an empty box.
    pane.filter.push('p');
    pane.revert_filter(&ctx);
    assert_eq!(pane.filter, "");
}

#[test]
fn changing_the_filter_ends_keeping_it() {
    let ctx = egui::Context::default();
    let mut pane = Pane::new(sandbox(), &ctx);
    pane.filter_kept = true;
    pane.filter_changed(&ctx);
    assert!(!pane.filter_kept);
}

/// The folder the speed test reads: WAYPOINT_BENCH_DIR, or 100,000 empty files made once in the
/// system's temporary folder. Kept out of the project, where that many files slow every tool down.
fn bench_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("WAYPOINT_BENCH_DIR") {
        return PathBuf::from(dir);
    }
    const FILES: usize = 100_000;
    let dir = std::env::temp_dir().join("waypoint-bench-huge");
    if std::fs::read_dir(&dir).map_or(0, |entries| entries.count()) < FILES {
        std::fs::create_dir_all(&dir).unwrap();
        for n in 0..FILES {
            let file = dir.join(format!("document-{n}.txt"));
            if !file.exists() {
                std::fs::File::create(file).unwrap();
            }
        }
    }
    dir
}

/// Measures a large folder. Run with: cargo test --release speed_on_a_huge -- --ignored --nocapture
#[test]
#[ignore]
fn speed_on_a_huge_folder() {
    let dir = bench_dir();
    let ctx = egui::Context::default();
    let started = Instant::now();
    let mut pane = Pane::new(dir, &ctx);
    while pane.loading {
        pane.poll(&opts(), &ctx, false);
    }
    println!("read and sorted {} items: {:?}", pane.view.len(), started.elapsed());

    for (label, needle) in [("filter 'doc'", "doc"), ("filter '99999'", "99999"), ("filter 'zzz'", "zzz")] {
        pane.filter = needle.into();
        let started = Instant::now();
        pane.rebuild_view(&opts());
        println!("{label}: {} matches in {:?}", pane.view.len(), started.elapsed());
    }
    pane.filter.clear();

    pane.view_settings.sort = SortKey::Size;
    pane.view_settings.ascending = false;
    let started = Instant::now();
    pane.rebuild_view(&opts());
    println!("re-sort by size: {:?}", started.elapsed());

    pane.view_settings.group = GroupKey::Modified;
    let started = Instant::now();
    pane.rebuild_view(&opts());
    println!("group by date: {:?}", started.elapsed());
    pane.view_settings.group = GroupKey::None;
    pane.rebuild_view(&opts());

    let started = Instant::now();
    pane.select_all();
    println!("select all: {:?}", started.elapsed());
    let started = Instant::now();
    pane.move_cursor(1, false);
    println!("arrow key with everything selected: {:?}", started.elapsed());
}

#[test]
fn wildcards_select_what_fits_and_can_add_to_the_selection() {
    let (mut pane, _ctx) = pane_with(&["a.JPG", "b.jpg", "c.png", "d.txt", "photos/"]);
    assert_eq!(pane.select_matching("*.jpg", false), 2, "case doesn't matter");
    assert_eq!(pane.selected_count, 2);
    assert_eq!(pane.select_matching("*.png; *.txt", true), 2);
    assert_eq!(pane.selected_count, 4, "added to what was selected");
    assert_eq!(pane.select_matching("?.txt", false), 1);
    assert_eq!(pane.selected_count, 1, "without adding, the rest is let go");
    pane.filter = "png".into();
    pane.rebuild_view(&opts());
    assert_eq!(pane.select_matching("*", false), 1, "only what's listed is ever selected");
    cleanup(&pane);
}

#[test]
fn sorting_by_extension_groups_endings_then_names() {
    let (mut pane, _ctx) = pane_with(&["b.txt", "a.zip", "c.TXT", "readme", "a.txt", "docs/"]);
    pane.view_settings.sort = SortKey::Extension;
    pane.view_settings.folder_order = FolderOrder::Mixed;
    pane.rebuild_view(&opts());
    assert_eq!(visible(&pane), ["docs", "readme", "a.txt", "b.txt", "c.TXT", "a.zip"]);
    pane.view_settings.ascending = false;
    pane.rebuild_view(&opts());
    assert_eq!(visible(&pane), ["a.zip", "c.TXT", "b.txt", "a.txt", "readme", "docs"]);
    cleanup(&pane);
}

#[test]
fn a_view_saved_before_extension_sorting_still_loads() {
    let old = ron::ser::to_string(&ViewSettings::default()).unwrap();
    let back: ViewSettings = ron::from_str(&old).unwrap();
    assert_eq!(back.sort, SortKey::Name);
    let new = ViewSettings { sort: SortKey::Extension, ..ViewSettings::default() };
    let back: ViewSettings = ron::from_str(&ron::ser::to_string(&new).unwrap()).unwrap();
    assert_eq!(back.sort, SortKey::Extension);
}

/// The index's results are shown in the order it gave them, until a column header is clicked;
/// choosing one of the index's own orders again goes back to that.
#[test]
fn index_results_follow_a_clicked_column() {
    let (mut pane, ctx) = pane_with(&["b.txt", "c.txt", "a.txt"]);
    // As the index might give them: best match first, which is no column's order.
    pane.entries.sort_by(|x, y| y.name.cmp(&x.name));
    pane.deep = true;
    pane.indexed = true;
    pane.view_settings.sort = SortKey::Name;
    pane.view_settings.ascending = true;
    pane.rebuild_view(&opts());
    assert_eq!(visible(&pane), ["c.txt", "b.txt", "a.txt"], "the index's order is kept");
    assert_eq!(pane.cursor, Some(0), "the best match is ready for Enter");

    pane.sort_index_by_column(SortKey::Name, true, &ctx);
    pane.rebuild_view(&opts());
    assert_eq!(visible(&pane), ["a.txt", "b.txt", "c.txt"], "sorted by the clicked column");
    assert_eq!(pane.index_sort, crate::index::ResultSort::Name, "the index is asked by name, so a capped search keeps the first names");

    pane.view_settings.ascending = false;
    pane.rebuild_view(&opts());
    assert_eq!(visible(&pane), ["c.txt", "b.txt", "a.txt"], "and either way round");

    // Outside the index's results, a header click changes nothing about this.
    pane.indexed = false;
    pane.index_by_column = false;
    pane.sort_index_by_column(SortKey::Name, true, &ctx);
    assert!(!pane.index_by_column);
    cleanup(&pane);
}

/// A column the index can order by asks it again that way; one it can't goes back to the chosen order.
#[test]
fn a_capped_index_search_is_asked_again_in_the_columns_order() {
    let (mut pane, ctx) = pane_with(&["a.txt"]);
    pane.deep = true;
    pane.indexed = true;
    pane.search_note = Some("50,000 found, showing the best 20,000".into());
    pane.sort_index_by_column(SortKey::Size, false, &ctx);
    assert_eq!(pane.index_sort, crate::index::ResultSort::Size);
    assert!(pane.deep_start_at.is_some(), "searched again, biggest first");
    pane.deep_start_at = None;
    pane.sort_index_by_column(SortKey::Size, true, &ctx);
    assert_eq!(pane.index_sort, crate::index::ResultSort::Relevance, "no smallest-first order: back to the best matches, never the biggest shown as smallest");
    assert!(pane.deep_start_at.is_some());
    pane.deep_start_at = None;
    pane.sort_index_by_column(SortKey::Kind, true, &ctx);
    assert!(pane.deep_start_at.is_none(), "already in that order, so nothing is asked again");
    cleanup(&pane);
}
