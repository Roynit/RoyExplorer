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
