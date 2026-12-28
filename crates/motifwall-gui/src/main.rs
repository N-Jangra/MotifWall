//! `motifwall-gui`: the settings window, drawn with GTK instead of a browser.

mod backend;
mod clamp;

use clamp::clamp;
use gtk::prelude::*;
use gtk::{gdk, gio, glib, pango};
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

const APP_ID: &str = "io.github.motifwall";

const CSS: &str = "
.page { padding: 8px 24px 80px 24px; }
.title { font-size: 1.8em; font-weight: 800; }
.group { font-weight: 700; margin-top: 14px; }
.card { padding: 4px 16px; border: 1px solid alpha(currentColor, 0.13); border-radius: 12px; background: @theme_base_color; }
.card > .row-box { padding: 10px 0; }
.card > .row-box:not(:first-child) { border-top: 1px solid alpha(currentColor, 0.08); }
.card > .note { padding: 10px 0 6px 0; }
.stat { padding: 12px 16px; }
.big { font-size: 1.7em; font-weight: 700; }
.tile { padding: 6px 6px 8px 6px; border-radius: 12px; }
.art { background: #0b0b0e; border-radius: 10px; }
.star { min-width: 30px; min-height: 30px; padding: 0; margin: 12px; border-radius: 99px; background: alpha(black, 0.55); color: white; border: 0; }
.star:checked { color: #ffcc33; }
.sidebar { padding: 14px 10px; border-right: 1px solid alpha(currentColor, 0.12); }
.sidebar > button { padding: 8px 12px; }
.sidebar > button:checked { background: alpha(@theme_selected_bg_color, 0.2); font-weight: bold; }
.brand { font-weight: bold; font-size: 1.15em; margin: 0 6px 12px 6px; }
.screens { padding: 12px 24px; }
.screens-bar { border-bottom: 1px solid alpha(currentColor, 0.12); }
.message { padding: 8px 18px; border-radius: 10px; background: #222; color: white; margin: 20px; }
.message.error { background: #c93b40; }
";

const PAGES: [(&str, &str, &str); 6] = [
    ("now", "Now showing", "video-display-symbolic"),
    ("library", "Library", "view-grid-symbolic"),
    ("style", "Customize", "applications-graphics-symbolic"),
    ("playlist", "Playlist", "view-list-symbolic"),
    ("resources", "Resources", "power-profile-performance-symbolic"),
    ("settings", "Settings", "preferences-system-symbolic"),
];

type Update = Box<dyn Fn(&Ui, &Value)>;

struct Ui {
    window: gtk::ApplicationWindow,
    state: RefCell<Option<Value>>,
    /// The screen that changes apply to; empty for all of them.
    target: RefCell<String>,
    /// Set while controls are being filled, so that this is not taken as input.
    filling: Cell<bool>,
    /// Put the engine's state into the controls.
    updates: RefCell<Vec<Update>>,
    stack: gtk::Stack,
    screens: gtk::Box,
    screens_shown: RefCell<String>,
    offline: gtk::Label,
    message: gtk::Label,
    message_timer: RefCell<Option<glib::SourceId>>,
    folder: RefCell<String>,
    files: RefCell<Vec<String>>,
    /// Previews still to be made.
    wanted: RefCell<VecDeque<(String, glib::WeakRef<gtk::Picture>)>>,
    making: Cell<u32>,
    previews: RefCell<HashMap<String, PathBuf>>,
    favourites: RefCell<Vec<String>>,
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// A file name as a title.
fn title(path: &str) -> String {
    let name = basename(path);
    let mut name = name.rsplit_once('.').map_or(name, |(stem, _)| stem).to_string();
    for site in ["live-wallpaper", "wallsflow-com", "moewalls-com"] {
        name = name.replace(&format!("-{site}"), "").replace(&format!("_{site}"), "");
    }
    let name = name.replace(['-', '_'], " ");
    let mut letters = name.chars();
    letters.next().map_or_else(String::new, |first| first.to_uppercase().chain(letters).collect())
}

fn monitors(state: &Value) -> Vec<Value> {
    state["monitors"].as_array().cloned().unwrap_or_default()
}

/// Screens that are on come before those that are off.
fn enabled_first(mut list: Vec<Value>) -> Vec<Value> {
    list.sort_by_key(|m| m["settings"]["enabled"] != true);
    list
}

fn words(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| a.to_string()).collect()
}

fn label(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    label.set_wrap(true);
    label
}

fn styled(text: &str, class: &str) -> gtk::Label {
    let l = label(text);
    l.add_css_class(class);
    l
}

fn dim(text: &str) -> gtk::Label {
    styled(text, "dim-label")
}

fn row_box(spacing: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Horizontal, spacing)
}

fn column(spacing: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Vertical, spacing)
}

fn clear(container: &gtk::Box) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}

fn button(text: &str, act: impl Fn() + 'static) -> gtk::Button {
    let button = gtk::Button::with_label(text);
    button.connect_clicked(move |_| act());
    button
}

fn flow(columns: u32) -> gtk::FlowBox {
    let flow = gtk::FlowBox::new();
    flow.set_selection_mode(gtk::SelectionMode::None);
    flow.set_max_children_per_line(columns);
    flow.set_column_spacing(10);
    flow.set_row_spacing(10);
    flow.set_homogeneous(true);
    flow.set_valign(gtk::Align::Start);
    flow
}

/// A heading and a bordered box of rows under it.
fn group(page: &gtk::Box, name: &str) -> gtk::Box {
    page.append(&styled(name, "group"));
    let card = column(0);
    card.add_css_class("card");
    page.append(&card);
    card
}

fn row(card: &gtk::Box, name: &str, note: &str, control: &impl IsA<gtk::Widget>) {
    let line = row_box(16);
    line.add_css_class("row-box");
    let names = column(0);
    names.set_size_request(190, -1);
    names.set_valign(gtk::Align::Center);
    names.append(&label(name));
    if !note.is_empty() {
        let note = dim(note);
        note.set_max_width_chars(28);
        names.append(&note);
    }
    control.set_valign(gtk::Align::Center);
    // Sliders and text fields take the rest of the row; other controls sit at its end.
    if !control.hexpands() {
        names.set_hexpand(true);
        control.set_halign(gtk::Align::End);
    }
    line.append(&names);
    line.append(control);
    card.append(&line);
}

/// How wide a page may grow. Grids of pictures get a little more than forms.
fn width_of(id: &str) -> i32 {
    if id == "library" { 1600 } else { WIDE }
}

const WIDE: i32 = 1500;

/// A line of explanation inside a card.
fn note(text: &str) -> gtk::Label {
    let l = dim(text);
    l.add_css_class("note");
    l
}

/// A new page of the window, with its heading. Returns where to put things.
fn page(ui: &Ui, id: &str, name: &str, about: &str) -> gtk::Box {
    let body = column(8);
    body.add_css_class("page");
    body.append(&styled(name, "title"));
    body.append(&dim(about));
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
    scroll.set_child(Some(&clamp(&body, width_of(id))));
    ui.stack.add_titled(&scroll, Some(id), name);
    body
}

impl Ui {
    fn say(self: &Rc<Self>, text: &str, error: bool) {
        self.message.set_text(text);
        self.message.set_visible(true);
        if error {
            self.message.add_css_class("error");
        } else {
            self.message.remove_css_class("error");
        }
        if let Some(timer) = self.message_timer.take() {
            timer.remove();
        }
        let ui = self.clone();
        let time = Duration::from_millis(if error { 6000 } else { 1800 });
        self.message_timer.replace(Some(glib::timeout_add_local_once(time, move || {
            ui.message.set_visible(false);
            ui.message_timer.take();
        })));
    }

    /// Runs a command, on the chosen screen if `targeted`.
    fn run(self: &Rc<Self>, mut args: Vec<String>, targeted: bool, done: &'static str) {
        let target = self.target.borrow().clone();
        if targeted && !target.is_empty() {
            args.extend(["--monitor".to_string(), target]);
        }
        let ui = self.clone();
        glib::spawn_future_local(async move {
            match gio::spawn_blocking(move || backend::command(&args)).await {
                Ok(Ok(())) => ui.say(done, false),
                Ok(Err(e)) => ui.say(&e, true),
                Err(_) => ui.say("The command failed.", true),
            }
            ui.refresh();
        });
    }

    fn refresh(self: &Rc<Self>) {
        let ui = self.clone();
        glib::spawn_future_local(async move {
            let state = gio::spawn_blocking(backend::status).await.ok().flatten();
            ui.offline.set_visible(state.is_none());
            ui.screens.set_sensitive(state.is_some());
            let Some(state) = state else { return };
            ui.state.replace(Some(state));
            ui.show();
        });
    }

    /// Puts the current state into everything on the window.
    fn show(self: &Rc<Self>) {
        let Some(state) = self.state.borrow().clone() else { return };
        self.filling.set(true);
        self.show_screens(&state);
        for update in self.updates.borrow().iter() {
            update(self, &state);
        }
        self.filling.set(false);
    }

    /// The screens that changes apply to.
    fn targeted(&self, state: &Value) -> Vec<Value> {
        let target = self.target.borrow();
        monitors(state).into_iter().filter(|m| target.is_empty() || m["id"] == target.as_str()).collect()
    }

    fn on_update(&self, update: impl Fn(&Ui, &Value) + 'static) {
        self.updates.borrow_mut().push(Box::new(update));
    }

    /// The row of screens to choose from, with one switch for on and off.
    fn show_screens(self: &Rc<Self>, state: &Value) {
        let all = monitors(state);
        let target = self.target.borrow().clone();
        let shape: Vec<_> = all
            .iter()
            .map(|m| (m["id"].clone(), m["width"].clone(), m["height"].clone(), m["paused"].clone(), m["auto_paused"].clone(), m["settings"]["enabled"].clone()))
            .collect();
        let shape = format!("{target}{shape:?}");
        if *self.screens_shown.borrow() == shape {
            return;
        }
        self.screens_shown.replace(shape);
        clear(&self.screens);
        let lit = all.iter().filter(|m| m["settings"]["enabled"] == true).count();
        let mut choices = Vec::new();
        for m in &enabled_first(all.clone()) {
            let status = if m["settings"]["enabled"] != true {
                "Off"
            } else if m["paused"] == true {
                "Paused"
            } else if m["auto_paused"] == true {
                "Covered"
            } else {
                "Playing"
            };
            let id = m["id"].as_str().unwrap_or_default();
            choices.push((id.to_string(), format!("{id}\n{status} · {}×{}", m["width"], m["height"])));
        }
        choices.push((String::new(), format!("All screens\n{lit} of {} on", all.len())));
        let segments = row_box(0);
        segments.add_css_class("linked");
        let mut first: Option<gtk::ToggleButton> = None;
        for (id, text) in choices {
            let choice = gtk::ToggleButton::with_label(&text);
            choice.set_group(first.as_ref());
            choice.set_active(id == target);
            first.get_or_insert_with(|| choice.clone());
            let ui = self.clone();
            choice.connect_toggled(move |b| {
                if b.is_active() && !ui.filling.get() {
                    ui.target.replace(id.clone());
                    // Not now: this button is about to be replaced.
                    let ui = ui.clone();
                    glib::idle_add_local_once(move || ui.show());
                }
            });
            segments.append(&choice);
        }
        self.screens.append(&segments);
        let on = self.targeted(state).iter().any(|m| m["settings"]["enabled"] == true);
        let power = gtk::Switch::new();
        power.set_active(on);
        power.set_valign(gtk::Align::Center);
        let ui = self.clone();
        power.connect_active_notify(move |s| {
            if ui.filling.get() {
                return;
            }
            let (word, done) = if s.is_active() { ("on", "Wallpaper on") } else { ("off", "Wallpaper off") };
            ui.run(words(&[word]), true, done);
        });
        let name = label("Wallpaper");
        name.set_hexpand(true);
        name.set_xalign(1.0);
        self.screens.append(&name);
        self.screens.append(&power);
    }

    fn open_folder(self: &Rc<Self>, dir: String) {
        let ui = self.clone();
        glib::spawn_future_local(async move {
            match gio::spawn_blocking(move || backend::files(&dir)).await {
                Ok(Ok(folder)) => {
                    ui.folder.replace(folder.dir.clone());
                    ui.files.replace(folder.files);
                    remember_folder(&folder.dir);
                    FOLDER.with(|f| {
                        if let Some(show) = f.borrow().as_ref() {
                            show(&ui, &folder.dir, &folder.dirs);
                        }
                    });
                }
                Ok(Err(e)) => ui.say(&format!("Cannot open that folder: {e}"), true),
                Err(_) => ui.say("Cannot open that folder.", true),
            }
        });
    }

    /// A file's preview. It is made later, a few at a time.
    fn preview(self: &Rc<Self>, file: &str, width: i32, height: i32) -> gtk::Widget {
        if backend::is_web(file) || file.is_empty() {
            let text = gtk::Label::new(Some(if file.is_empty() { "" } else { "</> Web page" }));
            text.set_size_request(width, height);
            return text.upcast();
        }
        let picture = gtk::Picture::new();
        picture.set_content_fit(gtk::ContentFit::Cover);
        picture.set_size_request(width, height);
        picture.set_can_shrink(true);
        picture.add_css_class("art");
        picture.set_overflow(gtk::Overflow::Hidden);
        match self.previews.borrow().get(file) {
            Some(made) => picture.set_filename(Some(made)),
            None => {
                self.wanted.borrow_mut().push_back((file.to_string(), picture.downgrade()));
                self.make_previews();
            }
        }
        picture.upcast()
    }

    fn make_previews(self: &Rc<Self>) {
        while self.making.get() < 3 {
            let Some((file, picture)) = self.wanted.borrow_mut().pop_front() else { return };
            // Gone from the window before its turn came.
            if picture.upgrade().is_none() {
                continue;
            }
            self.making.set(self.making.get() + 1);
            let ui = self.clone();
            glib::spawn_future_local(async move {
                let wanted = file.clone();
                let made = gio::spawn_blocking(move || backend::thumbnail(&wanted)).await.ok().flatten();
                if let Some(made) = made {
                    if let Some(picture) = picture.upgrade() {
                        picture.set_filename(Some(&made));
                    }
                    ui.previews.borrow_mut().insert(file, made);
                }
                ui.making.set(ui.making.get() - 1);
                ui.make_previews();
            });
        }
    }

    /// A drop-down whose choices send `args` followed by the chosen value.
    fn choice(
        self: &Rc<Self>,
        options: &[(&str, &str)],
        args: &[&str],
        targeted: bool,
        read: impl Fn(&Ui, &Value) -> Option<String> + 'static,
    ) -> gtk::DropDown {
        let names: Vec<&str> = options.iter().map(|o| o.1).collect();
        let drop = gtk::DropDown::from_strings(&names);
        drop.set_size_request(240, -1);
        let values: Rc<Vec<String>> = Rc::new(options.iter().map(|o| o.0.to_string()).collect());
        let (ui, args, sent) = (self.clone(), words(args), values.clone());
        drop.connect_selected_notify(move |d| {
            if ui.filling.get() {
                return;
            }
            if let Some(value) = sent.get(d.selected() as usize) {
                let mut args = args.clone();
                args.push(value.clone());
                ui.run(args, targeted, "Saved");
            }
        });
        let shown = drop.clone();
        self.on_update(move |ui, state| {
            let found = read(ui, state).and_then(|v| values.iter().position(|x| *x == v));
            // A value set in the terminal that is not in the list shows as none.
            shown.set_selected(found.map_or(gtk::INVALID_LIST_POSITION, |i| i as u32));
        });
        drop
    }

    fn switch(
        self: &Rc<Self>,
        args: &[&str],
        targeted: bool,
        read: impl Fn(&Ui, &Value) -> bool + 'static,
    ) -> gtk::Switch {
        let switch = gtk::Switch::new();
        switch.set_halign(gtk::Align::Start);
        let (ui, args) = (self.clone(), words(args));
        switch.connect_active_notify(move |s| {
            if ui.filling.get() {
                return;
            }
            let mut args = args.clone();
            args.push(if s.is_active() { "on" } else { "off" }.to_string());
            ui.run(args, targeted, "Saved");
        });
        let shown = switch.clone();
        self.on_update(move |ui, state| shown.set_active(read(ui, state)));
        switch
    }

    /// A slider, saved once it has stopped moving.
    fn slider(
        self: &Rc<Self>,
        (low, high, step): (f64, f64, f64),
        args: &[&str],
        read: impl Fn(&Ui, &Value) -> Option<f64> + 'static,
    ) -> gtk::Scale {
        let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, low, high, step);
        scale.set_hexpand(true);
        scale.set_draw_value(true);
        scale.set_digits(if step < 1.0 { 2 } else { 0 });
        let waiting: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
        let (ui, args, timer) = (self.clone(), words(args), waiting.clone());
        scale.connect_value_changed(move |s| {
            if ui.filling.get() {
                return;
            }
            if let Some(old) = timer.take() {
                old.remove();
            }
            let value = s.value();
            let value = if step < 1.0 { format!("{value:.2}") } else { format!("{value:.0}") };
            let (ui, mut args, done) = (ui.clone(), args.clone(), timer.clone());
            args.push(value);
            timer.replace(Some(glib::timeout_add_local_once(Duration::from_millis(350), move || {
                done.take();
                ui.run(args, true, "Applied");
            })));
        });
        let shown = scale.clone();
        self.on_update(move |ui, state| {
            if waiting.borrow().is_none() {
                if let Some(value) = read(ui, state) {
                    shown.set_value(value);
                }
            }
        });
        scale
    }

    /// A text field, saved on Enter or on leaving it.
    fn entry(
        self: &Rc<Self>,
        hint: &str,
        args: &[&str],
        targeted: bool,
        empty: &'static str,
        read: impl Fn(&Ui, &Value) -> String + 'static,
    ) -> gtk::Entry {
        let entry = gtk::Entry::new();
        entry.set_hexpand(true);
        entry.set_placeholder_text(Some(hint));
        let changed = Rc::new(Cell::new(false));
        let (ui, args, flag) = (self.clone(), words(args), changed.clone());
        let save: Rc<dyn Fn(&gtk::Entry)> = Rc::new(move |e: &gtk::Entry| {
            if !flag.replace(false) {
                return;
            }
            let text = e.text().trim().to_string();
            let mut args = args.clone();
            args.push(if text.is_empty() { empty.to_string() } else { text });
            ui.run(args, targeted, "Saved");
        });
        let (ui, flag) = (self.clone(), changed.clone());
        entry.connect_changed(move |_| {
            if !ui.filling.get() {
                flag.set(true);
            }
        });
        let on_enter = save.clone();
        entry.connect_activate(move |e| on_enter(e));
        let focus = gtk::EventControllerFocus::new();
        let left = entry.clone();
        focus.connect_leave(move |_| save(&left));
        entry.add_controller(focus);
        let shown = entry.clone();
        self.on_update(move |ui, state| {
            if !changed.get() {
                let text = read(ui, state);
                if shown.text() != text {
                    shown.set_text(&text);
                }
            }
        });
        entry
    }
}

type ShowFolder = Box<dyn Fn(&Rc<Ui>, &str, &[String])>;

thread_local! {
    /// How the library page draws a folder once it has been read.
    static FOLDER: RefCell<Option<ShowFolder>> = const { RefCell::new(None) };
}

fn settings_file(name: &str) -> PathBuf {
    glib::user_config_dir().join("motifwall").join(name)
}

fn remember_folder(dir: &str) {
    let _ = std::fs::write(settings_file("gui-folder"), dir);
}

/// The first monitor the changes apply to, and its settings.
fn first(ui: &Ui, state: &Value) -> Value {
    ui.targeted(state).into_iter().next().unwrap_or(Value::Null)
}

fn text_of(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Bool(b) => Some(if *b { "on" } else { "off" }.to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn playlist_of(ui: &Ui, state: &Value) -> Value {
    if ui.target.borrow().is_empty() {
        state["playlist"].clone()
    } else {
        first(ui, state)["playlist"].clone()
    }
}

fn now_page(ui: &Rc<Ui>) {
    let body = page(ui, "now", "Now showing", "What is behind your desktop on each screen.");
    let cards = column(12);
    body.append(&cards);
    let shown = RefCell::new(String::new());
    let weak = Rc::downgrade(ui);
    ui.on_update(move |_, state| {
        let Some(ui) = weak.upgrade() else { return };
        let list = enabled_first(ui.targeted(state));
        let key: Vec<_> = list
            .iter()
            .map(|m| (m["id"].clone(), m["source"].clone(), m["paused"].clone(), m["auto_paused"].clone(), m["settings"]["enabled"].clone(), m["settings"]["plain_video"].clone()))
            .collect();
        let key = format!("{key:?}");
        if *shown.borrow() == key {
            return;
        }
        shown.replace(key);
        clear(&cards);
        for m in list {
            let id = m["id"].as_str().unwrap_or_default().to_string();
            let source = m["source"].as_str().unwrap_or_default().to_string();
            let status = if m["settings"]["enabled"] != true {
                "Off"
            } else if m["paused"] == true {
                "Paused"
            } else if m["auto_paused"] == true {
                "Covered by a window"
            } else {
                "Playing"
            };
            let card = row_box(16);
            card.add_css_class("card");
            card.append(&ui.preview(&source, 280, 158));
            let text = column(6);
            text.set_valign(gtk::Align::Center);
            text.append(&dim(&format!("{id} · {status}")));
            text.append(&styled(&if source.is_empty() { "No wallpaper chosen".to_string() } else { title(&source) }, "title"));
            let kind = if m["settings"]["plain_video"] == true { "Original video" } else { "ASCII art" };
            text.append(&dim(&format!("{kind} · {}×{}", m["width"], m["height"])));
            let buttons = row_box(6);
            for (name, to) in [("Change wallpaper", "library"), ("Customize", "style")] {
                let (ui, id) = (ui.clone(), id.clone());
                buttons.append(&button(name, move || {
                    ui.target.replace(id.clone());
                    ui.show();
                    ui.stack.set_visible_child_name(to);
                }));
            }
            for (name, command) in [("Previous", "prev"), ("Next", "next")] {
                let (ui, id) = (ui.clone(), id.clone());
                buttons.append(&button(name, move || {
                    ui.run(words(&[command, "--monitor", &id]), false, "Wallpaper changed");
                }));
            }
            text.append(&buttons);
            card.append(&text);
            cards.append(&card);
        }
    });
}

fn library_page(ui: &Rc<Ui>) {
    let body = page(ui, "library", "Library", "Click a wallpaper to use it.");
    let tools = row_box(8);
    let up = gtk::Button::from_icon_name("go-up-symbolic");
    up.set_tooltip_text(Some("Parent folder"));
    let path = gtk::Entry::new();
    path.set_hexpand(true);
    let reload = gtk::Button::from_icon_name("view-refresh-symbolic");
    reload.set_tooltip_text(Some("Reload"));
    let choose = gtk::Button::with_label("Choose folder…");
    tools.append(&up);
    tools.append(&path);
    tools.append(&reload);
    tools.append(&choose);
    body.append(&tools);
    let tools = row_box(8);
    let search = gtk::SearchEntry::new();
    search.set_hexpand(true);
    search.set_placeholder_text(Some("Search this folder"));
    let span = gtk::CheckButton::with_label("Stretch across screens");
    let starred = gtk::CheckButton::with_label("Favourites only");
    tools.append(&search);
    tools.append(&starred);
    tools.append(&span);
    body.append(&tools);
    let folders = flow(6);
    body.append(&folders);
    let grid = flow(5);
    grid.set_min_children_per_line(4);
    body.append(&grid);
    let none = dim("");
    body.append(&none);

    let shared = span.clone();
    ui.on_update(move |_, state| shared.set_active(state["layout"] == "span"));

    let draw: Rc<dyn Fn(&Rc<Ui>)> = {
        let (grid, search, span, none, starred) = (grid.clone(), search.clone(), span.clone(), none.clone(), starred.clone());
        Rc::new(move |ui: &Rc<Ui>| {
            grid.remove_all();
            let wanted = search.text().to_lowercase();
            // Favourites are shown from every folder, not only the open one.
            let from = if starred.is_active() { &ui.favourites } else { &ui.files };
            let files: Vec<String> = from.borrow().iter().filter(|f| title(f).to_lowercase().contains(&wanted)).cloned().collect();
            none.set_text(match (files.is_empty(), wanted.is_empty()) {
                (true, true) if starred.is_active() => "No favourites yet. Press ☆ under a wallpaper.",
                (false, _) => "",
                (true, false) => "Nothing matches your search.",
                (true, true) => "No videos, pictures or web pages here. Use “Choose folder…”.",
            });
            for file in files {
                let inside = column(4);
                inside.append(&ui.preview(&file, 200, 112));
                let name = label(&title(&file));
                name.set_wrap(false);
                name.set_ellipsize(pango::EllipsizeMode::End);
                name.set_max_width_chars(20);
                inside.append(&name);
                let kind = if backend::is_web(&file) {
                    "Web page".to_string()
                } else {
                    file.rsplit('.').next().unwrap_or_default().to_uppercase()
                };
                inside.append(&dim(&kind));
                let tile = gtk::Button::new();
                tile.add_css_class("tile");
                tile.add_css_class("flat");
                tile.set_child(Some(&inside));
                tile.set_tooltip_text(Some(basename(&file)));
                let (file_name, ui_kept) = (file.clone(), ui.clone());
                let (ui, span, file) = (ui.clone(), span.clone(), file.clone());
                tile.connect_clicked(move |_| {
                    // A web page cannot be stretched; each screen shows its own.
                    if span.is_active() && !backend::is_web(&file) {
                        ui.run(words(&["set", &file, "--span"]), false, "Wallpaper set across screens");
                    } else {
                        ui.run(words(&["set", &file]), true, "Wallpaper set");
                    }
                });
                let marked = ui_kept.favourites.borrow().contains(&file_name);
                let star = gtk::ToggleButton::with_label(if marked { "★" } else { "☆" });
                star.set_active(marked);
                star.set_tooltip_text(Some("Favourite"));
                star.add_css_class("star");
                star.set_halign(gtk::Align::End);
                star.set_valign(gtk::Align::Start);
                let weak = ui_kept.clone();
                star.connect_toggled(move |s| {
                    s.set_label(if s.is_active() { "★" } else { "☆" });
                    let mut list = weak.favourites.borrow().clone();
                    list.retain(|f| f != &file_name);
                    if s.is_active() {
                        list.push(file_name.clone());
                    }
                    if let Err(e) = std::fs::write(settings_file("favourites"), list.join("\n")) {
                        weak.say(&format!("Cannot save favourites: {e}"), true);
                    }
                    weak.favourites.replace(list);
                });
                let over = gtk::Overlay::new();
                over.set_child(Some(&tile));
                over.add_overlay(&star);
                grid.insert(&over, -1);
            }
        })
    };

    let (path_shown, draw_folder) = (path.clone(), draw.clone());
    let folders_shown = folders.clone();
    FOLDER.with(|f| {
        f.replace(Some(Box::new(move |ui: &Rc<Ui>, dir: &str, dirs: &[String]| {
            path_shown.set_text(dir);
            folders_shown.remove_all();
            for sub in dirs {
                let (ui, sub) = (ui.clone(), sub.clone());
                let name = basename(&sub).to_string();
                folders_shown.insert(&button(&format!("🗀 {name}"), move || ui.open_folder(sub.clone())), -1);
            }
            draw_folder(ui);
        })));
    });

    let (weak, again) = (ui.clone(), draw.clone());
    starred.connect_toggled(move |_| again(&weak));
    let weak = ui.clone();
    search.connect_search_changed(move |_| draw(&weak));
    let weak = ui.clone();
    up.connect_clicked(move |_| {
        let dir = PathBuf::from(weak.folder.borrow().clone());
        let parent = dir.parent().unwrap_or(&dir).to_string_lossy().into_owned();
        weak.open_folder(parent);
    });
    let weak = ui.clone();
    reload.connect_clicked(move |_| {
        let dir = weak.folder.borrow().clone();
        weak.open_folder(dir);
    });
    let weak = ui.clone();
    path.connect_activate(move |e| weak.open_folder(e.text().to_string()));
    let weak = ui.clone();
    choose.connect_clicked(move |_| {
        let dialog = gtk::FileDialog::builder().title("Choose a wallpaper folder").build();
        dialog.set_initial_folder(Some(&gio::File::for_path(&*weak.folder.borrow())));
        let ui = weak.clone();
        dialog.select_folder(Some(&weak.window), gio::Cancellable::NONE, move |picked| {
            if let Some(dir) = picked.ok().and_then(|f| f.path()) {
                ui.open_folder(dir.to_string_lossy().into_owned());
            }
        });
    });
}

fn style_page(ui: &Rc<Ui>) {
    let body = page(ui, "style", "Customize", "How the wallpaper is drawn on the chosen screens.");
    let modes = row_box(0);
    modes.add_css_class("linked");
    let video = gtk::ToggleButton::with_label("Original video");
    let ascii = gtk::ToggleButton::with_label("ASCII art");
    ascii.set_group(Some(&video));
    // Chosen when the screens differ, so that neither looks picked.
    let neither = gtk::ToggleButton::new();
    neither.set_group(Some(&video));
    modes.append(&video);
    modes.append(&ascii);
    body.append(&modes);
    let mixed = dim("The screens use different modes. Choose one to set them all, or pick a screen at the top.");
    body.append(&mixed);
    for (choice, mode) in [(&video, "video"), (&ascii, "ascii")] {
        let weak = ui.clone();
        choice.connect_toggled(move |b| {
            if b.is_active() && !weak.filling.get() {
                weak.run(words(&["style", "--render", mode]), true, "Applied");
            }
        });
    }
    let video_only = column(8);
    let ascii_only = column(8);
    body.append(&video_only);
    body.append(&ascii_only);
    let (only_video, only_ascii) = (video_only.clone(), ascii_only.clone());
    ui.on_update(move |ui, state| {
        let list = ui.targeted(state);
        // Screens that are off do not count towards what is shown as chosen.
        let mut lit: Vec<&Value> = list.iter().filter(|m| m["settings"]["enabled"] == true).collect();
        if lit.is_empty() {
            lit = list.iter().collect();
        }
        let plain = lit.iter().filter(|m| m["settings"]["plain_video"] == true).count();
        let differ = plain > 0 && plain < lit.len();
        mixed.set_visible(differ);
        match (differ, plain > 0) {
            (true, _) => neither.set_active(true),
            (false, true) => video.set_active(true),
            (false, false) => ascii.set_active(true),
        }
        let all_plain = list.iter().all(|m| m["settings"]["plain_video"] == true);
        only_video.set_visible(all_plain);
        only_ascii.set_visible(!all_plain);
    });

    let filter = |name: &'static str| {
        move |ui: &Ui, state: &Value| text_of(&first(ui, state)["settings"]["filters"][name])
    };
    let filter_slider = |card: &gtk::Box, name: &str, note: &str, key: &'static str, low: f64, high: f64| {
        let flag = format!("--{key}");
        let slider = ui.slider((low, high, 1.0), &["filter", &flag], move |ui, state| {
            first(ui, state)["settings"]["filters"][key].as_f64()
        });
        row(card, name, note, &slider);
    };

    let card = group(&video_only, "Look");
    let looks = [("none", "None"), ("bw", "Black & white"), ("sepia", "Sepia"), ("cinematic", "Cinematic"), ("vivid", "Vivid"), ("warm", "Warm"), ("cool", "Cool"), ("neon", "Neon edges")];
    row(&card, "Look", "", &ui.choice(&looks, &["filter", "--look"], true, filter("look")));
    let card = group(&video_only, "Colour");
    for (name, key) in [("Brightness", "brightness"), ("Contrast", "contrast"), ("Saturation", "saturation"), ("Gamma", "gamma"), ("Hue", "hue")] {
        filter_slider(&card, name, "", key, -100.0, 100.0);
    }
    let card = group(&video_only, "Effects");
    for (name, key) in [("Sharpen", "sharpen"), ("Blur", "blur"), ("Vignette", "vignette"), ("Film grain", "grain"), ("Pixelate", "pixelate")] {
        filter_slider(&card, name, "", key, 0.0, 100.0);
    }
    let card = group(&video_only, "Quality and speed");
    let scalers = [("fast", "Fast"), ("smooth", "Smooth"), ("sharp", "Sharp")];
    row(&card, "Upscaling", "Sharp doubles GPU power", &ui.choice(&scalers, &["filter", "--upscaler"], true, filter("upscaler")));
    let on_off = [("on", "On"), ("off", "Off")];
    row(&card, "Remove banding", "", &ui.choice(&on_off, &["filter", "--deband"], true, filter("deband")));
    filter_slider(&card, "Speed", "Percent", "speed", 25.0, 200.0);

    let setting = |key: &'static str| {
        move |ui: &Ui, state: &Value| text_of(&first(ui, state)["settings"][key])
    };
    let card = group(&ascii_only, "Style");
    let themes = [("none", "None"), ("rain", "Matrix rain"), ("wave", "Wave"), ("glitch", "Glitch"), ("shimmer", "Shimmer"), ("scan", "Scan bar")];
    row(&card, "Animated theme", "", &ui.choice(&themes, &["style", "--effect"], true, setting("effect")));
    let colours = [("truecolor", "From video"), ("matrix", "Matrix"), ("amber", "Amber"), ("duotone", "Duotone"), ("inverted", "Ink on paper")];
    row(&card, "Color", "", &ui.choice(&colours, &["style", "--color"], true, |ui, state| {
        let mode = text_of(&first(ui, state)["settings"]["color_mode"])?;
        Some(match mode.as_str() {
            "true_color" => "truecolor".to_string(),
            "matrix_green" => "matrix".to_string(),
            "amber_crt" => "amber".to_string(),
            _ => mode,
        })
    }));
    let ramps = [("standard", "Default"), ("dots", "Dots"), ("symbols", "Symbols !@#$"), ("letters", "Letters"), ("numbers", "Numbers"), ("detailed", "Detailed"), ("minimal", "Minimal"), ("blocks", "Blocks"), ("braille", "Braille"), ("katakana", "Katakana"), ("binary", "Binary")];
    row(&card, "Characters", "", &ui.choice(&ramps, &["style", "--ramp"], true, |ui, state| {
        text_of(&first(ui, state)["settings"]["ramp"]).map(|r| r.to_lowercase())
    }));
    let font = ui.entry("/usr/share/fonts/…/font.ttf", &["style", "--font"], true, "default", |ui, state| {
        text_of(&first(ui, state)["settings"]["font_path"]).unwrap_or_default()
    });
    row(&card, "Font file", "Empty for the system font", &font);
    let size = ui.slider((6.0, 24.0, 1.0), &["style", "--cell"], |ui, state| first(ui, state)["settings"]["cell_width_px"].as_f64());
    row(&card, "Character size", "", &size);
    let presets = ["Choose a preset…", "cyberpunk", "matrix", "amber-crt", "braille-hd", "blocks-retro", "blueprint", "ink-paper", "solar-ember"];
    let preset = gtk::DropDown::from_strings(&presets);
    preset.set_size_request(240, -1);
    let weak = ui.clone();
    preset.connect_selected_notify(move |d| {
        if d.selected() > 0 && d.selected() != gtk::INVALID_LIST_POSITION {
            weak.run(words(&["preset", presets[d.selected() as usize]]), true, "Applied");
            d.set_selected(0);
        }
    });
    row(&card, "Preset", "Sets several at once", &preset);
    let card = group(&ascii_only, "Fine tuning");
    for (name, flag, key, low, high) in [("Brightness", "--brightness", "brightness", 0.5, 2.0), ("Contrast", "--contrast", "contrast", 0.6, 2.0), ("Glow", "--bloom", "bloom_strength", 0.0, 1.2)] {
        let slider = ui.slider((low, high, 0.05), &["style", flag], move |ui, state| first(ui, state)["settings"][key].as_f64());
        row(&card, name, "", &slider);
    }
    row(&card, "Edge lines", "", &ui.choice(&on_off, &["style", "--edges"], true, setting("edge_aware")));
    row(&card, "Scanlines", "", &ui.choice(&on_off, &["style", "--scanlines"], true, setting("scanlines")));
    let palettes = [("0", "Cyber cyan"), ("1", "Solar ember"), ("2", "Synth violet"), ("3", "Emerald"), ("4", "Blueprint"), ("5", "Sakura gold")];
    row(&card, "Duotone palette", "", &ui.choice(&palettes, &["style", "--palette"], true, setting("palette_index")));

    let card = group(&body, "Motion");
    let still = ui.switch(&["style", "--still"], true, |ui, state| first(ui, state)["settings"]["still"] == true);
    row(&card, "Still picture", "One frame of the video. Nothing is decoded", &still);

    let card = group(&body, "Layout");
    let fits = [("fill", "Fill"), ("fit", "Fit"), ("stretch", "Stretch")];
    row(&card, "Fit to screen", "", &ui.choice(&fits, &["style", "--fit"], true, setting("fit_mode")));

    let weak = ui.clone();
    let reset = button("Reset to defaults", move || {
        let plain = weak.state.borrow().as_ref().is_some_and(|s| {
            weak.targeted(s).iter().all(|m| m["settings"]["plain_video"] == true)
        });
        if plain {
            weak.run(words(&["filter", "reset"]), true, "Filters reset");
        } else {
            weak.run(words(&["style", "--ramp", "standard", "--color", "truecolor", "--cell", "10", "--brightness", "1.1", "--contrast", "1.2", "--bloom", "0.25", "--edges", "on", "--scanlines", "off", "--effect", "none"]), true, "Look reset");
        }
    });
    reset.set_halign(gtk::Align::Start);
    body.append(&reset);
}

fn playlist_page(ui: &Rc<Ui>) {
    let body = page(ui, "playlist", "Playlist", "Change wallpapers on a timer.");
    let card = group(&body, "Rotation");
    let folder = label("");
    row(&card, "Folder", "Chosen in the Library", &folder);
    let weak = ui.clone();
    let folder_shown = folder.clone();
    ui.stack.connect_visible_child_name_notify(move |_| folder_shown.set_text(&weak.folder.borrow()));
    let times = [("0", "Never (only Next and Previous)"), ("60", "1 minute"), ("300", "5 minutes"), ("600", "10 minutes"), ("900", "15 minutes"), ("1800", "30 minutes"), ("3600", "1 hour"), ("86400", "1 day")];
    let every = ui.choice(&times, &["playlist", "--interval"], true, |ui, state| text_of(&playlist_of(ui, state)["interval_secs"]));
    row(&card, "Change every", "", &every);
    let shuffle = ui.switch(&["playlist", "--shuffle"], true, |ui, state| playlist_of(ui, state)["shuffle"] == true);
    row(&card, "Shuffle", "", &shuffle);
    let buttons = row_box(6);
    let (weak, every_now, shuffle_now) = (ui.clone(), every.clone(), shuffle.clone());
    let start = button("Start playlist", move || {
        let folder = weak.folder.borrow().clone();
        let seconds = times.get(every_now.selected() as usize).map_or("600", |t| t.0);
        let shuffled = if shuffle_now.is_active() { "on" } else { "off" };
        weak.run(words(&["playlist", "--clear-folders", "--folder", &folder, "--enable", "on", "--interval", seconds, "--shuffle", shuffled]), true, "Playlist started");
    });
    start.add_css_class("suggested-action");
    buttons.append(&start);
    for (name, args) in [("Stop", &["playlist", "--enable", "off"][..]), ("Previous", &["prev"][..]), ("Next", &["next"][..])] {
        let weak = ui.clone();
        buttons.append(&button(name, move || weak.run(words(args), true, "Applied")));
    }
    row(&card, "", "", &buttons);
    let watched = flow(3);
    watched.set_homogeneous(false);
    row(&card, "Watched folders", "", &watched);
    let shown = RefCell::new(None::<Vec<String>>);
    let weak = Rc::downgrade(ui);
    ui.on_update(move |_, state| {
        let Some(ui) = weak.upgrade() else { return };
        let folders: Vec<String> = playlist_of(&ui, state)["folders"].as_array().into_iter().flatten().filter_map(text_of).collect();
        if shown.borrow().as_ref() == Some(&folders) {
            return;
        }
        watched.remove_all();
        if folders.is_empty() {
            watched.insert(&dim("None"), -1);
        }
        for folder in &folders {
            let (ui, path) = (ui.clone(), folder.clone());
            let chip = button(&format!("{} ×", basename(folder)), move || {
                ui.run(words(&["playlist", "--remove-folder", &path]), true, "Folder removed");
            });
            chip.set_tooltip_text(Some(&format!("Stop watching {folder}")));
            watched.insert(&chip, -1);
        }
        shown.replace(Some(folders));
    });

    let card = group(&body, "Day and night");
    card.append(&note("Different wallpapers by the time of day, while the playlist is running."));
    let daynight = ui.switch(&["playlist", "--day-night"], true, |ui, state| playlist_of(ui, state)["day_night_enabled"] == true);
    row(&card, "Use day and night", "", &daynight);
    for (name, flag, key) in [("Day", "--day", "day_items"), ("Night", "--night", "night_items")] {
        let entry = ui.entry("~/Pictures", &["playlist", flag], true, "none", move |ui, state| {
            text_of(&playlist_of(ui, state)[key][0]).unwrap_or_default()
        });
        row(&card, name, "Folder or file", &entry);
    }
    let hours: Vec<String> = (0..24).map(|h| h.to_string()).collect();
    let hours: Vec<(&str, &str)> = hours.iter().map(|h| (h.as_str(), h.as_str())).collect();
    for (name, flag, key) in [("Day starts at", "--day-start", "day_start_hour"), ("Night starts at", "--night-start", "night_start_hour")] {
        let drop = ui.choice(&hours, &["playlist", flag], true, move |ui, state| text_of(&playlist_of(ui, state)[key]));
        row(&card, name, "Hour", &drop);
    }

    let card = group(&body, "Transition");
    card.append(&note("Plays between wallpapers in ASCII art."));
    let effects = [("matrix", "Matrix rain"), ("crossfade", "Crossfade"), ("glitch", "Glitch"), ("wipe", "Wipe"), ("iris", "Iris"), ("dissolve", "Dissolve"), ("blinds", "Blinds"), ("none", "None")];
    let effect = ui.choice(&effects, &["playlist", "--transition"], false, |_, state| text_of(&state["playlist_transition"]));
    row(&card, "Effect", "", &effect);
    let lengths = ["0.2", "0.5", "1", "1.5", "2", "3", "5", "8"].map(|s| (s, s));
    let length = ui.choice(&lengths, &["playlist", "--duration"], false, |_, state| {
        // Shortest form, so that 1.5 and 1 match the list.
        state["transition_secs"].as_f64().map(|s| format!("{}", (s * 10.0).round() / 10.0))
    });
    row(&card, "Transition length", "Seconds", &length);
}

fn resources_page(ui: &Rc<Ui>) {
    let body = page(ui, "resources", "Resources", "Live use by MotifWall, refreshed every 2 seconds.");
    let card_line = dim("");
    let totals = flow(7);
    totals.set_min_children_per_line(2);
    let screens = column(8);
    let table = gtk::Grid::new();
    table.set_column_spacing(18);
    table.set_row_spacing(8);
    body.append(&card_line);
    body.append(&totals);
    body.append(&screens);
    let across = column(0);
    across.add_css_class("card");
    across.add_css_class("stat");
    across.append(&table);
    body.append(&across);
    body.append(&dim("CPU is percent of one processor core. GPU columns need an NVIDIA card. Power, temperature and the whole-card figures include other apps. Screens drawn by motifd share one process, so their use is shown in the table."));

    let before: Rc<RefCell<Option<Value>>> = Rc::default();
    let busy = Rc::new(Cell::new(false));
    let read: Rc<dyn Fn()> = {
        let ui = ui.clone();
        Rc::new(move || {
            if busy.get() || ui.stack.visible_child_name().as_deref() != Some("resources") || ui.window.is_suspended() {
                return;
            }
            busy.set(true);
            let (before, busy, card_line, totals, screens, table) = (before.clone(), busy.clone(), card_line.clone(), totals.clone(), screens.clone(), table.clone());
            glib::spawn_future_local(async move {
                let read = gio::spawn_blocking(backend::resources).await;
                busy.set(false);
                totals.remove_all();
                clear(&screens);
                while let Some(child) = table.first_child() {
                    table.remove(&child);
                }
                let r = match read {
                    Ok(Ok(r)) => r,
                    Ok(Err(e)) => return card_line.set_text(&e),
                    Err(_) => return,
                };
                show_resources(&r, before.borrow().as_ref(), &card_line, &totals, &screens, &table);
                before.replace(Some(r));
            });
        })
    };
    let again = read.clone();
    glib::timeout_add_local(Duration::from_secs(2), move || {
        again();
        glib::ControlFlow::Continue
    });
    ui.stack.connect_visible_child_name_notify(move |_| read());
}

fn show_resources(r: &Value, before: Option<&Value>, card_line: &gtk::Label, totals: &gtk::FlowBox, screens: &gtk::Box, table: &gtk::Grid) {
    let processes = r["processes"].as_array().cloned().unwrap_or_default();
    let number = |v: &Value| v.as_f64().unwrap_or(0.0);
    // Linux counts CPU time in hundredths of a second.
    let cpu = |p: &Value| -> Option<f64> {
        let before = before?;
        let old = before["processes"].as_array()?.iter().find(|x| x["pid"] == p["pid"])?;
        Some(((number(&p["ticks"]) - number(&old["ticks"])) / (number(&r["time"]) - number(&before["time"]))).max(0.0))
    };
    let percent = |v: Option<f64>| v.map_or("…".to_string(), |v| format!("{v:.*}%", usize::from(v < 10.0)));
    let megabytes = |v: f64| format!("{:.0} MB", v / 1048576.0);
    let sum = |key: &str| processes.iter().map(|p| number(&p[key])).sum::<f64>();
    let card = &r["card"];
    let has = !card.is_null();
    let gpu = |text: String| if has { text } else { "–".to_string() };
    card_line.set_text(&if has {
        format!("{} · {:.0} °C · {:.1} W · {} / {} MB", card["name"].as_str().unwrap_or_default(), number(&card["celsius"]), number(&card["watts"]), number(&card["used"]), number(&card["total"]))
    } else {
        "No NVIDIA card readings".to_string()
    });
    let monitors = r["monitors"].as_array().cloned().unwrap_or_default();
    let playing: Vec<f64> = monitors.iter().map(|m| number(&m["fps"])).filter(|f| *f > 0.0).collect();
    let total_cpu = before.map(|_| processes.iter().filter_map(cpu).sum());
    for (name, value, note) in [
        ("CPU", percent(total_cpu), "of one core".to_string()),
        ("RAM", megabytes(sum("ram")), "all processes".to_string()),
        ("Video memory", gpu(format!("{:.0} MB", sum("vram"))), gpu(format!("of {} MB", number(&card["total"])))),
        ("GPU", gpu(percent(Some(sum("gpu")))), gpu(format!("whole card {}%", number(&card["gpu"])))),
        ("Decoding", gpu(percent(Some(sum("decoder")))), gpu(format!("whole card {}%", number(&card["decoder"])))),
        ("Encoding", gpu(percent(Some(sum("encoder")))), gpu(format!("whole card {}%", number(&card["encoder"])))),
        ("Frames per second", format!("{:.0}", playing.iter().fold(0.0, |all, fps| all + fps)), format!("{} screen(s) playing", playing.len())),
    ] {
        let tile = column(2);
        tile.add_css_class("card");
        tile.add_css_class("stat");
        tile.append(&dim(name));
        tile.append(&styled(&value, "big"));
        tile.append(&dim(&note));
        totals.insert(&tile, -1);
    }
    for m in &monitors {
        let by = match m["drawn_by"].as_str().unwrap_or_default() {
            "mpv" => "Original video",
            "motifd" => "Drawn by the engine",
            "webkit" => "Web page",
            _ => "Off",
        };
        let paused = if m["paused"] == true && by != "Off" { ", paused" } else { "" };
        let mut text = format!("{} · {by}{paused}", m["id"].as_str().unwrap_or_default());
        if by != "Off" {
            text += &format!(" · {:.0} fps · {} {}×{}", number(&m["fps"]), m["codec"].as_str().unwrap_or_default(), m["width"], m["height"]);
            if m["drawn_by"] == "mpv" {
                let decoder = m["decoder"].as_str().unwrap_or_default();
                let decoder = if decoder.is_empty() || decoder == "no" { "CPU".to_string() } else { format!("GPU ({decoder})") };
                text += &format!(" · decoder {decoder} · {} dropped", m["dropped"]);
            }
        }
        screens.append(&label(&text));
    }
    for (column, name) in ["Process", "CPU", "RAM", "Video mem.", "GPU", "Decoding", "Encoding"].iter().enumerate() {
        table.attach(&dim(name), column as i32, 0, 1, 1);
    }
    for (line, p) in processes.iter().enumerate() {
        let what = if p["pid"] == r["engine"] {
            "Engine (motifd)".to_string()
        } else if p["pid"] == r["window"] {
            "This window".to_string()
        } else if p["name"] == "mpv" {
            let screen = monitors.iter().find(|m| m["pid"] == p["pid"]).and_then(|m| m["id"].as_str());
            format!("Video player, {}", screen.unwrap_or("starting"))
        } else {
            p["name"].as_str().unwrap_or_default().to_string()
        };
        let cells = [what, percent(cpu(p)), megabytes(number(&p["ram"])), gpu(format!("{:.0} MB", number(&p["vram"]))), gpu(percent(Some(number(&p["gpu"])))), gpu(percent(Some(number(&p["decoder"])))), gpu(percent(Some(number(&p["encoder"]))))];
        for (column, cell) in cells.iter().enumerate() {
            table.set_column_homogeneous(true);
            table.attach(&label(cell), column as i32, line as i32 + 1, 1, 1);
        }
    }
}

fn settings_page(ui: &Rc<Ui>) {
    let body = page(ui, "settings", "Settings", "Apply to all screens and are saved automatically.");
    let card = group(&body, "Resource use");
    card.append(&note("Who decodes the video and what is kept. The GPU always draws the picture."));
    let modes = [
        ("balanced", "Balanced (recommended)", "CPU decodes an ASCII clip once and saves it on disk. Original video decodes on the GPU."),
        ("gpu-disk", "GPU + disk", "Like Balanced, but the GPU does the one-time decode. That first pass uses a little less CPU and more memory."),
        ("gpu", "GPU only", "GPU decodes without stopping. Nothing is kept, so it uses more memory and power than Balanced."),
        ("memory", "CPU + RAM", "CPU decodes, video kept in RAM. Video decoder of the GPU stays free."),
        ("gpu-ram", "GPU + RAM", "GPU decodes, video kept in RAM to spare the disk."),
        ("all", "CPU + GPU + RAM", "GPU decodes, frames pass through RAM to the CPU. Uses the most."),
    ];
    let mut group_of: Option<gtk::CheckButton> = None;
    for (value, name, about) in modes {
        let choice = gtk::CheckButton::new();
        let text = column(0);
        text.append(&label(name));
        text.append(&dim(about));
        text.set_margin_start(8);
        choice.set_child(Some(&text));
        choice.set_group(group_of.as_ref());
        group_of.get_or_insert_with(|| choice.clone());
        let weak = ui.clone();
        choice.connect_toggled(move |c| {
            if c.is_active() && !weak.filling.get() {
                weak.run(words(&["performance", value]), false, "Saved");
            }
        });
        let shown = choice.clone();
        ui.on_update(move |_, state| {
            if state["performance"] == value {
                shown.set_active(true);
            }
        });
        choice.add_css_class("row-box");
        card.append(&choice);
    }
    let card = group(&body, "Graphics card");
    let (integrated, dedicated) = ascii_core::drivers::cards();
    let found = |name: Option<&str>| name.map_or("not found on this computer".to_string(), |n| format!("{n} graphics"));
    card.append(&note(if integrated.is_some() && dedicated.is_some() {
        "Which card draws the wallpaper."
    } else {
        "Only one card is visible to the system, so there is nothing to choose. An integrated card may be switched off in the BIOS."
    }));
    let cards = [
        ("auto", "Automatic (recommended)".to_string(), "Integrated graphics if there is any".to_string(), true),
        ("integrated", "Integrated".to_string(), found(integrated), integrated.is_some()),
        ("dedicated", "Dedicated".to_string(), found(dedicated), dedicated.is_some()),
    ];
    let mut group_of: Option<gtk::CheckButton> = None;
    for (value, name, about, there) in cards {
        let choice = gtk::CheckButton::new();
        let text = column(0);
        text.set_margin_start(8);
        text.append(&label(&name));
        text.append(&dim(&about));
        choice.set_child(Some(&text));
        choice.set_group(group_of.as_ref());
        group_of.get_or_insert_with(|| choice.clone());
        choice.set_sensitive(there);
        choice.add_css_class("row-box");
        let weak = ui.clone();
        choice.connect_toggled(move |c| {
            if c.is_active() && !weak.filling.get() {
                weak.run(words(&["gpu", value]), false, "Saved");
            }
        });
        let shown = choice.clone();
        ui.on_update(move |_, state| {
            if state["gpu"] == value {
                shown.set_active(true);
            }
        });
        card.append(&choice);
    }

    let card = group(&body, "Performance");
    let fps = ui.slider((10.0, 60.0, 1.0), &["style", "--fps"], |ui, state| first(ui, state)["settings"]["fps_cap"].as_f64());
    row(&card, "Frame rate", "15 saves a lot of power", &fps);

    let card = group(&body, "Pause behind windows");
    card.append(&note("Saves power while you cannot see the wallpaper."));
    let rules = [("per-monitor", "Pause that screen"), ("pause-all", "Pause all (fullscreen only)"), ("disabled", "Keep playing")];
    let rule = ui.choice(&rules, &["smart-pause", "--rule"], false, |_, state| {
        let rule = text_of(&state["smart_pause_rule"])?;
        Some(if rule.starts_with("pause-all") { "pause-all".to_string() } else { rule })
    });
    row(&card, "When a window covers a screen", "", &rule);
    let battery = [("keep", "Keep playing"), ("low-fps:15", "Slow to 15 frames a second"), ("pause", "Pause")];
    let battery = ui.choice(&battery, &["smart-pause", "--battery"], false, |_, state| {
        let policy = text_of(&state["battery_policy"])?;
        Some(match policy.as_str() {
            "keep-running" => "keep".to_string(),
            "pause-on-battery" => "pause".to_string(),
            _ => policy,
        })
    });
    row(&card, "On battery", "", &battery);
    let maximized = ui.switch(&["smart-pause", "--maximized"], false, |_, state| state["pause_on_maximized"] == true);
    row(&card, "Maximized or covering windows count", "", &maximized);
    let broken = dim("Pausing is not working: the MotifWall GNOME extension is not running. Log out and back in. If this stays, run: gnome-extensions enable motifwall@local");
    card.append(&broken);

    let card = group(&body, "Backups");
    card.append(&note("The last five copies are kept, in ~/.config/motifwall/backups. Changes within five minutes share one copy."));
    let automatic = ui.switch(&["backup"], false, |_, state| state["backups"] == true);
    row(&card, "Save backups automatically", "Only when settings change", &automatic);
    let copies = gtk::DropDown::from_strings(&[]);
    copies.set_size_request(240, -1);
    let names: Rc<RefCell<Vec<String>>> = Rc::default();
    let list: Rc<dyn Fn()> = {
        let (copies, names) = (copies.clone(), names.clone());
        Rc::new(move || {
            let found = backend::backups();
            let times: Vec<String> = found
                .iter()
                .map(|(_, taken)| {
                    glib::DateTime::from_unix_local(*taken as i64)
                        .and_then(|t| t.format("%e %b, %H:%M:%S"))
                        .map_or_else(|_| taken.to_string(), |s| s.to_string())
                })
                .collect();
            let times: Vec<&str> = times.iter().map(String::as_str).collect();
            copies.set_model(Some(&gtk::StringList::new(&times)));
            names.replace(found.into_iter().map(|b| b.0).collect());
        })
    };
    let line = row_box(8);
    line.append(&copies);
    let (weak, chosen, known, again) = (ui.clone(), copies.clone(), names.clone(), list.clone());
    line.append(&button("Restore", move || {
        if let Some(name) = known.borrow().get(chosen.selected() as usize) {
            weak.run(words(&["backup", "restore", name]), false, "Settings restored");
            let again = again.clone();
            glib::timeout_add_local_once(Duration::from_secs(1), move || again());
        }
    }));
    let (weak, again) = (ui.clone(), list.clone());
    line.append(&button("Back up now", move || {
        weak.run(words(&["backup", "now"]), false, "Backed up");
        let again = again.clone();
        glib::timeout_add_local_once(Duration::from_secs(1), move || again());
    }));
    row(&card, "Earlier settings", "", &line);
    ui.stack.connect_visible_child_name_notify(move |stack| {
        if stack.visible_child_name().as_deref() == Some("settings") {
            list();
        }
    });

    let card = group(&body, "Maintenance");
    let size = dim("");
    let measure: Rc<dyn Fn(bool)> = {
        let (ui, size) = (ui.clone(), size.clone());
        Rc::new(move |clear: bool| {
            let (ui, size) = (ui.clone(), size.clone());
            glib::spawn_future_local(async move {
                if let Ok(bytes) = gio::spawn_blocking(move || backend::cache(clear)).await {
                    size.set_text(&format!("{:.1} MB of thumbnails and saved frames", bytes as f64 / 1048576.0));
                    if clear {
                        ui.previews.borrow_mut().clear();
                        ui.say("Cache cleared", false);
                    }
                }
            });
        })
    };
    let line = row_box(12);
    let clear_cache = measure.clone();
    line.append(&button("Clear cache", move || clear_cache(true)));
    line.append(&size);
    row(&card, "Cache", "", &line);
    let weak = ui.clone();
    let demo = button("Show demo pattern", move || weak.run(words(&["set", "demo"]), true, "Applied"));
    demo.set_halign(gtk::Align::Start);
    row(&card, "Test pattern", "", &demo);
    ui.stack.connect_visible_child_name_notify(move |stack| {
        if stack.visible_child_name().as_deref() == Some("settings") {
            measure(false);
            broken.set_visible(!backend::detector_ok());
        }
    });
}

fn build(app: &gtk::Application) {
    if let Some(window) = app.active_window() {
        return window.present();
    }
    let css = gtk::CssProvider::new();
    css.load_from_string(CSS);
    if let Some(display) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(&display, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }
    let window = gtk::ApplicationWindow::builder()
        .application(app)
        .title("MotifWall")
        .icon_name("motifwall")
        .default_width(1100)
        .default_height(760)
        .build();
    let ui = Rc::new(Ui {
        window: window.clone(),
        state: RefCell::default(),
        target: RefCell::default(),
        filling: Cell::new(false),
        updates: RefCell::default(),
        stack: gtk::Stack::new(),
        screens: row_box(10),
        screens_shown: RefCell::default(),
        offline: label("The wallpaper engine is not running. Start motifd, or open MotifWall from your app menu. This window reconnects by itself."),
        message: gtk::Label::new(None),
        message_timer: RefCell::default(),
        folder: RefCell::default(),
        files: RefCell::default(),
        wanted: RefCell::default(),
        making: Cell::new(0),
        previews: RefCell::default(),
        favourites: RefCell::new(
            std::fs::read_to_string(settings_file("favourites")).unwrap_or_default().lines().map(String::from).collect(),
        ),
    });
    now_page(&ui);
    library_page(&ui);
    style_page(&ui);
    playlist_page(&ui);
    resources_page(&ui);
    settings_page(&ui);

    let side = column(4);
    side.add_css_class("sidebar");
    side.set_size_request(200, -1);
    side.set_hexpand(false);
    let brand = row_box(8);
    brand.add_css_class("brand");
    let icon = gtk::Image::from_icon_name("motifwall");
    icon.set_pixel_size(32);
    brand.append(&icon);
    brand.append(&gtk::Label::new(Some("MotifWall")));
    side.append(&brand);
    let mut first_page: Option<gtk::ToggleButton> = None;
    for (name, title, icon) in PAGES {
        let entry = gtk::ToggleButton::new();
        entry.add_css_class("flat");
        let inside = row_box(10);
        inside.append(&gtk::Image::from_icon_name(icon));
        inside.append(&gtk::Label::new(Some(title)));
        entry.set_child(Some(&inside));
        entry.set_group(first_page.as_ref());
        entry.set_active(first_page.is_none());
        first_page.get_or_insert_with(|| entry.clone());
        let stack = ui.stack.clone();
        entry.connect_toggled(move |b| {
            if b.is_active() {
                stack.set_visible_child_name(name);
            }
        });
        // Buttons elsewhere change the page too.
        let shown = entry.clone();
        ui.stack.connect_visible_child_name_notify(move |stack| {
            if stack.visible_child_name().as_deref() == Some(name) {
                shown.set_active(true);
            }
        });
        side.append(&entry);
    }
    let weak = ui.clone();
    let pause = button("Pause / Resume", move || {
        let paused = weak.state.borrow().as_ref().is_some_and(|s| weak.targeted(s).iter().all(|m| m["paused"] == true));
        let (word, done) = if paused { ("resume", "Resumed") } else { ("pause", "Paused") };
        weak.run(words(&[word]), true, done);
    });
    pause.set_vexpand(true);
    pause.set_valign(gtk::Align::End);
    side.append(&pause);
    let light = gtk::ToggleButton::with_label("Light");
    let dark = gtk::ToggleButton::with_label("Dark");
    dark.set_group(Some(&light));
    light.set_active(true);
    if let Some(settings) = gtk::Settings::default() {
        let saved = std::fs::read_to_string(settings_file("gui-theme")).ok();
        let system_dark = gio::SettingsSchemaSource::default()
            .and_then(|s| s.lookup("org.gnome.desktop.interface", true))
            .is_some_and(|_| gio::Settings::new("org.gnome.desktop.interface").string("color-scheme") == "prefer-dark");
        let themed_dark = settings.gtk_theme_name().is_some_and(|n| n.to_lowercase().ends_with("dark"));
        let is_dark = saved.map_or(system_dark || themed_dark, |s| s == "dark");
        // A theme such as Yaru-dark stays dark whatever is preferred, so the
        // plain one is used and the preference alone decides.
        if let Some(name) = settings.gtk_theme_name() {
            if let Some(plain) = name.strip_suffix("-dark") {
                settings.set_gtk_theme_name(Some(plain));
            }
        }
        settings.set_gtk_application_prefer_dark_theme(is_dark);
        dark.set_active(is_dark);
        dark.connect_toggled(move |d| {
            settings.set_gtk_application_prefer_dark_theme(d.is_active());
            let _ = std::fs::write(settings_file("gui-theme"), if d.is_active() { "dark" } else { "light" });
        });
    }
    let themes = row_box(0);
    themes.add_css_class("linked");
    for choice in [&light, &dark] {
        choice.set_hexpand(true);
        themes.append(choice);
    }
    side.append(&themes);

    let main = column(0);
    main.set_hexpand(true);
    ui.offline.set_visible(false);
    ui.offline.set_margin_start(24);
    ui.offline.set_margin_end(24);
    ui.offline.set_margin_top(12);
    ui.screens.add_css_class("screens");
    let top = clamp(&ui.screens, WIDE);
    top.add_css_class("screens-bar");
    ui.stack.set_vexpand(true);
    main.append(&ui.offline);
    main.append(&top);
    main.append(&ui.stack);
    let over = gtk::Overlay::new();
    over.set_child(Some(&main));
    ui.message.add_css_class("message");
    ui.message.set_wrap(true);
    ui.message.set_halign(gtk::Align::Center);
    ui.message.set_valign(gtk::Align::End);
    ui.message.set_visible(false);
    over.add_overlay(&ui.message);
    let all = row_box(0);
    all.append(&side);
    all.append(&over);
    window.set_child(Some(&all));
    // `--page NAME` opens on that page.
    let mut args = std::env::args().skip_while(|a| a != "--page").skip(1);
    if let Some(name) = args.next() {
        ui.stack.set_visible_child_name(&name);
    }
    window.present();

    ui.refresh();
    let weak = ui.clone();
    glib::timeout_add_local(Duration::from_secs(3), move || {
        // Nothing to update while the window is out of sight.
        if !weak.window.is_suspended() {
            weak.refresh();
        }
        glib::ControlFlow::Continue
    });
    let remembered = std::fs::read_to_string(settings_file("gui-folder")).ok();
    ui.open_folder(remembered.unwrap_or_else(|| "~/Pictures/Videos".to_string()));
}

fn main() -> glib::ExitCode {
    // The GPU renderers load the whole graphics driver, which costs far more
    // memory than this window is worth. Set before any thread exists.
    if std::env::var_os("GSK_RENDERER").is_none() {
        std::env::set_var("GSK_RENDERER", "cairo");
    }
    let app = gtk::Application::builder().application_id(APP_ID).build();
    app.connect_activate(build);
    // Our own options are read in `build`, so GTK is given none.
    app.run_with_args::<&str>(&[])
}
