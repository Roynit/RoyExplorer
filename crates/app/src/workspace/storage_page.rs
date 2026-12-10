//! The Storage page: where a drive's space went. It lists the local drives with their free space,
//! the biggest folders of the one picked (measured on a background thread, shown as they are found)
//! and the folders that usually hold what can be thrown away (temporary files, update downloads,
//! caches), each with its size. The user ticks what to delete; it goes through the folder pane's own confirmation.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, Render, ScrollHandle, Window, div,
    prelude::*, relative,
};
use rust_i18n::t;

use super::Workspace;
use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::components::{Button, ButtonVariant};
use crate::shell::{PlaceKind, Shell};
use crate::theme;
use royexplorer_core::dirsize;
use royexplorer_core::format::format_size;
use royexplorer_core::fs::RealFs;

/// How many of the biggest items of a folder are listed.
const BIGGEST: usize = 30;

/// Folders that usually hold what can be thrown away: the label's key, the environment variable
/// the folder is under and its path from there. Left out when missing or empty.
const CLEANABLE: [(&str, &str, &str); 9] = [
    ("storage.c.temp", "TEMP", ""),
    ("storage.c.win_temp", "SystemRoot", "Temp"),
    (
        "storage.c.win_update",
        "SystemRoot",
        "SoftwareDistribution\\Download",
    ),
    ("storage.c.crash", "LOCALAPPDATA", "CrashDumps"),
    (
        "storage.c.chrome",
        "LOCALAPPDATA",
        "Google\\Chrome\\User Data\\Default\\Cache",
    ),
    (
        "storage.c.edge",
        "LOCALAPPDATA",
        "Microsoft\\Edge\\User Data\\Default\\Cache",
    ),
    ("storage.c.npm", "LOCALAPPDATA", "npm-cache"),
    ("storage.c.pip", "LOCALAPPDATA", "pip\\Cache"),
    ("storage.c.nuget", "USERPROFILE", ".nuget\\packages"),
];

struct Drive {
    label: String,
    path: PathBuf,
    free: u64,
    total: u64,
}

struct Item {
    path: PathBuf,
    bytes: u64,
    dir: bool,
}

struct Cleanable {
    label: String,
    path: PathBuf,
    /// `None` while it is measured.
    bytes: Option<u64>,
}

enum Scan {
    Idle,
    /// Bytes found so far.
    Running(u64),
    /// Done; some folders could not be read.
    Done {
        partial: bool,
    },
}

enum Found {
    Drives(Vec<Drive>),
    Item(Item),
    Finished(Option<dirsize::DirSize>),
    Cleanable(usize, u64),
    /// A rebuildable project folder and its size.
    Project(ProjectKind, PathBuf, u64),
    /// The files kept more than once, when the search of the personal folders ends.
    Duplicates(Vec<Copies>),
}

pub(crate) enum StorageEvent {
    Close,
    /// Show this folder in the tab under the page.
    Open(PathBuf),
    /// Show this file in its folder, selected, so the user can look at it and delete it.
    Reveal(PathBuf),
    /// Delete this file (to the Recycle Bin), once the user confirms.
    Delete(PathBuf),
    /// Delete what is in this folder, once the user confirms.
    Clean(PathBuf),
    /// Delete these (all in one folder), once the user confirms.
    DeleteMany(Vec<PathBuf>),
}

pub(crate) struct StoragePage {
    drives: Option<Vec<Drive>>,
    picked: usize,
    scan: Scan,
    /// The folder being looked into (the picked drive's root to begin with).
    at: PathBuf,
    /// What is in it, biggest first.
    items: Vec<Item>,
    /// What the user ticked, in `at`.
    ticked: std::collections::HashSet<PathBuf>,
    cleanable: Vec<Cleanable>,
    /// Build output and package folders of projects found on the local drives.
    projects: Vec<Cleanable>,
    /// Files kept more than once in the personal folders; `None` while they are looked for.
    duplicates: Option<Vec<Copies>>,
    /// Where the background threads report.
    tx: flume::Sender<Found>,
    /// Stops the measuring of the drive shown when another is picked or the page closes.
    cancel: Arc<AtomicBool>,
    /// Stops every measuring when the page closes.
    quit: Arc<AtomicBool>,
    focus: FocusHandle,
    scroll: ScrollHandle,
}

impl EventEmitter<StorageEvent> for StoragePage {}

impl Focusable for StoragePage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Drop for StoragePage {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.quit.store(true, Ordering::Relaxed);
    }
}

/// The folders of [`CLEANABLE`] that exist here.
fn cleanable_folders() -> Vec<(&'static str, PathBuf)> {
    CLEANABLE
        .iter()
        .filter_map(|&(key, var, sub)| {
            let base = PathBuf::from(std::env::var_os(var)?);
            let path = if sub.is_empty() { base } else { base.join(sub) };
            path.is_dir().then_some((key, path))
        })
        .collect()
}

impl StoragePage {
    pub(crate) fn new(shell: Arc<dyn Shell>, cx: &mut Context<Self>) -> Self {
        let quit = Arc::new(AtomicBool::new(false));
        let cleanable_at = cleanable_folders();
        let cleanable = cleanable_at
            .iter()
            .map(|(key, path)| Cleanable {
                label: t!(*key).into_owned(),
                path: path.clone(),
                bytes: None,
            })
            .collect();
        let (tx, rx) = flume::unbounded();
        {
            let (tx, quit) = (tx.clone(), Arc::clone(&quit));
            crate::explorer::spawn_thread("storage-drives", move || {
                let drives: Vec<Drive> = shell
                    .load_places()
                    .into_iter()
                    .filter(|p| matches!(p.kind, PlaceKind::Drive { remote: false, .. }))
                    .filter(|p| shell.is_fixed_disk(&p.path))
                    .filter_map(|p| match p.kind {
                        PlaceKind::Drive {
                            space: Some((free, total)),
                            ..
                        } => Some(Drive {
                            label: p.label,
                            path: p.path,
                            free,
                            total,
                        }),
                        _ => None,
                    })
                    .collect();
                let roots: Vec<PathBuf> = drives.iter().map(|d: &Drive| d.path.clone()).collect();
                if !quit.load(Ordering::Relaxed) {
                    let _ = tx.send(Found::Drives(drives));
                }
                find_project_folders(&roots, &quit, &mut |kind, path| {
                    let bytes = dirsize::dir_size(&RealFs, &path, &quit).map_or(0, |s| s.bytes);
                    if !quit.load(Ordering::Relaxed) {
                        let _ = tx.send(Found::Project(kind, path, bytes));
                    }
                });
            });
        }
        let page = Self {
            drives: None,
            picked: 0,
            scan: Scan::Idle,
            at: PathBuf::new(),
            items: Vec::new(),
            ticked: std::collections::HashSet::new(),
            cleanable,
            projects: Vec::new(),
            duplicates: None,
            tx,
            cancel: Arc::new(AtomicBool::new(false)),
            quit,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
        };
        page.measure_cleanable();
        page.find_duplicates_in_background();
        Self::listen(rx, cx);
        page
    }

    /// Measures every folder of the cleanable list again, each on a thread of its own.
    fn measure_cleanable(&self) {
        for (i, c) in self.cleanable.iter().enumerate() {
            let (tx, quit, path) = (self.tx.clone(), Arc::clone(&self.quit), c.path.clone());
            crate::explorer::spawn_thread("storage-cleanable", move || {
                let bytes = dirsize::dir_size(&RealFs, &path, &quit).map_or(0, |s| s.bytes);
                if !quit.load(Ordering::Relaxed) {
                    let _ = tx.send(Found::Cleanable(i, bytes));
                }
            });
        }
    }

    /// Applies what the background threads find as it arrives.
    fn listen(rx: flume::Receiver<Found>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            while let Ok(found) = rx.recv_async().await {
                if this.update(cx, |this, cx| this.apply(found, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn apply(&mut self, found: Found, cx: &mut Context<Self>) {
        match found {
            Found::Drives(drives) => {
                self.drives = Some(drives);
                // The system drive first, which is what a full disk usually is.
                let system = std::env::var_os("SystemDrive").map(PathBuf::from);
                self.picked = self
                    .drives
                    .as_ref()
                    .and_then(|d| {
                        d.iter().position(|d| {
                            system.as_deref().is_some_and(|s| {
                                d.path
                                    .to_string_lossy()
                                    .to_lowercase()
                                    .starts_with(&s.to_string_lossy().to_lowercase())
                            })
                        })
                    })
                    .unwrap_or(0);
                self.pick(self.picked);
            }
            Found::Item(item) => {
                if let Scan::Running(sum) = &mut self.scan {
                    *sum += item.bytes;
                }
                self.items.push(item);
                self.items
                    .sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
                self.items.truncate(BIGGEST);
            }
            Found::Finished(total) => {
                self.scan = Scan::Done {
                    partial: total.is_none_or(|t| t.partial),
                };
            }
            Found::Project(kind, path, bytes) => {
                // `target` is named by the project it belongs to; a marked cache by itself.
                let from = if path
                    .file_name()
                    .is_some_and(|n| n == "target" || n == "node_modules")
                {
                    path.parent().unwrap_or(&path)
                } else {
                    &path
                };
                let name = short(from);
                let label = match kind {
                    ProjectKind::Build => t!("storage.p.build", name = name),
                    ProjectKind::Packages => t!("storage.p.packages", name = name),
                };
                self.projects.push(Cleanable {
                    label: label.into_owned(),
                    path,
                    bytes: Some(bytes),
                });
            }
            Found::Duplicates(groups) => self.duplicates = Some(groups),
            Found::Cleanable(i, bytes) => {
                if let Some(c) = self.cleanable.get_mut(i) {
                    c.bytes = Some(bytes);
                }
            }
        }
        cx.notify();
    }

    /// Looks into drive `ix`'s root.
    fn pick(&mut self, ix: usize) {
        let Some(root) = self
            .drives
            .as_ref()
            .and_then(|d| d.get(ix))
            .map(|d| d.path.clone())
        else {
            return;
        };
        self.picked = ix;
        self.look_into(root);
    }

    /// Measures what is in `at`, folders and files, stopping the measuring of the one before.
    fn look_into(&mut self, at: PathBuf) {
        self.cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Arc::clone(&cancel);
        self.items.clear();
        self.ticked.clear();
        self.scan = Scan::Running(0);
        self.at = at.clone();
        let (tx, root) = (self.tx.clone(), at);
        crate::explorer::spawn_thread("storage-scan", move || {
            // The loose files first: a few big ones (the paging file, a disk image) are often
            // what a full drive is.
            if let Ok(read) = std::fs::read_dir(&root) {
                for entry in read.filter_map(Result::ok) {
                    if let Ok(meta) = entry.metadata()
                        && meta.is_file()
                        && !cancel.load(Ordering::Relaxed)
                    {
                        let _ = tx.send(Found::Item(Item {
                            path: entry.path(),
                            bytes: meta.len(),
                            dir: false,
                        }));
                    }
                }
            }
            let mut found = |sub: dirsize::SubSize| {
                if !cancel.load(Ordering::Relaxed) {
                    let _ = tx.send(Found::Item(Item {
                        path: sub.path,
                        bytes: sub.size.bytes,
                        dir: true,
                    }));
                }
            };
            let total = dirsize::dir_size_tree(&RealFs, &root, 1, &cancel, &mut found);
            if !cancel.load(Ordering::Relaxed) {
                let _ = tx.send(Found::Finished(total));
            }
        });
    }
}

fn bar(share: f32, fill: gpui::Rgba) -> gpui::Div {
    div()
        .h(theme::scaled_px(4.))
        .rounded(theme::R_FULL)
        .bg(theme::line())
        .overflow_hidden()
        .child(
            div()
                .h_full()
                .w(relative(share.clamp(0., 1.)))
                .rounded(theme::R_FULL)
                .bg(fill),
        )
}

fn heading(text: String) -> gpui::Div {
    div().map(theme::type_page_section).child(text)
}

fn note(text: String) -> gpui::Div {
    div()
        .text_size(theme::fs_13())
        .text_color(theme::text_muted())
        .child(text)
}

/// The last part of `path`, or all of it for a root.
fn short(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

impl Render for StoragePage {
    #[expect(
        clippy::too_many_lines,
        reason = "the page's layout, read top to bottom"
    )]
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::redraw::drawing(cx.entity_id());
        crate::keynav::set_view(Some(self.scroll.clone()));
        let title = t!("storage.title").into_owned();
        let mut page = div()
            .w_full()
            .max_w(theme::scaled_px(900.))
            .flex()
            .flex_col()
            .gap(theme::s_12())
            .child(
                div()
                    .id("storage-title")
                    .debug_selector(|| "storage-title".to_owned())
                    .a11y(gpui::Role::Heading, title.clone())
                    .aria_level(1)
                    .map(theme::type_page_title)
                    .child(title),
            )
            .child(note(t!("storage.subtitle").into_owned()));

        // Drives.
        page = page.child(heading(t!("storage.drives").into_owned()));
        match &self.drives {
            None => page = page.child(note(t!("storage.scanning").into_owned())),
            Some(drives) => {
                for (i, drive) in drives.iter().enumerate() {
                    let used = drive.total.saturating_sub(drive.free);
                    let share = used as f32 / drive.total.max(1) as f32;
                    let on = i == self.picked;
                    page = page.child(
                        div()
                            .id(("storage-drive", i))
                            .px(theme::s_16())
                            .py(theme::s_12())
                            .flex()
                            .flex_col()
                            .gap(theme::s_8())
                            .rounded(theme::r_8())
                            .bg(theme::card())
                            .border_1()
                            .border_color(if on { theme::signal() } else { theme::line() })
                            .cursor_pointer()
                            .hover(|s| s.bg(theme::wash()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.pick(i);
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(theme::s_8())
                                    .child(crate::assets::tinted(
                                        Icon::Drive,
                                        theme::icon(),
                                        theme::text_muted(),
                                    ))
                                    .child(div().flex_1().child(drive.label.clone()))
                                    .child(
                                        div()
                                            .text_size(theme::fs_12())
                                            .text_color(theme::text_muted())
                                            .child(
                                                t!(
                                                    "storage.free_of",
                                                    free = format_size(drive.free),
                                                    total = format_size(drive.total)
                                                )
                                                .into_owned(),
                                            ),
                                    ),
                            )
                            .child(bar(share, theme::usage_fill(share))),
                    );
                }
            }
        }

        // What is in the folder being looked into, with the picked drive's root to begin with:
        // folders open here, and what is ticked goes together.
        if self
            .drives
            .as_ref()
            .is_some_and(|d| d.get(self.picked).is_some())
        {
            let root = self
                .drives
                .as_ref()
                .and_then(|d| d.get(self.picked))
                .map(|d| d.path.clone())
                .unwrap_or_default();
            let up = (self.at != root)
                .then(|| self.at.parent().map(Path::to_path_buf))
                .flatten();
            page = page.child(heading(
                t!("storage.biggest_in", path = self.at.display().to_string()).into_owned(),
            ));
            if let Some(up) = up {
                page = page.child(
                    div().flex().child(
                        Button::new("storage-up", t!("storage.up").into_owned())
                            .variant(ButtonVariant::Subtle)
                            .key_stop()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.look_into(up.clone());
                                cx.notify();
                            })),
                    ),
                );
            }
            let top = self.items.first().map_or(1, |f| f.bytes).max(1);
            for (i, item) in self.items.iter().enumerate() {
                page = page.child(self.item_row(i, item, top, cx));
            }
            page = page.child(note(match &self.scan {
                Scan::Running(sum) => {
                    t!("storage.measuring", size = format_size(*sum)).into_owned()
                }
                Scan::Done { partial: true } => t!("storage.partial").into_owned(),
                Scan::Idle | Scan::Done { partial: false } => String::new(),
            }));
            if !self.ticked.is_empty() {
                let paths: Vec<PathBuf> = self.ticked.iter().cloned().collect();
                let size: u64 = self
                    .items
                    .iter()
                    .filter(|i| self.ticked.contains(&i.path))
                    .map(|i| i.bytes)
                    .sum();
                page = page.child(
                    div().flex().child(
                        Button::new(
                            "storage-delete-ticked",
                            t!(
                                "storage.delete_ticked",
                                count = paths.len(),
                                size = format_size(size)
                            )
                            .into_owned(),
                        )
                        .variant(ButtonVariant::DangerOutline)
                        .key_stop()
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(StorageEvent::DeleteMany(paths.clone()));
                        })),
                    ),
                );
            }
        }

        // What can usually be thrown away, and the projects' own build output and packages.
        let usual = self.cleanable.iter().enumerate();
        let usual = Self::biggest_first(usual);
        if !usual.is_empty() {
            page = page
                .child(heading(t!("storage.cleanable").into_owned()))
                .child(note(t!("storage.cleanable_hint").into_owned()));
            for (i, c) in usual {
                page = page.child(Self::clean_row(("storage-clean", i), c, cx));
            }
        }
        let mine = Self::biggest_first(self.projects.iter().enumerate());
        if !mine.is_empty() {
            page = page
                .child(heading(t!("storage.projects").into_owned()))
                .child(note(t!("storage.projects_hint").into_owned()));
            for (i, c) in mine {
                page = page.child(Self::clean_row(("storage-project", i), c, cx));
            }
        }
        page = page.children(self.duplicates_section(cx));

        div()
            .id("storage-scroll")
            .key_context("StoragePage")
            .track_focus(&self.focus)
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .on_key_down(cx.listener(|_, e: &gpui::KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" {
                    cx.emit(StorageEvent::Close);
                }
            }))
            .child(
                div()
                    .w_full()
                    .px(theme::s_32())
                    .pt(theme::s_24())
                    .pb(theme::s_32())
                    .flex()
                    .justify_center()
                    .child(page),
            )
    }
}

pub(super) struct StorageView {
    view: gpui::Entity<StoragePage>,
    /// Tab that owns the page.
    pub(super) owner: super::pages::Owner,
    _events: gpui::Subscription,
}

impl Workspace {
    /// Whether the active tab is showing the Storage page.
    pub(super) fn storage_open(&self) -> bool {
        self.pages
            .storage
            .as_ref()
            .is_some_and(|p| self.shows(&p.owner))
    }

    /// Opens the page in a new tab, or switches to the tab that already has it.
    pub(crate) fn open_storage(
        &mut self,
        _: &OpenStorage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let existing = self.pages.storage.as_ref().map(|p| p.owner.clone());
        if self.go_to_page(existing.as_ref(), window, cx) {
            return;
        }
        let shell = Arc::clone(&self.services.shell);
        let view = cx.new(|cx| StoragePage::new(shell, cx));
        let events = cx.subscribe_in(&view, window, Self::on_storage_event);
        self.open_page_tab(window, cx);
        let owner = self.owner_here(true, cx);
        self.pages.storage = Some(StorageView {
            view,
            owner,
            _events: events,
        });
        if let Some(focus) = self.storage_focus(cx) {
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    pub(super) fn storage_focus(&self, cx: &App) -> Option<FocusHandle> {
        self.pages.storage.as_ref().map(|p| p.view.focus_handle(cx))
    }

    pub(super) fn close_storage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(page) = self.pages.storage.take() {
            self.dismiss_page(&page.owner, window, cx);
        }
    }

    fn on_storage_event(
        &mut self,
        _: &gpui::Entity<StoragePage>,
        event: &StorageEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            StorageEvent::Close => self.close_storage(window, cx),
            StorageEvent::Open(path) => self.show_folder_from_storage(path, None, window, cx),
            StorageEvent::Reveal(file) => {
                let name = file
                    .file_name()
                    .map(|n| Arc::<str>::from(n.to_string_lossy().as_ref()));
                if let Some(folder) = file.parent() {
                    self.show_folder_from_storage(folder, name, window, cx);
                }
            }
            StorageEvent::Delete(file) => {
                if let Some(folder) = file.parent() {
                    self.show_folder_from_storage(folder, None, window, cx);
                }
                let view = self.active_view().clone();
                view.update(cx, |e, cx| {
                    e.delete_dropped(vec![file.clone()], false, window, cx)
                });
            }
            StorageEvent::DeleteMany(paths) => {
                if let Some(folder) = paths.first().and_then(|p| p.parent()) {
                    self.show_folder_from_storage(folder, None, window, cx);
                }
                let view = self.active_view().clone();
                let paths = paths.clone();
                view.update(cx, |e, cx| e.delete_dropped(paths, false, window, cx));
            }
            StorageEvent::Clean(path) => {
                // Cleaning shows the folder first: the confirmation belongs to the folder's pane,
                // which the page covers, and the user should see what is going.
                self.show_folder_from_storage(path, None, window, cx);
                self.delete_contents_of(path.clone(), window, cx);
            }
        }
    }

    /// The folder opens in the tab the page was opened over, and the page goes.
    fn show_folder_from_storage(
        &mut self,
        path: &Path,
        select: Option<Arc<str>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pages.storage.take().is_none() {
            return;
        }
        let (view, path) = (self.active_view().clone(), path.to_path_buf());
        view.update(cx, |e, cx| {
            e.navigate_selecting(path, royexplorer_core::NavKind::New, select, cx);
        });
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Asks to delete what is in `folder` (the folder stays), as pressing Shift+Delete on all of
    /// it would: the same confirmation, operation queue and progress, so the user can cancel, and
    /// files in use are reported by the queue instead of being skipped silently.
    fn delete_contents_of(&mut self, folder: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let view = self.active_view().clone();
        let (tx, rx) = flume::bounded(1);
        crate::explorer::spawn_thread("storage-children", move || {
            let items: Vec<PathBuf> = std::fs::read_dir(&folder).map_or_else(
                |_| Vec::new(),
                |read| read.filter_map(Result::ok).map(|e| e.path()).collect(),
            );
            let _ = tx.send(items);
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(items) = rx.recv_async().await else {
                return;
            };
            if items.is_empty() {
                return;
            }
            let _ = this.update_in(cx, |_, window, cx| {
                view.update(cx, |e, cx| e.delete_dropped(items, false, window, cx));
            });
        })
        .detach();
    }

    /// Called before paint: closes the page once its tab is gone or has navigated elsewhere.
    pub(super) fn storage_follow_navigation(&mut self, cx: &App) {
        if self
            .pages
            .storage
            .as_ref()
            .is_some_and(|page| !self.owner_alive(&page.owner, cx))
        {
            self.pages.storage = None;
        }
    }

    /// The Storage page for the content area, or `None` when it is closed.
    pub(super) fn render_storage_page(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let page = self
            .pages
            .storage
            .as_ref()
            .filter(|p| self.shows(&p.owner))?;
        let top_bar = div()
            .h(theme::h_bar())
            .flex_none()
            .flex()
            .items_center()
            .gap(theme::s_2())
            .pr(theme::s_8())
            .children(Self::page_lead(cx))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(theme::s_8())
                    .px(theme::s_8())
                    .child(crate::assets::tinted(
                        Icon::Drive,
                        theme::icon(),
                        theme::text_muted(),
                    ))
                    .child(
                        div()
                            .font_weight(theme::FW_STRONG)
                            .child(t!("storage.title").into_owned()),
                    ),
            )
            .child(super::drag_area("storage-drag", cx).flex_1().h_full())
            .children(Self::page_caption(window, cx));
        Some(
            div()
                .id("storage-page")
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .child(top_bar)
                .children(self.tab_strip_under_bar(window, cx))
                .child(
                    div()
                        .relative()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .mr(theme::paper_gap())
                        .mb(theme::paper_gap())
                        .rounded(theme::r_paper())
                        .bg(theme::paper())
                        .shadow(theme::elev_2())
                        .overflow_hidden()
                        .child(page.view.clone()),
                )
                .into_any_element(),
        )
    }
}

/// What Windows needs to run: never offered for deleting from here. Names at a drive's root.
const SYSTEM_NAMES: [&str; 15] = [
    "windows",
    "program files",
    "program files (x86)",
    "programdata",
    "users",
    "system volume information",
    "$recycle.bin",
    "recovery",
    "pagefile.sys",
    "hiberfil.sys",
    "swapfile.sys",
    "boot",
    "efi",
    "$winreagent",
    "documents and settings",
];

/// Whether `path` is the system's: at a drive's root one of [`SYSTEM_NAMES`], or under the
/// Windows folder.
fn is_system(path: &Path) -> bool {
    let at_root = path.parent().is_some_and(|p| p.parent().is_none());
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if at_root && SYSTEM_NAMES.contains(&name.as_str()) {
        return true;
    }
    std::env::var_os("SystemRoot").is_some_and(|root| {
        let (a, b) = (
            path.to_string_lossy().to_lowercase(),
            PathBuf::from(root).to_string_lossy().to_lowercase(),
        );
        a == b || a.starts_with(&format!("{b}\\"))
    })
}

/// What a well-known item is, in words (the locale key), by its name.
fn hint_key(path: &Path) -> Option<&'static str> {
    let name = path.file_name()?.to_string_lossy().to_lowercase();
    Some(match name.as_str() {
        "pagefile.sys" | "swapfile.sys" => "storage.h.pagefile",
        "hiberfil.sys" => "storage.h.hiberfil",
        "windows" => "storage.h.windows",
        "program files" | "program files (x86)" => "storage.h.programs",
        "programdata" => "storage.h.programdata",
        "users" => "storage.h.users",
        "appdata" => "storage.h.appdata",
        "$recycle.bin" => "storage.h.recycle",
        _ => return None,
    })
}

impl StoragePage {
    /// One folder or file of the one looked into: a tick box (not for the system's), its name and
    /// what it is, its size, and Open; a folder opens here to look inside it.
    fn item_row(
        &self,
        i: usize,
        item: &Item,
        top: u64,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let system = is_system(&item.path);
        let (path, open, look) = (item.path.clone(), item.path.clone(), item.path.clone());
        let this = cx.entity().downgrade();
        let name = short(&item.path);
        let dir = item.dir;
        let ticked = self.ticked.contains(&item.path);
        let hint = hint_key(&item.path)
            .map(|key| t!(key).into_owned())
            .or_else(|| system.then(|| t!("storage.h.system").into_owned()));
        div()
            .id(("storage-item", i))
            .px(theme::s_16())
            .py(theme::s_8())
            .flex()
            .flex_col()
            .gap(theme::s_6())
            .rounded(theme::r_8())
            .hover(|s| s.bg(theme::wash()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::s_8())
                    .child(
                        crate::components::Checkbox::new(("storage-tick", i), name.clone(), ticked)
                            .disabled(system)
                            .key_stop()
                            .on_toggle(move |on, _, cx| {
                                let _ = this.update(cx, |this, cx| {
                                    if on {
                                        this.ticked.insert(path.clone());
                                    } else {
                                        this.ticked.remove(&path);
                                    }
                                    cx.notify();
                                });
                            }),
                    )
                    .child(
                        div()
                            .id(("storage-name", i))
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .when(dir, |d| d.cursor_pointer())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if dir {
                                    this.look_into(look.clone());
                                    cx.notify();
                                }
                            }))
                            .child(div().truncate().child(if dir {
                                format!("{name}\\")
                            } else {
                                name
                            }))
                            .children(hint.map(|h| {
                                div()
                                    .text_size(theme::fs_12())
                                    .text_color(theme::text_subtle())
                                    .child(h)
                            })),
                    )
                    .child(
                        div()
                            .text_color(theme::text_muted())
                            .child(format_size(item.bytes)),
                    )
                    .child(
                        Button::new(("storage-show", i), t!("storage.open").into_owned())
                            .variant(ButtonVariant::Subtle)
                            .key_stop()
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(if dir {
                                    StorageEvent::Open(open.clone())
                                } else {
                                    StorageEvent::Reveal(open.clone())
                                });
                            })),
                    ),
            )
            .child(bar(item.bytes as f32 / top as f32, theme::signal()))
    }
}

gpui::actions!(workspace, [OpenStorage]);

/// What a rebuildable project folder holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProjectKind {
    /// Compiler output (a Rust `target` folder, or any folder marked with a `CACHEDIR.TAG`)
    Build,
    /// `node_modules`, put back by the package manager
    Packages,
}

/// Folders a walk does not go into: the system's and the apps', never where projects are kept.
const NOT_WALKED: [&str; 8] = [
    "AppData",
    "Windows",
    "Program Files",
    "Program Files (x86)",
    "ProgramData",
    "$Recycle.Bin",
    "System Volume Information",
    "$WinREAgent",
];

/// How deep below a root the walk looks for project folders.
const PROJECT_DEPTH: usize = 12;
/// The walk gives up after this long (a drive with millions of folders).
const PROJECT_WALK: std::time::Duration = std::time::Duration::from_secs(300);

/// The signature a `CACHEDIR.TAG` starts with (bford.info/cachedir): the folder holds only what
/// can be made again.
const CACHEDIR_SIGNATURE: &str = "Signature: 8a477f597d28d172789f06886806bc55";

fn is_cache_dir(dir: &Path) -> bool {
    std::fs::read(dir.join("CACHEDIR.TAG"))
        .is_ok_and(|tag| tag.starts_with(CACHEDIR_SIGNATURE.as_bytes()))
}

/// Calls `found` for each folder under `roots` that a build or a package manager makes again: a
/// `target` next to a `Cargo.toml`, a folder marked as a cache (`CACHEDIR.TAG`, which Cargo writes
/// in any target folder, wherever it is), a `node_modules` next to a `package.json`. It does not go
/// into those, nor into system folders or ones whose name starts with a dot.
fn find_project_folders(
    roots: &[PathBuf],
    quit: &AtomicBool,
    found: &mut dyn FnMut(ProjectKind, PathBuf),
) {
    let started = std::time::Instant::now();
    let mut stack: Vec<(PathBuf, usize)> = roots.iter().map(|r| (r.clone(), 0)).collect();
    while let Some((dir, depth)) = stack.pop() {
        if quit.load(Ordering::Relaxed) || started.elapsed() > PROJECT_WALK {
            return;
        }
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read.filter_map(Result::ok) {
            if !entry
                .file_type()
                .is_ok_and(|t| t.is_dir() && !t.is_symlink())
            {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            if name == "node_modules" && dir.join("package.json").is_file() {
                found(ProjectKind::Packages, path);
            } else if (name == "target" && dir.join("Cargo.toml").is_file()) || is_cache_dir(&path)
            {
                found(ProjectKind::Build, path);
            } else if depth + 1 < PROJECT_DEPTH
                && !name.starts_with('.')
                && !NOT_WALKED.contains(&name.as_str())
            {
                stack.push((path, depth + 1));
            }
        }
    }
}

impl StoragePage {
    /// The rows that hold something (or are still measured), the biggest first.
    fn biggest_first<'a>(
        rows: impl Iterator<Item = (usize, &'a Cleanable)>,
    ) -> Vec<(usize, &'a Cleanable)> {
        let mut rows: Vec<_> = rows.filter(|(_, c)| c.bytes != Some(0)).collect();
        rows.sort_by_key(|(_, c)| std::cmp::Reverse(c.bytes.unwrap_or(0)));
        rows
    }

    /// One folder that can be cleaned: what it is, where, its size, and Open and Clean up.
    fn clean_row(
        id: (&'static str, usize),
        c: &Cleanable,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let (open, clean) = (c.path.clone(), c.path.clone());
        div()
            .id(id)
            .px(theme::s_16())
            .py(theme::s_8())
            .flex()
            .items_center()
            .gap(theme::s_8())
            .rounded(theme::r_8())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(c.label.clone())
                    .child(
                        div()
                            .text_size(theme::fs_12())
                            .text_color(theme::text_subtle())
                            .truncate()
                            .child(c.path.display().to_string()),
                    ),
            )
            .child(
                div()
                    .text_color(theme::text_muted())
                    .child(c.bytes.map_or_else(|| "…".to_owned(), format_size)),
            )
            .child(
                Button::new((id.0, id.1 * 2), t!("storage.open").into_owned())
                    .variant(ButtonVariant::Subtle)
                    .key_stop()
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(StorageEvent::Open(open.clone()));
                    })),
            )
            .child(
                Button::new((id.0, id.1 * 2 + 1), t!("storage.clean").into_owned())
                    .variant(ButtonVariant::DangerOutline)
                    .key_stop()
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(StorageEvent::Clean(clean.clone()));
                    })),
            )
    }
}

/// Files smaller than this are not looked at for copies: they hold little, and there are many.
const MIN_DUPLICATE: u64 = 1 << 20;
/// How many groups of copies the page lists.
const DUPLICATE_GROUPS: usize = 12;
/// A first look at each candidate reads this much; only files that still match are read whole.
const HEAD_BYTES: usize = 64 << 10;

/// The same file in more than one place.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Copies {
    /// Each copy's size.
    size: u64,
    paths: Vec<PathBuf>,
}

impl Copies {
    /// What keeping one copy would free.
    fn wasted(&self) -> u64 {
        self.size * (self.paths.len() as u64 - 1)
    }
}

/// A cloud file whose data is not on this PC: reading it would download it.
#[cfg(windows)]
fn not_here(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt as _;
    // OFFLINE, RECALL_ON_OPEN and RECALL_ON_DATA_ACCESS.
    meta.file_attributes() & (0x1000 | 0x0004_0000 | 0x0040_0000) != 0
}

#[cfg(not(windows))]
fn not_here(_: &std::fs::Metadata) -> bool {
    false
}

/// The SHA-256 of the first `limit` bytes of `path` (all of it with `usize::MAX`), `None` when it
/// can't be read.
fn digest_of(path: &Path, limit: usize) -> Option<String> {
    use sha2::{Digest as _, Sha256};
    use std::io::Read as _;
    let mut file = std::fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 << 10];
    let mut left = limit;
    while left > 0 {
        let want = buf.len().min(left);
        let n = file.read(&mut buf[..want]).ok()?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        left -= n;
    }
    Some(royexplorer_core::format::hex(&hasher.finalize()))
}

/// The files of `roots` that exist in more than one place with the same content, the most
/// wasteful first. Files of the same size are compared by their first bytes, then whole, by
/// SHA-256, so two files are called copies only when they are the same.
fn find_duplicates(roots: &[PathBuf], quit: &AtomicBool) -> Vec<Copies> {
    let started = std::time::Instant::now();
    let mut by_size: std::collections::HashMap<u64, Vec<PathBuf>> =
        std::collections::HashMap::new();
    let mut stack: Vec<PathBuf> = roots.to_vec();
    while let Some(dir) = stack.pop() {
        if quit.load(Ordering::Relaxed) || started.elapsed() > PROJECT_WALK {
            return Vec::new();
        }
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read.filter_map(Result::ok) {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let name = entry.file_name().to_string_lossy().into_owned();
            if kind.is_symlink() {
                continue;
            }
            if kind.is_dir() {
                if !name.starts_with('.') && name != "node_modules" && name != "target" {
                    stack.push(entry.path());
                }
            } else if let Ok(meta) = entry.metadata()
                && meta.len() >= MIN_DUPLICATE
                && !not_here(&meta)
            {
                by_size.entry(meta.len()).or_default().push(entry.path());
            }
        }
    }
    let mut groups = Vec::new();
    for (size, paths) in by_size.into_iter().filter(|(_, p)| p.len() > 1) {
        // The first bytes, then the whole file, each only among files that still match.
        let mut matching = vec![paths];
        for limit in [HEAD_BYTES, usize::MAX] {
            let mut next = Vec::new();
            for group in matching {
                let mut by_digest: std::collections::HashMap<String, Vec<PathBuf>> =
                    std::collections::HashMap::new();
                for path in group {
                    if quit.load(Ordering::Relaxed) {
                        return Vec::new();
                    }
                    if let Some(digest) = digest_of(&path, limit) {
                        by_digest.entry(digest).or_default().push(path);
                    }
                }
                next.extend(by_digest.into_values().filter(|p| p.len() > 1));
            }
            matching = next;
        }
        groups.extend(matching.into_iter().map(|mut paths| {
            paths.sort();
            Copies { size, paths }
        }));
    }
    groups.sort_by(|a, b| {
        b.wasted()
            .cmp(&a.wasted())
            .then_with(|| a.paths.cmp(&b.paths))
    });
    groups.truncate(DUPLICATE_GROUPS);
    groups
}

/// Where a person keeps their own files.
fn personal_folders() -> Vec<PathBuf> {
    let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from) else {
        return Vec::new();
    };
    [
        "Documents",
        "Desktop",
        "Downloads",
        "Pictures",
        "Videos",
        "Music",
        "OneDrive",
        "source",
    ]
    .iter()
    .map(|name| home.join(name))
    .filter(|p| p.is_dir())
    .collect()
}

impl StoragePage {
    /// Looks for files kept more than once in the personal folders, on a thread of its own.
    fn find_duplicates_in_background(&self) {
        let (tx, quit) = (self.tx.clone(), Arc::clone(&self.quit));
        crate::explorer::spawn_thread("storage-duplicates", move || {
            let groups = find_duplicates(&personal_folders(), &quit);
            if !quit.load(Ordering::Relaxed) {
                let _ = tx.send(Found::Duplicates(groups));
            }
        });
    }

    /// The section about files kept more than once: each group with where its copies are. Nothing
    /// is deleted from here: which copy to keep is the user's to say, in the folders it opens.
    fn duplicates_section(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let mut out = vec![
            heading(t!("storage.dups").into_owned()).into_any_element(),
            note(t!("storage.dups_hint").into_owned()).into_any_element(),
        ];
        let Some(groups) = &self.duplicates else {
            out.push(note(t!("storage.dups_looking").into_owned()).into_any_element());
            return out;
        };
        if groups.is_empty() {
            out.push(note(t!("storage.dups_none").into_owned()).into_any_element());
        }
        for (g, copies) in groups.iter().enumerate() {
            let mut group =
                div()
                    .id(("storage-dup", g))
                    .px(theme::s_16())
                    .py(theme::s_8())
                    .flex()
                    .flex_col()
                    .gap(theme::s_4())
                    .rounded(theme::r_8())
                    .child(
                        div()
                            .flex()
                            .gap(theme::s_8())
                            .child(
                                div().flex_1().min_w_0().truncate().child(
                                    copies.paths.first().map_or_else(String::new, |p| short(p)),
                                ),
                            )
                            .child(
                                div().text_color(theme::text_muted()).child(
                                    t!(
                                        "storage.dups_line",
                                        count = copies.paths.len(),
                                        size = format_size(copies.size),
                                        wasted = format_size(copies.wasted())
                                    )
                                    .into_owned(),
                                ),
                            ),
                    );
            for (k, path) in copies.paths.iter().enumerate() {
                let file = path.clone();
                group = group.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(theme::s_8())
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(theme::fs_12())
                                .text_color(theme::text_subtle())
                                .child(path.display().to_string()),
                        )
                        .child({
                            let file = path.clone();
                            Button::new(
                                ("storage-dup-delete", g * 1000 + k),
                                t!("cmd.delete").into_owned(),
                            )
                            .variant(ButtonVariant::Subtle)
                            .key_stop()
                            .on_click(cx.listener(
                                move |_, _, _, cx| {
                                    cx.emit(StorageEvent::Delete(file.clone()));
                                },
                            ))
                        })
                        .child(
                            Button::new(
                                ("storage-dup-open", g * 1000 + k),
                                t!("storage.open").into_owned(),
                            )
                            .variant(ButtonVariant::Subtle)
                            .key_stop()
                            .on_click(cx.listener(
                                move |_, _, _, cx| {
                                    cx.emit(StorageEvent::Reveal(file.clone()));
                                },
                            )),
                        ),
                );
            }
            out.push(group.into_any_element());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn the_systems_own_items_are_not_offered_for_deleting() {
        assert!(is_system(Path::new(r"C:\pagefile.sys")));
        assert!(is_system(Path::new(r"C:\Windows")));
        assert!(is_system(Path::new(r"D:\Program Files")));
        assert!(!is_system(Path::new(r"C:\Users\me\Downloads")));
        assert!(!is_system(Path::new(r"D:\test\big.bin")));
        assert_eq!(
            hint_key(Path::new(r"C:\hiberfil.sys")),
            Some("storage.h.hiberfil")
        );
        assert_eq!(
            hint_key(Path::new(r"C:\Users\me\AppData")),
            Some("storage.h.appdata")
        );
        assert_eq!(hint_key(Path::new(r"C:\x")), None);
    }

    #[test]
    fn it_finds_build_output_and_packages_but_not_lookalikes() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        touch(&root.join("rust/Cargo.toml"), "");
        touch(&root.join("rust/target/debug/x.o"), "x");
        touch(&root.join("web/package.json"), "{}");
        touch(&root.join("web/node_modules/a/index.js"), "x");
        // A `target` with no Cargo.toml, a `node_modules` with no package.json: not ours.
        touch(&root.join("plain/target/file"), "x");
        touch(&root.join("loose/node_modules/file"), "x");
        // Cargo's own mark finds a target folder wherever it is, under any name.
        touch(
            &root.join("elsewhere/out/CACHEDIR.TAG"),
            &format!("{CACHEDIR_SIGNATURE}\n# marker"),
        );
        touch(
            &root.join("elsewhere/other/CACHEDIR.TAG"),
            "not the signature",
        );
        // Nothing is looked for inside a folder already found.
        touch(&root.join("rust/target/inner/Cargo.toml"), "");
        touch(&root.join("rust/target/inner/target/y"), "y");
        // Or in folders that start with a dot.
        touch(&root.join(".hidden/p/Cargo.toml"), "");
        touch(&root.join(".hidden/p/target/z"), "z");

        let mut got = Vec::new();
        find_project_folders(
            &[root.to_path_buf()],
            &AtomicBool::new(false),
            &mut |k, p| {
                got.push((k, p.strip_prefix(root).unwrap().to_path_buf()));
            },
        );
        got.sort_by(|a, b| a.1.cmp(&b.1));
        assert_eq!(
            got,
            vec![
                (ProjectKind::Build, PathBuf::from("elsewhere/out")),
                (ProjectKind::Build, PathBuf::from("rust/target")),
                (ProjectKind::Packages, PathBuf::from("web/node_modules")),
            ]
        );
    }

    #[test]
    fn it_finds_files_that_are_the_same_and_not_those_that_only_look_alike() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let big = |fill: u8, tail: u8| {
            let mut data = vec![fill; MIN_DUPLICATE as usize];
            *data.last_mut().unwrap() = tail;
            data
        };
        std::fs::create_dir_all(root.join("a")).unwrap();
        std::fs::create_dir_all(root.join("b")).unwrap();
        std::fs::write(root.join("a/photo.bin"), big(7, 1)).unwrap();
        std::fs::write(root.join("b/photo copy.bin"), big(7, 1)).unwrap();
        // Same size and same start, different end: not a copy.
        std::fs::write(root.join("b/other.bin"), big(7, 2)).unwrap();
        // Same content but too small to bother with.
        std::fs::write(root.join("a/tiny.txt"), b"x").unwrap();
        std::fs::write(root.join("b/tiny.txt"), b"x").unwrap();

        let found = find_duplicates(&[root.to_path_buf()], &AtomicBool::new(false));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].size, MIN_DUPLICATE);
        assert_eq!(found[0].wasted(), MIN_DUPLICATE);
        let names: Vec<_> = found[0].paths.iter().map(|p| short(p)).collect();
        assert_eq!(names, ["photo.bin", "photo copy.bin"]);
    }
}
