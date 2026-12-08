// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! The documents of one window, as tabs (the strip above the title row).
//!
//! A window has one [`TabSet`]: the editors it holds, in tab order, and the one shown. Every tab is a whole editor (its own
//! document, undo, scroll and save state: `BaseEditor`), so showing another one moves no document: the window's root view
//! becomes that tab's (`Window::replace_root`, with the `Root` that holds the overlays), and the tab left behind keeps its
//! state in its entity, which the set holds.
//!
//! The set is a global keyed by the window's handle (a window's state; `tests/window_state_rule.rs` forbids a `thread_local!`).
//! A window with one tab behaves as before: no strip is drawn and ⌘W closes the window.

use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::component::{ActiveTheme as _, Root, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::editor::BaseEditor;

/// The setting: a file opened while a document is in front opens as another tab of that window (`0`: a window of its own).
pub const OPEN_IN_TAB_KEY: &str = "app.open-in-tab";

/// Whether a file opens as another tab of the window in front (the default) or in a window of its own.
pub fn open_in_tabs() -> bool {
    crate::settings::get(OPEN_IN_TAB_KEY).map(|value| value != "0").unwrap_or(true)
}

/// The documents of one window, in tab order, and the index of the one shown.
pub struct TabSet {
    tabs: Vec<Entity<BaseEditor>>,
    active: usize,
}

impl TabSet {
    /// A set holding one document: the window's first.
    pub fn new(first: Entity<BaseEditor>) -> Self {
        Self { tabs: vec![first], active: 0 }
    }

    /// The documents, in tab order.
    pub fn tabs(&self) -> &[Entity<BaseEditor>] {
        &self.tabs
    }

    /// How many documents the window has.
    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    /// The document shown.
    pub fn active(&self) -> Option<&Entity<BaseEditor>> {
        self.tabs.get(self.active)
    }

    /// Where the document shown is in the order.
    pub fn active_index(&self) -> usize {
        self.active
    }

    /// Where document `id` is in the order, if the window holds it.
    pub fn position_of(&self, id: EntityId) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.entity_id() == id)
    }

    /// Add `tab` at the end and answer where it was put (the shown one does not change: `activate` does).
    pub fn push(&mut self, tab: Entity<BaseEditor>) -> usize {
        self.tabs.push(tab);
        self.tabs.len() - 1
    }

    /// Show the document at `index`, if there is one there; the shown one does not change when there is not.
    pub fn activate(&mut self, index: usize) -> bool {
        if index >= self.tabs.len() {
            return false;
        }
        self.active = index;
        true
    }

    /// Take the document at `index` out, keeping the shown one the same document when it is still there (else the one
    /// before, else the one after). Answers the document taken out.
    pub fn remove(&mut self, index: usize) -> Option<Entity<BaseEditor>> {
        if index >= self.tabs.len() {
            return None;
        }
        let removed = self.tabs.remove(index);
        if self.tabs.is_empty() {
            self.active = 0;
        } else if index < self.active {
            self.active -= 1;
        } else if index == self.active {
            self.active = self.active.min(self.tabs.len() - 1);
        }
        Some(removed)
    }

    /// The next (or the previous) document in the order, wrapping round at the ends; the shown one when it is the only one.
    pub fn neighbour(&self, forward: bool) -> usize {
        if self.tabs.len() < 2 {
            return self.active;
        }
        if forward {
            (self.active + 1) % self.tabs.len()
        } else {
            (self.active + self.tabs.len() - 1) % self.tabs.len()
        }
    }
}

/// The tab sets of the windows, by the window's handle.
#[derive(Default)]
pub struct WindowTabs(HashMap<AnyWindowHandle, Entity<TabSet>>);

impl Global for WindowTabs {}

/// The tabs of window `handle`, when it has any.
pub fn of_handle(handle: AnyWindowHandle, cx: &App) -> Option<Entity<TabSet>> {
    cx.try_global::<WindowTabs>()?.0.get(&handle).cloned()
}

/// The tabs of the window being drawn.
pub fn of(window: &Window, cx: &App) -> Option<Entity<TabSet>> {
    of_handle(window.window_handle(), cx)
}

/// The window a file opened from outside the app goes to (a double-click, `open`, a second start): the window in front, or
/// the one used last when the system gives the app no front window (a screen with no window manager, the tests).
pub fn front_window(cx: &App) -> Option<AnyWindowHandle> {
    cx.active_window().or_else(|| crate::open_documents::OpenDocuments::mru(cx).first().map(|doc| doc.window))
}

/// The document the window shows.
pub fn active_editor(window: &Window, cx: &App) -> Option<Entity<BaseEditor>> {
    of(window, cx).and_then(|set| set.read(cx).active().cloned())
}

/// Start the window's tabs with its first document (the window already made). A window that has a set keeps it.
pub fn install(window: &mut Window, first: Entity<BaseEditor>, cx: &mut App) -> Entity<TabSet> {
    let handle = window.window_handle();
    if let Some(set) = of_handle(handle, cx) {
        return set;
    }
    let set = cx.new(|_| TabSet::new(first));
    if cx.try_global::<WindowTabs>().is_none() {
        cx.set_global(WindowTabs::default());
    }
    cx.global_mut::<WindowTabs>().0.insert(handle, set.clone());
    set
}

/// The window is gone: its set with it (the entities go when the last handle to them does).
pub fn forget(handle: AnyWindowHandle, cx: &mut App) {
    if cx.try_global::<WindowTabs>().is_some() {
        cx.global_mut::<WindowTabs>().0.remove(&handle);
    }
}

/// The window with id `id` is closed (`App::on_window_closed`): its set is forgotten, so that the table does not keep the
/// entities of a window that cannot show them again.
pub fn forget_window_id(id: WindowId, cx: &mut App) {
    if cx.try_global::<WindowTabs>().is_some() {
        cx.global_mut::<WindowTabs>().0.retain(|handle, _| handle.window_id() != id);
    }
}

/// Make `editor` the view of the window: the tab shown says where it stands in the open-documents table (it is not drawn any
/// more), the window's root view becomes the editor's (with the `Root` and its overlays), and the keys go to it.
pub fn activate_editor(editor: Entity<BaseEditor>, window: &mut Window, cx: &mut App) {
    if let Some(set) = of(window, cx) {
        if let Some(left) = set.read(cx).active().cloned() {
            if left.entity_id() != editor.entity_id() {
                left.update(cx, |left, cx| left.sync_open_documents(window, cx));
            }
        }
    }
    let focus = editor.read(cx).focus_handle.clone();
    window.replace_root(cx, |window, cx| Root::new(editor.clone(), window, cx));
    // The title row names the file the window shows, and a tab switch changed the file: opening a file set the title once, for the
    // file of the first tab, so every switch (and the tab a file is opened into) says its own name here.
    editor.read(cx).refresh_window_title(window);
    focus.focus(window, cx);
}

/// Show the window's tab `index`, once the update that asked has finished (the window cannot replace its root inside the
/// update of the view it is replacing).
pub fn activate_later(handle: AnyWindowHandle, index: usize, cx: &mut App) {
    cx.defer(move |cx| {
        let _ = handle.update(cx, |_, window, cx| {
            let Some(set) = of(window, cx) else { return };
            let editor = set.update(cx, |set, cx| {
                if !set.activate(index) {
                    return None;
                }
                cx.notify();
                set.active().cloned()
            });
            if let Some(editor) = editor {
                activate_editor(editor, window, cx);
            }
        });
    });
}

/// Show the tab of document `id`, once the update that asked has finished.
pub fn activate_document_later(handle: AnyWindowHandle, id: EntityId, cx: &mut App) {
    cx.defer(move |cx| {
        let _ = handle.update(cx, |_, window, cx| {
            let Some(set) = of(window, cx) else { return };
            let Some(index) = set.read(cx).position_of(id) else { return };
            let editor = set.update(cx, |set, cx| {
                if !set.activate(index) {
                    return None;
                }
                cx.notify();
                set.active().cloned()
            });
            if let Some(editor) = editor {
                activate_editor(editor, window, cx);
            }
        });
    });
}

/// The document of the window that shows (or is loading) `path`, the shown one or another tab. The tab `skip` is not read
/// (the caller's own: an entity cannot be read while it is being updated).
pub fn editor_showing(handle: AnyWindowHandle, path: &std::path::Path, skip: Option<EntityId>, cx: &App) -> Option<Entity<BaseEditor>> {
    let set = of_handle(handle, cx)?;
    let tabs = set.read(cx).tabs().to_vec();
    tabs.into_iter().find(|tab| Some(tab.entity_id()) != skip && tab.read(cx).shows_path(path))
}

/// The first document of the window, other than the one shown, with changes not saved.
pub fn first_dirty_other(window: &Window, cx: &App) -> Option<Entity<BaseEditor>> {
    let set = of(window, cx)?;
    let set = set.read(cx);
    let active = set.active().map(|tab| tab.entity_id());
    set.tabs().iter().find(|tab| Some(tab.entity_id()) != active && tab.read(cx).is_dirty()).cloned()
}

/// Move to `editor`'s tab and ask whether to save its changes (the window's close asks one tab at a time).
pub fn ask_to_close_later(handle: AnyWindowHandle, editor: Entity<BaseEditor>, cx: &mut App) {
    cx.defer(move |cx| {
        let _ = handle.update(cx, |_, window, cx| {
            if let Some(set) = of(window, cx) {
                if let Some(index) = set.read(cx).position_of(editor.entity_id()) {
                    set.update(cx, |set, cx| {
                        set.activate(index);
                        cx.notify();
                    });
                }
            }
            activate_editor(editor.clone(), window, cx);
            editor.update(cx, |editor, cx| editor.ask_to_save(true, cx));
        });
    });
}

/// The tab `id` of the window is closed (its question answered, or it had no changes): it leaves the set and the table of open
/// documents, and the tab after it (or before, or none: the window closes with its last tab) is shown.
pub fn remove_tab_later(handle: AnyWindowHandle, id: EntityId, cx: &mut App) {
    cx.defer(move |cx| {
        let _ = handle.update(cx, |_, window, cx| {
            let Some(set) = of(window, cx) else { return };
            let (next, last) = set.update(cx, |set, cx| {
                let Some(index) = set.position_of(id) else { return (None, false) };
                set.remove(index);
                cx.notify();
                (set.active().cloned(), set.is_empty())
            });
            // The document has left the window, so it leaves the table of open documents too: the table would go on listing a
            // document no tab shows (its last name and unsaved mark) until a later sync pruned it.
            crate::open_documents::OpenDocuments::unregister(cx, id);
            match next {
                // The tab shown now tells the table it is the one in front: `activate_editor` syncs only the tab being left, and
                // the set's shown tab is already this one, so nothing else would.
                Some(next) => {
                    next.update(cx, |next, cx| next.sync_open_documents(window, cx));
                    activate_editor(next, window, cx)
                }
                None if last => window.remove_window(),
                None => {}
            }
        });
    });
}

/// Whether the window shows its documents as tabs (more than one).
pub fn has_tabs(window: &Window, cx: &App) -> bool {
    of(window, cx).is_some_and(|set| set.read(cx).len() > 1)
}

/// Open `path` as another tab of the window, when the window already shows a file (a window on its start view takes the file
/// itself, as before). Answers whether the tab was made.
#[cfg(not(target_family = "wasm"))]
pub fn open_path_in_tab(handle: AnyWindowHandle, path: std::path::PathBuf, cx: &mut App) -> bool {
    handle
        .update(cx, |_, window, cx| {
            let Some(set) = of(window, cx) else { return false };
            let Some(current) = set.read(cx).active().cloned() else { return false };
            // A window with no document (the start view) takes the file itself, as before; a window that shows one opens the file
            // as another tab, whatever that document is (a new one never changed too: the setting said tabs).
            if !current.read(cx).has_document {
                return false;
            }
            let editor = cx.new(|cx| {
                let mut editor = BaseEditor::new(ibis_doc_model::Presentation::new(), window, cx);
                editor.open_path(path.clone(), None, window, cx);
                editor
            });
            set.update(cx, |set, cx| {
                set.push(editor.clone());
                cx.notify();
            });
            activate_editor(editor, window, cx);
            true
        })
        .unwrap_or(false)
}

/// `open_path_in_tab`, once the update that asked has finished (the Open dialog, the recent files and a drop ask from inside
/// the window's own update, where the window cannot be updated again).
#[cfg(not(target_family = "wasm"))]
pub fn open_path_in_tab_later(handle: AnyWindowHandle, path: std::path::PathBuf, cx: &mut App) {
    cx.defer(move |cx| {
        open_path_in_tab(handle, path, cx);
    });
}

/// The strip of tabs above the title row, when the window has more than one document; `None` with one (the title row has its
/// name).
pub fn render_tab_strip(editor: &Entity<BaseEditor>, me: &BaseEditor, window: &Window, cx: &mut Context<BaseEditor>) -> Option<AnyElement> {
    let set = of(window, cx)?;
    let rows: Vec<(EntityId, SharedString, bool)> = {
        let set = set.read(cx);
        if set.len() < 2 {
            return None;
        }
        set.tabs()
            .iter()
            .map(|tab| {
                // The tab being drawn is read from the editor itself: an entity cannot be read while it is being updated.
                if tab.entity_id() == me.entity_id {
                    (me.entity_id, me.file_name.clone().unwrap_or_default(), me.is_dirty())
                } else {
                    let tab = tab.read(cx);
                    (tab.entity_id, tab.file_name.clone().unwrap_or_default(), tab.is_dirty())
                }
            })
            .collect()
    };
    let shown = editor.entity_id();
    let weak = editor.downgrade();
    let handle = window.window_handle();
    // The strip's colours are the theme's, so that the dark appearance turns them over with the rest of the chrome: the strip is
    // the title row's colour (`chrome::APP_BG`, as `chrome.rs` draws that row), the tab shown the surface the document under it goes
    // on from, the labels the theme's text (the ✕ its muted one) and a tab pointed at the accent the theme gives a list row.
    let theme = cx.theme();
    let (surface, text, muted, hover) = (theme.background, theme.foreground, theme.muted_foreground, theme.accent);
    let strip: Hsla = crate::palette::rgb(crate::chrome::APP_BG).into();
    let mut row = h_flex().id("tab-strip").h(px(30.)).flex_shrink_0().w_full().items_end().gap(px(2.)).px(px(8.)).overflow_hidden().bg(strip);
    for (index, (id, name, dirty)) in rows.into_iter().enumerate() {
        let is_shown = id == shown;
        // That tab is shown (`activate_later`: the root view is replaced once this update has finished).
        let handler: crate::chrome::Handler = Rc::new(move |_this, _window, cx| activate_later(handle, index, cx));
        let close: crate::chrome::Handler = Rc::new(move |_this, window, cx| {
            let handle = window.window_handle();
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, cx| {
                    let Some(set) = of(window, cx) else { return };
                    let Some(editor) = set.read(cx).tabs().iter().find(|tab| tab.entity_id() == id).cloned() else { return };
                    editor.update(cx, |editor, cx| editor.close_tab(window, cx));
                });
            });
        });
        row = row.child(
            h_flex()
                .id(("tab", index))
                .flex_none()
                .max_w(px(220.))
                .h(px(28.))
                .px(px(10.))
                .gap(px(6.))
                .items_center()
                .rounded(px(6.))
                .cursor_pointer()
                .bg(if is_shown { surface } else { strip })
                .when(!is_shown, |d| d.hover(|s| s.bg(hover)))
                .on_click(crate::chrome::listener(&weak, &handler))
                .child(div().min_w_0().truncate().text_size(px(12.)).text_color(text).child(name))
                .when(dirty, |d| d.child(div().text_size(px(10.)).text_color(text).child("●")))
                .when(is_shown, |d| {
                    let weak = weak.clone();
                    d.child(
                        div()
                            .id(("tab-close", index))
                            .size(px(16.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(3.))
                            .cursor_pointer()
                            .hover(|s| s.bg(hover))
                            .on_click(crate::chrome::listener(&weak, &close))
                            .child(crate::chrome::icon("close", 12., muted)),
                    )
                }),
        );
    }
    Some(row.into_any_element())
}
