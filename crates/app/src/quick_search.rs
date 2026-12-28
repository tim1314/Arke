// Copyright (C) 2026 Koimsurai
// SPDX-License-Identifier: AGPL-3.0-only
// Additional terms under section 7 of the license: see NOTICE.

//! The quick search box: Ctrl pressed twice opens a small window of its own, over whatever
//! program has the foreground (see `platform::double_ctrl`), searching the whole computer
//! through the index.
//!
//! Typing searches as it goes (`arke_core::SearchService`); the results are listed under the
//! box. Enter or a click opens the hit, a right click its menu: open it, or open its folder with
//! it selected. Esc closes the window.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use arke_core::SearchHit;
use arke_core::takeover::Target;
use gpui::{
    App, Context, Entity, FocusHandle, Focusable, KeyBinding, MouseButton, MouseDownEvent, Point,
    Subscription, Task, UniformListScrollHandle, Window, WindowBounds, WindowHandle, WindowOptions,
    actions, div, prelude::*, px, size,
};

use crate::assets::Icon;
use crate::explorer::Services;
use crate::text_input::{InputEvent, TextInput};
use crate::theme;

actions!(
    quick_search,
    [QuickSearchClose, QuickSearchDown, QuickSearchUp]
);

const CONTEXT: &str = "QuickSearch";
const WIDTH: f32 = 760.;
const HEIGHT: f32 = 520.;
/// Hits listed for one query (the index's best first).
const MAX_QUICK_HITS: usize = 200;

/// Height of the box with no hits: its search row alone (the list shows only when there are
/// hits, and the box is as tall as what it shows).
fn input_only_height() -> f32 {
    f32::from(theme::h_ctl() + theme::s_12() * 2.)
}

pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", QuickSearchClose, Some(CONTEXT)),
        KeyBinding::new("down", QuickSearchDown, Some(CONTEXT)),
        KeyBinding::new("up", QuickSearchUp, Some(CONTEXT)),
    ]);
}

/// Opens the box (or brings the open one forward), searching the whole computer.
pub(crate) fn open(cx: &mut App, services: Services) -> Option<WindowHandle<QuickSearch>> {
    if let Some(handle) = cx
        .windows()
        .into_iter()
        .find_map(|w| w.downcast::<QuickSearch>())
    {
        let _ = handle.update(cx, |this, window, cx| {
            this.reset(window, cx);
            window.activate_window();
        });
        return Some(handle);
    }
    let bounds = gpui::Bounds::centered(None, size(px(WIDTH), px(input_only_height())), cx);
    let opened = cx.open_window_sync(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(gpui::TitlebarOptions {
                title: Some(t!("quick_search.title").into()),
                appears_transparent: true,
                ..Default::default()
            }),
            focus: true,
            // Above whatever program it was opened from, until it is closed.
            kind: gpui::WindowKind::PopUp,
            window_background: if theme::mica() {
                gpui::WindowBackgroundAppearance::MicaBackdrop
            } else {
                gpui::WindowBackgroundAppearance::Opaque
            },
            ..Default::default()
        },
        move |window, cx| cx.new(|cx| QuickSearch::new(services, window, cx)),
    );
    match opened {
        Ok(handle) => Some(handle),
        Err(err) => {
            log::error!("cannot open the quick search window: {err:#}");
            None
        }
    }
}

/// The open box: its input and what the index found for it.
pub(crate) struct QuickSearch {
    services: Services,
    input: Entity<TextInput>,
    hits: Arc<Vec<Arc<SearchHit>>>,
    cursor: Option<usize>,
    scroll: UniformListScrollHandle,
    /// The hit whose right-click menu is open, and where it was drawn.
    menu: Option<(usize, Point<gpui::Pixels>)>,
    focus: FocusHandle,
    /// The height the window was last made, so it is resized only when what it shows changes.
    shown_height: f32,
    _input: Subscription,
    /// The query in flight: dropped (and so stopped) by the next one.
    search_task: Task<()>,
}

impl Focusable for QuickSearch {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl QuickSearch {
    fn new(services: Services, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            let mut input = TextInput::new("", cx);
            input.set_placeholder(t!("quick_search.placeholder").into_owned(), cx);
            input
        });
        let input_subscription = cx.subscribe_in(&input, window, Self::on_input);
        window.focus(&input.focus_handle(cx), cx);
        // Opened from another program: take the foreground so the keys (Esc, typing) come here.
        window.activate_window();
        let focus = cx.focus_handle();
        Self {
            services,
            input,
            hits: Arc::default(),
            cursor: None,
            scroll: UniformListScrollHandle::new(),
            menu: None,
            focus,
            shown_height: input_only_height(),
            _input: input_subscription,
            search_task: Task::ready(()),
        }
    }

    /// The box is opened again: empty it and search anew.
    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hits = Arc::default();
        self.cursor = None;
        self.menu = None;
        self.input.update(cx, |input, cx| input.set_text("", cx));
        window.focus(&self.input.focus_handle(cx), cx);
        cx.notify();
    }
    // ==BODY==

    /// Typing searches; Enter opens the cursor hit; Esc closes.
    fn on_input(
        &mut self,
        _: &Entity<TextInput>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Changed => self.restart(cx),
            InputEvent::Confirm => {
                if let Some(ix) = self.cursor.or_else(|| (!self.hits.is_empty()).then_some(0)) {
                    self.open_hit(ix, window, cx);
                }
            }
            InputEvent::Cancel => Self::close(window, cx),
        }
    }

    /// Searches the text again, over the whole computer: the index's names, as the main
    /// window's "This PC" search does.
    fn restart(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).text().to_owned();
        self.hits = Arc::default();
        self.cursor = None;
        // The index has names only: `content:` is left out.
        let query = arke_core::index_query::without_content(&text)
            .trim()
            .to_string();
        let search = (!query.is_empty())
            .then(|| {
                crate::global_search::GlobalSearch::global(cx).and_then(|g| {
                    g.read(cx).search(
                        query,
                        MAX_QUICK_HITS,
                        false,
                        arke_core::index_query::BestBy::Match,
                        cx,
                    )
                })
            })
            .flatten();
        let Some(search) = search else {
            self.search_task = Task::ready(());
            cx.notify();
            return;
        };
        self.search_task = cx.spawn(async move |this, cx| {
            let found = search.await;
            let _ = this.update(cx, |this, cx| {
                this.hits = crate::explorer::scope::to_results(found, 0).hits;
                this.cursor = None;
                cx.notify();
            });
        });
        cx.notify();
    }

    /// Full path of hit `ix`: an index hit's `rel` is its full path.
    fn path_of(&self, ix: usize) -> Option<PathBuf> {
        Some(PathBuf::from(&*self.hits.get(ix)?.rel))
    }

    /// Opens hit `ix` with the shell, as the main window would, and closes the box.
    fn open_hit(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.path_of(ix) else {
            return;
        };
        // The shell may take its time (a slow handler, a program starting): never on the UI
        // thread, which would freeze the box.
        let shell = Arc::clone(&self.services.shell);
        cx.background_spawn(async move {
            if let Err(err) = shell.open(&path, None) {
                log::warn!("quick search: cannot open {}: {err}", path.display());
            }
        })
        .detach();
        Self::close(window, cx);
    }

    /// Opens the folder holding hit `ix`, with it selected, in the main window, and closes the
    /// box.
    fn reveal_hit(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.path_of(ix) else {
            return;
        };
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            return;
        };
        let name = name.to_string_lossy().into_owned();
        crate::open_request::open_target(
            cx,
            &self.services,
            Target::Folder(parent.to_path_buf()),
            &[name],
            None,
        );
        Self::close(window, cx);
    }

    fn close(window: &mut Window, cx: &mut Context<Self>) {
        window.remove_window();
        cx.notify();
    }

    /// Moves the cursor, scrolling the row into view.
    fn move_cursor(&mut self, down: bool, cx: &mut Context<Self>) {
        if self.hits.is_empty() {
            return;
        }
        let last = self.hits.len() - 1;
        let to = match (self.cursor, down) {
            (None, true) => 0,
            (None, false) => last,
            (Some(at), true) => (at + 1).min(last),
            (Some(at), false) => at.saturating_sub(1),
        };
        self.cursor = Some(to);
        self.scroll
            .scroll_to_item(to, gpui::ScrollStrategy::Nearest);
        cx.notify();
    }

    /// One result row: icon, name, and its folder below the box's root.
    fn render_row(&self, ix: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(hit) = self.hits.get(ix) else {
            return div().into_any_element();
        };
        let entry = &hit.entry;
        let icon = crate::explorer::kind_icon(arke_core::filetype::file_kind(entry), theme::icon());
        let parent = Path::new(&*hit.rel)
            .parent()
            .map_or_else(String::new, |p| p.to_string_lossy().into_owned());
        let chosen = self.cursor == Some(ix);
        let menu = self.menu.as_ref().is_some_and(|(m, _)| *m == ix);
        div()
            .id(("quick-hit", ix))
            .flex()
            .items_center()
            .gap(theme::s_8())
            .h(theme::h_row())
            .px(theme::s_12())
            .rounded(theme::r_4())
            .when(chosen || menu, |d| d.bg(theme::wash()))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _: &gpui::ClickEvent, window, cx| {
                if this.menu.take().is_some() {
                    cx.notify();
                    return;
                }
                this.cursor = Some(ix);
                this.open_hit(ix, window, cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.cursor = Some(ix);
                    this.menu = Some((ix, event.position));
                    cx.notify();
                }),
            )
            .child(icon)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(hit.entry.name.to_string()),
            )
            .child(
                div()
                    .flex_none()
                    .max_w(px(300.))
                    .truncate()
                    .text_size(theme::fs_12())
                    .text_color(theme::text_subtle())
                    .child(parent),
            )
            .into_any_element()
    }

    /// The right-click menu of the hit: open it, or open its folder with it selected.
    fn render_menu(ix: usize, at: Point<gpui::Pixels>, cx: &mut Context<Self>) -> impl IntoElement {
        let row = |id: &'static str,
                   icon: Icon,
                   label: String,
                   run: fn(&mut Self, usize, &mut Window, &mut Context<Self>)| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(theme::s_8())
                .h(theme::h_row())
                .px(theme::s_12())
                .rounded(theme::r_4())
                .cursor_pointer()
                .hover(|d| d.bg(theme::wash()))
                .on_click(cx.listener(move |this, _: &gpui::ClickEvent, window, cx| {
                    this.menu = None;
                    run(this, ix, window, cx);
                }))
                .child(icon_element(icon))
                .child(label)
        };
        div()
            .absolute()
            .left(at.x)
            .top(at.y)
            .w(px(220.))
            .p(theme::s_4())
            .flex()
            .flex_col()
            .rounded(theme::r_4())
            .bg(theme::overlay())
            .shadow(theme::elev_float())
            .occlude()
            .child(row(
                "quick-menu-open",
                Icon::ViewList,
                t!("menu.open").into_owned(),
                Self::open_hit,
            ))
            .child(row(
                "quick-menu-location",
                Icon::Subfolders,
                t!("menu.open_file_location").into_owned(),
                Self::reveal_hit,
            ))
    }
}

fn icon_element(icon: Icon) -> impl IntoElement {
    gpui::svg()
        .path(icon.path())
        .size(theme::icon_sm())
        .text_color(theme::text_subtle())
}

impl gpui::Render for QuickSearch {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let menu = self.menu;
        let count = self.hits.len();
        // The list shows only when there are hits: the box is as tall as what it shows.
        let height = if count > 0 {
            HEIGHT
        } else {
            input_only_height()
        };
        if (self.shown_height - height).abs() > f32::EPSILON {
            self.shown_height = height;
            window.resize(size(px(WIDTH), px(height)));
        }
        let list = crate::explorer::item_list(
            "quick-hits",
            count,
            &self.scroll,
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                range.map(|ix| this.render_row(ix, cx)).collect::<Vec<_>>()
            }),
        )
        .min_h_0();
        div()
            .id("quick-search")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            // Esc closes the box wherever the keys are in it (the input's own handling may not
            // reach the action binding).
            .on_key_down(cx.listener(|_, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    Self::close(window, cx);
                }
            }))
            .flex()
            .flex_col()
            .size_full()
            // The menu is placed at the pointer in window coordinates: the window's root.
            .relative()
            .bg(theme::paper())
            .text_color(theme::text())
            .on_action(cx.listener(|_, _: &QuickSearchClose, window, cx| Self::close(window, cx)))
            .on_action(cx.listener(|this, _: &QuickSearchDown, _, cx| this.move_cursor(true, cx)))
            .on_action(cx.listener(|this, _: &QuickSearchUp, _, cx| this.move_cursor(false, cx)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::s_8())
                    .m(theme::s_12())
                    .px(theme::s_12())
                    .h(theme::h_ctl())
                    .rounded(theme::r_4())
                    .bg(theme::surface())
                    .child(icon_element(Icon::Search))
                    .child(div().flex_1().min_w_0().child(self.input.clone()))
                    .child(
                        div()
                            .id("quick-search-close")
                            .flex_none()
                            .cursor_pointer()
                            .rounded(theme::r_4())
                            .p(theme::s_4())
                            .hover(|d| d.bg(theme::wash()))
                            .child(icon_element(Icon::Close))
                            .on_click(cx.listener(|_, _: &gpui::ClickEvent, window, cx| {
                                Self::close(window, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .px(theme::s_12())
                    .when(count > 0, |d| d.child(list)),
            )
            .children(menu.map(|(ix, at)| Self::render_menu(ix, at, cx)))
    }
}
