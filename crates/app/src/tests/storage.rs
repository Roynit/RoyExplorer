//! The Storage page: it opens in a tab of its own and Escape closes it.

use gpui::TestAppContext;

use super::*;

#[gpui::test]
fn the_page_opens_and_escape_closes_it(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\o", vec![file("a.txt", 1)]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\o");
    ws.update_in(cx, |ws, window, cx| {
        ws.open_storage(&crate::workspace::OpenStorage, window, cx);
    });
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("storage-title").is_some(),
        "the page's heading is drawn"
    );
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("storage-title").is_none(),
        "Escape closes the page"
    );
}

#[gpui::test]
fn home_notes_a_nearly_full_system_drive(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\o", vec![file("a.txt", 1)]);
    let shell = Arc::new(FakeShell::default());
    let (ws, cx) = setup_workspace_with(cx, fs, Arc::clone(&shell), r"C:\o");
    cx.run_until_parked();
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    let drive = |free_gb: u64| Place {
        label: "Disk (C:)".into(),
        path: PathBuf::from(r"C:\"),
        kind: PlaceKind::Drive {
            remote: false,
            space: Some((free_gb << 30, 500 << 30)),
        },
    };
    let has_free = |v: &Explorer, gb: u64| {
        v.places.iter().any(|p| {
            matches!(p.kind, PlaceKind::Drive { space: Some((free, _)), .. } if free == gb << 30)
        })
    };
    cx.simulate_resize(gpui::size(gpui::px(1400.), gpui::px(900.)));

    // Plenty of room: no note.
    shell.extra_places.lock().push(drive(200));
    cx.cx.update(crate::workspace::reload_places_everywhere);
    wait_until(cx, &view, "the roomy drive", |v| has_free(v, 200));
    open_home(cx, false);
    cx.run_until_parked();
    assert!(cx.debug_bounds("home-low-space").is_none());

    // Nearly full: the note shows.
    shell.extra_places.lock().clear();
    shell.extra_places.lock().push(drive(2));
    cx.cx.update(crate::workspace::reload_places_everywhere);
    wait_until(cx, &view, "the nearly full drive", |v| has_free(v, 2));
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("home-low-space").is_some(),
        "the note shows"
    );
}
