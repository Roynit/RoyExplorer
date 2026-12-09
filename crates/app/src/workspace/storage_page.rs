//! The Storage page: where a drive's space went. It lists the local drives with their free space,
//! the biggest folders of the one picked (measured on a background thread, shown as they are found)
//! and the folders that usually hold what can be thrown away (temporary files, update downloads,
//! caches), each with its size. It only reads: nothing is deleted from here.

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

/// How many of a drive's biggest folders are listed.
const BIGGEST: usize = 15;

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
    Folder(PathBuf, u64),
    Finished(Option<dirsize::DirSize>),
    Cleanable(usize, u64),
}

pub(crate) enum StorageEvent {
    Close,
    /// Show this folder in the tab under the page.
    Open(PathBuf),
    /// Delete what is in this folder, once the user confirms.
    Clean(PathBuf),
}

pub(crate) struct StoragePage {
    drives: Option<Vec<Drive>>,
    picked: usize,
    scan: Scan,
    /// The picked drive's folders, biggest first.
    folders: Vec<(PathBuf, u64)>,
    cleanable: Vec<Cleanable>,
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
                let drives = shell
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
                if !quit.load(Ordering::Relaxed) {
                    let _ = tx.send(Found::Drives(drives));
                }
            });
        }
        let page = Self {
            drives: None,
            picked: 0,
            scan: Scan::Idle,
            folders: Vec::new(),
            cleanable,
            tx,
            cancel: Arc::new(AtomicBool::new(false)),
            quit,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
        };
        page.measure_cleanable();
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
            Found::Folder(path, bytes) => {
                if let Scan::Running(sum) = &mut self.scan {
                    *sum += bytes;
                }
                self.folders.push((path, bytes));
                self.folders
                    .sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                self.folders.truncate(BIGGEST);
            }
            Found::Finished(total) => {
                self.scan = Scan::Done {
                    partial: total.is_none_or(|t| t.partial),
                };
            }
            Found::Cleanable(i, bytes) => {
                if let Some(c) = self.cleanable.get_mut(i) {
                    c.bytes = Some(bytes);
                }
            }
        }
        cx.notify();
    }

    /// Measures drive `ix`'s folders, stopping the measuring of the one before.
    fn pick(&mut self, ix: usize) {
        let Some(root) = self
            .drives
            .as_ref()
            .and_then(|d| d.get(ix))
            .map(|d| d.path.clone())
        else {
            return;
        };
        self.cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Arc::clone(&cancel);
        self.picked = ix;
        self.folders.clear();
        self.scan = Scan::Running(0);
        let tx = self.tx.clone();
        crate::explorer::spawn_thread("storage-scan", move || {
            let mut found = |sub: dirsize::SubSize| {
                if !cancel.load(Ordering::Relaxed) {
                    let _ = tx.send(Found::Folder(sub.path, sub.size.bytes));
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

        // The picked drive's biggest folders.
        if let Some(drive) = self.drives.as_ref().and_then(|d| d.get(self.picked)) {
            page = page.child(heading(
                t!("storage.biggest", drive = drive.path.display().to_string()).into_owned(),
            ));
            let top = self.folders.first().map_or(1, |f| f.1).max(1);
            for (i, (path, bytes)) in self.folders.iter().enumerate() {
                let open = path.clone();
                page = page.child(
                    div()
                        .id(("storage-folder", i))
                        .px(theme::s_16())
                        .py(theme::s_8())
                        .flex()
                        .flex_col()
                        .gap(theme::s_6())
                        .rounded(theme::r_8())
                        .cursor_pointer()
                        .hover(|s| s.bg(theme::wash()))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(StorageEvent::Open(open.clone()));
                        }))
                        .child(
                            div()
                                .flex()
                                .gap(theme::s_8())
                                .child(div().flex_1().min_w_0().truncate().child(short(path)))
                                .child(
                                    div()
                                        .text_color(theme::text_muted())
                                        .child(format_size(*bytes)),
                                ),
                        )
                        .child(bar(*bytes as f32 / top as f32, theme::signal())),
                );
            }
            page = page.child(note(match &self.scan {
                Scan::Running(sum) => {
                    t!("storage.measuring", size = format_size(*sum)).into_owned()
                }
                Scan::Done { partial: true } => t!("storage.partial").into_owned(),
                Scan::Idle | Scan::Done { partial: false } => String::new(),
            }));
        }

        // What can usually be thrown away.
        let mut found: Vec<(usize, &Cleanable)> = self
            .cleanable
            .iter()
            .enumerate()
            .filter(|(_, c)| c.bytes != Some(0))
            .collect();
        found.sort_by_key(|(_, c)| std::cmp::Reverse(c.bytes.unwrap_or(0)));
        if !found.is_empty() {
            page = page
                .child(heading(t!("storage.cleanable").into_owned()))
                .child(note(t!("storage.cleanable_hint").into_owned()));
            for (i, c) in found {
                let open = c.path.clone();
                let clean = c.path.clone();
                page = page.child(
                    div()
                        .id(("storage-clean", i))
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
                            Button::new(("storage-open", i), t!("storage.open").into_owned())
                                .variant(ButtonVariant::Subtle)
                                .key_stop()
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(StorageEvent::Open(open.clone()));
                                })),
                        )
                        .child(
                            Button::new(
                                ("storage-clean-button", i),
                                t!("storage.clean").into_owned(),
                            )
                            .variant(ButtonVariant::DangerOutline)
                            .key_stop()
                            .on_click(cx.listener(
                                move |_, _, _, cx| {
                                    cx.emit(StorageEvent::Clean(clean.clone()));
                                },
                            )),
                        ),
                );
            }
        }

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
            StorageEvent::Open(path) => self.show_folder_from_storage(path, window, cx),
            StorageEvent::Clean(path) => {
                // Cleaning shows the folder first: the confirmation belongs to the folder's pane,
                // which the page covers, and the user should see what is going.
                self.show_folder_from_storage(path, window, cx);
                self.delete_contents_of(path.clone(), window, cx);
            }
        }
    }

    /// The folder opens in the tab the page was opened over, and the page goes.
    fn show_folder_from_storage(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pages.storage.take().is_none() {
            return;
        }
        let (view, path) = (self.active_view().clone(), path.to_path_buf());
        view.update(cx, |e, cx| {
            e.navigate(path, royexplorer_core::NavKind::New, cx);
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

gpui::actions!(workspace, [OpenStorage]);
