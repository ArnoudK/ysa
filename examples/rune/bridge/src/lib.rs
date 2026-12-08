//! The C ABI bridge between a ysa program and Rune.
//!
//! The ysa program owns its state. It hands the bridge two callbacks and an
//! opaque pointer to that state: `view` describes the window through the
//! `ysa_rune_*` builder calls, and `event` receives each action a control fires
//! (a press, a toggle, a pick, an edited or submitted field). Rune owns layout,
//! text, rendering, and input.
//!
//! A window runs with [`ysa_rune_run_window`]. A headless session
//! ([`ysa_rune_session_open`]) takes scripted clicks and keys and reads its frame
//! back as RGBA pixels; the ysa app renders and checks its snapshots that way.
//!
//! Every pointer the ysa side passes is borrowed for that call only, except the
//! `app` pointer and the two callbacks, which Rune keeps until the window closes
//! or the session is closed. A builder (`Ui`) is valid only inside the `view`
//! callback it was passed to. Misuse (a null pointer, text that is not UTF-8, an
//! unbalanced `end`) is a bug in the ysa program, and the bridge panics with a
//! message naming it; a panic cannot unwind out of an `extern "C"` function, so
//! the process aborts after printing it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;

use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};
use rune::tok::type_;
use rune::{AppSpec, Cx, El, Env, Key, KeyEvent, Mods, Runtime, TextEdit, Tx, col, el, row, text};
use rune_kit::{Badge, BadgeVariant, Button, ButtonVariant, Checkbox, Kit, Progress, SegmentedControl, Switch, TextInput};

/// Builds the window: called whenever Rune needs the element tree again.
type ViewFn = extern "C" fn(ui: *mut Ui<'_>, app: *mut c_void);
/// Receives an action a control fired. `item` is the control's item (a row
/// index, or the picked segment) and `text` a text field's current value.
type EventFn = extern "C" fn(app: *mut c_void, action: u32, item: u32, text: *const u8, text_len: u64);

/// Rune's state for a ysa window: the callbacks, the ysa state they share, and
/// each text field's edit state by key.
struct Host {
    view: ViewFn,
    event: EventFn,
    app: *mut c_void,
    edits: RefCell<HashMap<String, TextEdit>>,
}

impl Host {
    fn new(view: ViewFn, event: EventFn, app: *mut c_void) -> Host {
        assert!(!app.is_null(), "the ysa app pointer is null");
        Host { view, event, app, edits: RefCell::new(HashMap::new()) }
    }

    fn emit(&self, action: u32, item: u32, text: &str) {
        (self.event)(self.app, action, item, text.as_ptr(), text.len() as u64);
    }

    fn edit(&mut self, key: &str) -> &mut TextEdit {
        self.edits.get_mut().entry(key.to_owned()).or_default()
    }
}

fn view(host: &Host, _: &mut Cx<Host>) -> El {
    let mut ui = Ui { host, kit: Kit::neutral(false), open: Vec::new(), root: None };
    (host.view)(&mut ui, host.app);
    ui.finish()
}

/// The element tree one `view` call is building.
pub struct Ui<'h> {
    host: &'h Host,
    kit: Kit,
    /// Containers and segmented controls still waiting for their `end`.
    open: Vec<Open>,
    root: Option<El>,
}

enum Open {
    Container(El),
    Segmented { key: String, labels: Vec<String>, selected: usize, action: u32 },
}

impl Ui<'_> {
    /// Adds a finished element to the innermost open container, or makes it the root.
    fn add(&mut self, child: El) {
        match self.open.last_mut() {
            Some(Open::Container(parent)) => replace(parent, |parent| parent.child(child)),
            Some(Open::Segmented { .. }) => {
                panic!("a segmented control holds only `segment` calls; `end` it before adding other elements")
            }
            None => match self.root {
                None => self.root = Some(child),
                Some(_) => panic!("the view built two root elements; wrap them in one column or row"),
            },
        }
    }

    /// Restyles the innermost open container.
    fn style(&mut self, call: &str, change: impl FnOnce(El, &Kit) -> El) {
        match self.open.last_mut() {
            Some(Open::Container(open)) => replace(open, |open| change(open, &self.kit)),
            _ => panic!("`{call}` styles the innermost open column or row, but none is open"),
        }
    }

    fn close(&mut self) {
        let done = match self.open.pop() {
            Some(Open::Container(done)) => done,
            Some(Open::Segmented { key, labels, selected, action }) => {
                assert!(!labels.is_empty(), "segmented control `{key}` has no segments");
                assert!(
                    selected < labels.len(),
                    "segmented control `{key}` selects segment {selected}, but it has {} segments",
                    labels.len()
                );
                SegmentedControl::new(&labels, Some(selected))
                    .on_pick(move |host: &mut Host, index: usize, _: &mut Tx| emit_index(host, action, index))
                    .build(&self.kit)
                    .key(key)
            }
            None => panic!("`end` has no open column, row, or segmented control to close"),
        };
        self.add(done);
    }

    fn finish(self) -> El {
        assert!(
            self.open.is_empty(),
            "the view left {} element(s) open; close each column, row, and segmented control with `end`",
            self.open.len()
        );
        match self.root {
            Some(root) => root,
            None => panic!("the view built no elements"),
        }
    }
}

fn emit_index(host: &Host, action: u32, index: usize) {
    let item = u32::try_from(index).expect("a segment index fits in u32");
    host.emit(action, item, "");
}

/// Applies a by-value builder method to an element held in place.
fn replace(slot: &mut El, change: impl FnOnce(El) -> El) {
    let current = std::mem::replace(slot, el());
    *slot = change(current);
}

/// # Safety
/// `ui` is the builder the bridge passed to the running `view` callback.
unsafe fn builder<'u, 'h>(ui: *mut Ui<'h>) -> &'u mut Ui<'h> {
    // SAFETY: the caller passes the builder of the running view callback, which
    // outlives this call and is not otherwise borrowed while ysa code runs.
    unsafe { ui.as_mut() }.expect("the ysa program passed a null Ui")
}

/// # Safety
/// `ptr` points at `len` readable bytes for the duration of the call.
unsafe fn borrowed_str<'a>(ptr: *const u8, len: u64, what: &str) -> &'a str {
    if len == 0 {
        return "";
    }
    assert!(!ptr.is_null(), "the ysa program passed a null {what} with length {len}");
    let len = usize::try_from(len).expect("a string length fits in usize");
    // SAFETY: the caller guarantees `len` readable bytes at `ptr` for this call.
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    match std::str::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => panic!("the {what} the ysa program passed is not UTF-8: {error}"),
    }
}

fn keyed(element: El, key: &str) -> El {
    match key {
        "" => element,
        key => element.key(key.to_owned()),
    }
}

// --- Containers ------------------------------------------------------------

/// Opens a column whose children stack vertically `gap` points apart.
///
/// # Safety
/// `ui` is the running view's builder; `key` points at `key_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ysa_rune_column(ui: *mut Ui<'_>, key: *const u8, key_len: u64, gap: f32) {
    // SAFETY: forwarded from this function's contract.
    let (ui, key) = unsafe { (builder(ui), borrowed_str(key, key_len, "column key")) };
    ui.open.push(Open::Container(keyed(col().gap(gap), key)));
}

/// Opens a row whose children sit side by side `gap` points apart, centred vertically.
///
/// # Safety
/// `ui` is the running view's builder; `key` points at `key_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ysa_rune_row(ui: *mut Ui<'_>, key: *const u8, key_len: u64, gap: f32) {
    // SAFETY: forwarded from this function's contract.
    let (ui, key) = unsafe { (builder(ui), borrowed_str(key, key_len, "row key")) };
    ui.open.push(Open::Container(keyed(row().gap(gap).items_center(), key)));
}

/// Closes the innermost open column, row, or segmented control.
///
/// # Safety
/// `ui` is the running view's builder.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ysa_rune_end(ui: *mut Ui<'_>) {
    // SAFETY: forwarded from this function's contract.
    unsafe { builder(ui) }.close();
}

/// Selects the light or dark theme for every element built after this call.
///
/// # Safety
/// `ui` is the running view's builder.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ysa_rune_theme(ui: *mut Ui<'_>, dark: bool) {
    // SAFETY: forwarded from this function's contract.
    unsafe { builder(ui) }.kit = Kit::neutral(dark);
}

/// Makes the innermost container fill the window with the page background and `padding` points of padding.
///
/// # Safety
/// `ui` is the running view's builder.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ysa_rune_page(ui: *mut Ui<'_>, padding: f32) {
    // SAFETY: forwarded from this function's contract.
    unsafe { builder(ui) }.style("page", |open, kit| open.w_full().h_full().padding(padding).fill(kit.c.bg_base));
}

/// Draws the innermost container as a raised panel with `padding` points of padding.
///
/// # Safety
/// `ui` is the running view's builder.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ysa_rune_panel(ui: *mut Ui<'_>, padding: f32) {
    // SAFETY: forwarded from this function's contract.
    unsafe { builder(ui) }.style("panel", |open, kit| {
        open.padding(padding).radius(10.0).fill(kit.c.layer_01).border(1.0, kit.c.border_muted)
    });
}

/// Lets the innermost container take the free space along its parent's direction.
///
/// # Safety
/// `ui` is the running view's builder.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ysa_rune_grow(ui: *mut Ui<'_>) {
    // SAFETY: forwarded from this function's contract.
    unsafe { builder(ui) }.style("grow", |open, _| open.grow(1.0).shrink());
}

// --- Leaves ----------------------------------------------------------------

/// Text styles for [`ysa_rune_text`].
const TEXT_BODY: u32 = 0;
const TEXT_MUTED: u32 = 1;
const TEXT_TITLE: u32 = 2;
const TEXT_DONE: u32 = 3;

/// Adds a run of text in one of the text styles: 0 body, 1 muted, 2 title, 3 done (faint, struck through).
///
/// # Safety
/// `ui` is the running view's builder; `bytes` points at `len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ysa_rune_text(ui: *mut Ui<'_>, bytes: *const u8, len: u64, style: u32) {
    // SAFETY: forwarded from this function's contract.
    let (ui, content) = unsafe { (builder(ui), borrowed_str(bytes, len, "text")) };
    let c = &ui.kit.c;
    let run = text(content.to_owned());
    let run = match style {
        TEXT_BODY => run.font(ui.kit.ty.body).color(c.text_base),
        TEXT_MUTED => run.font(ui.kit.ty.small).color(c.text_muted),
        TEXT_TITLE => run.font(type_::TITLE).color(c.text_base),
        TEXT_DONE => run.font(ui.kit.ty.body).color(c.text_faint).strike(0, content.len(), None),
        other => panic!("text style {other} is not one of 0 (body), 1 (muted), 2 (title), 3 (done)"),
    };
    ui.add(run.truncate());
}

/// Adds an empty element that takes the free space, pushing later siblings to the far edge.
///
/// # Safety
/// `ui` is the running view's builder.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ysa_rune_spacer(ui: *mut Ui<'_>) {
    // SAFETY: forwarded from this function's contract.
    unsafe { builder(ui) }.add(el().grow(1.0));
}

/// Adds a button. Variants: 0 neutral, 1 primary, 2 ghost, 3 danger. A press fires `action` with `item`.
///
/// # Safety
/// `ui` is the running view's builder; `key` and `label` point at their lengths of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ysa_rune_button(
    ui: *mut Ui<'_>,
    key: *const u8,
    key_len: u64,
    label: *const u8,
    label_len: u64,
    variant: u32,
    action: u32,
    item: u32,
) {
    // SAFETY: forwarded from this function's contract.
    let (ui, key, label) =
        unsafe { (builder(ui), borrowed_str(key, key_len, "button key"), borrowed_str(label, label_len, "button label")) };
    let variant = match variant {
        0 => ButtonVariant::Neutral,
        1 => ButtonVariant::Contrast,
        2 => ButtonVariant::Ghost,
        3 => ButtonVariant::Danger,
        other => panic!("button variant {other} is not one of 0 (neutral), 1 (primary), 2 (ghost), 3 (danger)"),
    };
    let button = Button::new(label).variant(variant).on_press(move |host: &mut Host| host.emit(action, item, ""));
    ui.add(keyed(button.build(&ui.kit), key));
}

/// Adds a labelled checkbox. A toggle fires `action` with `item`; the ysa state
/// decides `checked`. A hidden label still names it for assistive technology.
///
/// # Safety
/// `ui` is the running view's builder; `key` and `label` point at their lengths of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ysa_rune_checkbox(
    ui: *mut Ui<'_>,
    key: *const u8,
    key_len: u64,
    label: *const u8,
    label_len: u64,
    show_label: bool,
    checked: bool,
    action: u32,
    item: u32,
) {
    // SAFETY: forwarded from this function's contract.
    let (ui, key, label) = unsafe {
        (builder(ui), borrowed_str(key, key_len, "checkbox key"), borrowed_str(label, label_len, "checkbox label"))
    };
    let checkbox = Checkbox::new(checked).label(label).on_toggle(move |host: &mut Host| host.emit(action, item, ""));
    let checkbox = if show_label { checkbox } else { checkbox.hide_label() };
    ui.add(keyed(checkbox.build(&ui.kit), key));
}

/// Adds a labelled switch. A toggle fires `action` with `item`; the ysa state decides `on`.
///
/// # Safety
/// `ui` is the running view's builder; `key` and `label` point at their lengths of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ysa_rune_switch(
    ui: *mut Ui<'_>,
    key: *const u8,
    key_len: u64,
    label: *const u8,
    label_len: u64,
    on: bool,
    action: u32,
    item: u32,
) {
    // SAFETY: forwarded from this function's contract.
    let (ui, key, label) =
        unsafe { (builder(ui), borrowed_str(key, key_len, "switch key"), borrowed_str(label, label_len, "switch label")) };
    let switch = Switch::new(on).label(label).on_toggle(move |host: &mut Host| host.emit(action, item, ""));
    ui.add(keyed(switch.build(&ui.kit), key));
}

/// Adds a badge. Variants: 0 neutral, 1 accent, 2 warning, 3 danger, 4 success.
///
/// # Safety
/// `ui` is the running view's builder; `label` points at `label_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ysa_rune_badge(ui: *mut Ui<'_>, label: *const u8, label_len: u64, variant: u32) {
    // SAFETY: forwarded from this function's contract.
    let (ui, label) = unsafe { (builder(ui), borrowed_str(label, label_len, "badge label")) };
    let variant = match variant {
        0 => BadgeVariant::Neutral,
        1 => BadgeVariant::Accent,
        2 => BadgeVariant::Warning,
        3 => BadgeVariant::Danger,
        4 => BadgeVariant::Success,
        other => {
            panic!("badge variant {other} is not one of 0 (neutral), 1 (accent), 2 (warning), 3 (danger), 4 (success)")
        }
    };
    ui.add(Badge::new(label).variant(variant).build(&ui.kit));
}

/// Adds a progress bar at `value` (0 to 1) that reads `label` to assistive technology.
///
/// # Safety
/// `ui` is the running view's builder; `label` points at `label_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ysa_rune_progress(ui: *mut Ui<'_>, value: f32, label: *const u8, label_len: u64) {
    // SAFETY: forwarded from this function's contract.
    let (ui, label) = unsafe { (builder(ui), borrowed_str(label, label_len, "progress label")) };
    assert!((0.0..=1.0).contains(&value), "progress value {value} is outside 0 to 1");
    ui.add(Progress::new(Some(value)).value_text(label).build(&ui.kit).w_full());
}

/// Adds a single-line text field showing `value`. Each edit fires `change`
/// and Enter fires `submit`, both with the field's text. The ysa state owns the
/// value: when it differs from the field's text, the field takes it.
///
/// # Safety
/// `ui` is the running view's builder; `key`, `value`, and `placeholder` point at their lengths of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ysa_rune_input(
    ui: *mut Ui<'_>,
    key: *const u8,
    key_len: u64,
    value: *const u8,
    value_len: u64,
    placeholder: *const u8,
    placeholder_len: u64,
    change: u32,
    submit: u32,
) {
    // SAFETY: forwarded from this function's contract.
    let (ui, key, value, placeholder) = unsafe {
        (
            builder(ui),
            borrowed_str(key, key_len, "input key"),
            borrowed_str(value, value_len, "input value"),
            borrowed_str(placeholder, placeholder_len, "input placeholder"),
        )
    };
    assert!(!key.is_empty(), "a text field needs a key; its edit state is kept under it");
    let input = {
        let mut edits = ui.host.edits.borrow_mut();
        let edit = edits.entry(key.to_owned()).or_default();
        if edit.text != value {
            *edit = TextEdit::new(value);
        }
        TextInput::new(edit)
    };
    let (edit_key, change_key, submit_key) = (key.to_owned(), key.to_owned(), key.to_owned());
    let input = input
        .placeholder(placeholder)
        .width(None)
        .on_edit(move |host: &mut Host| host.edit(&edit_key))
        .on_change(move |host: &mut Host, _: &mut Tx| {
            let text = host.edit(&change_key).text.clone();
            host.emit(change, 0, &text);
        })
        .on_submit(move |host: &mut Host, _: &mut Tx| {
            let text = host.edit(&submit_key).text.clone();
            host.emit(submit, 0, &text);
        });
    ui.add(input.build(&ui.kit).key(key.to_owned()).grow(1.0));
}

/// Opens a segmented control that selects segment `selected`; picking a
/// segment fires `action` with its index. Add segments with
/// [`ysa_rune_segment`] and close it with [`ysa_rune_end`]. Segment `i` is
/// clickable as `<key>/segment<i>`.
///
/// # Safety
/// `ui` is the running view's builder; `key` points at `key_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ysa_rune_segmented(ui: *mut Ui<'_>, key: *const u8, key_len: u64, selected: u32, action: u32) {
    // SAFETY: forwarded from this function's contract.
    let (ui, key) = unsafe { (builder(ui), borrowed_str(key, key_len, "segmented key")) };
    assert!(!key.is_empty(), "a segmented control needs a key; its segments are clicked under it");
    let selected = usize::try_from(selected).expect("a segment index fits in usize");
    ui.open.push(Open::Segmented { key: key.to_owned(), labels: Vec::new(), selected, action });
}

/// Adds a segment to the innermost open segmented control.
///
/// # Safety
/// `ui` is the running view's builder; `label` points at `label_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ysa_rune_segment(ui: *mut Ui<'_>, label: *const u8, label_len: u64) {
    // SAFETY: forwarded from this function's contract.
    let (ui, label) = unsafe { (builder(ui), borrowed_str(label, label_len, "segment label")) };
    match ui.open.last_mut() {
        Some(Open::Segmented { labels, .. }) => labels.push(label.to_owned()),
        _ => panic!("`segment` adds to an open segmented control, but none is innermost"),
    }
}

// --- Windows ---------------------------------------------------------------

thread_local! {
    /// The host `ysa_rune_run_window` hands to Rune's `init`, which takes no arguments.
    static LAUNCH: RefCell<Option<Host>> = const { RefCell::new(None) };
}

fn launch_host() -> Host {
    LAUNCH.with(|launch| launch.borrow_mut().take()).expect("Rune started a ysa window without a host")
}

/// Opens a window and runs it until it closes. Returns 0, or 1 after printing
/// why the window could not run.
///
/// # Safety
/// `title` points at `title_len` bytes of UTF-8; `app` stays valid while the window runs.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ysa_rune_run_window(
    title: *const u8,
    title_len: u64,
    width: f32,
    height: f32,
    view_fn: ViewFn,
    event_fn: EventFn,
    app: *mut c_void,
) -> i32 {
    // SAFETY: forwarded from this function's contract.
    let title = unsafe { borrowed_str(title, title_len, "window title") };
    // Rune keeps the title for the process's lifetime, and a process runs one window.
    let title: &'static str = Box::leak(title.to_owned().into_boxed_str());
    LAUNCH.with(|launch| *launch.borrow_mut() = Some(Host::new(view_fn, event_fn, app)));
    let spec = AppSpec::new(title, (width, height), launch_host, view);
    match rune::App::new(spec).try_run() {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("rune: {error}");
            1
        }
    }
}

// --- Headless sessions -----------------------------------------------------

/// A headless window: a Rune runtime with its own GPU and offscreen target.
pub struct Session {
    gpu: Gpu,
    renderer: Renderer,
    target: Offscreen,
    runtime: Runtime<Host>,
}

/// One frame at 60 frames a second.
const FRAME: f64 = 1.0 / 60.0;

/// Opens a headless session `width` by `height` points at `scale` pixels per
/// point. Returns null after printing why when no GPU adapter can render.
///
/// # Safety
/// `app` stays valid until the session is closed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ysa_rune_session_open(
    width: f32,
    height: f32,
    scale: f32,
    view_fn: ViewFn,
    event_fn: EventFn,
    app: *mut c_void,
) -> *mut Session {
    assert!(width > 0.0 && height > 0.0 && scale > 0.0, "a session needs a positive size and scale");
    let gpu = match Gpu::try_new(Gpu::instance(), None) {
        Ok(gpu) => gpu,
        Err(error) => {
            eprintln!("rune: no GPU adapter can render a headless session: {error}");
            return std::ptr::null_mut();
        }
    };
    let renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let pixels = pixel_size(width, height, scale);
    let target = Offscreen::new(&gpu.device, pixels.0, pixels.1);
    let mut runtime = Runtime::new(Host::new(view_fn, event_fn, app), view, (width, height), Env::new(false, scale));
    runtime.frame(0.0);
    Box::into_raw(Box::new(Session { gpu, renderer, target, runtime }))
}

fn pixel_size(width: f32, height: f32, scale: f32) -> (u32, u32) {
    let side = |points: f32| {
        let pixels = (points * scale).round();
        assert!((1.0..=16384.0).contains(&pixels), "a session side of {points} points at scale {scale} is out of range");
        pixels as u32
    };
    (side(width), side(height))
}

/// # Safety
/// `session` came from [`ysa_rune_session_open`] and is still open.
unsafe fn session<'a>(session: *mut Session) -> &'a mut Session {
    // SAFETY: the caller passes an open session, which nothing else borrows during the call.
    unsafe { session.as_mut() }.expect("the ysa program passed a null Session")
}

/// Closes a session and frees its GPU resources.
///
/// # Safety
/// `session` came from [`ysa_rune_session_open`]; it is not used again.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ysa_rune_session_close(session: *mut Session) {
    assert!(!session.is_null(), "the ysa program closed a null Session");
    // SAFETY: the pointer came from `Box::into_raw` in `ysa_rune_session_open` and is closed once.
    drop(unsafe { Box::from_raw(session) });
}

/// Clicks the centre of the element `key` names (an authored key, or a
/// `/`-separated keyed path such as `filter/segment1`). Returns false, sending
/// no input, when nothing visible has that key.
///
/// # Safety
/// `session` is open; `key` points at `key_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ysa_rune_click(session_ptr: *mut Session, key: *const u8, key_len: u64) -> bool {
    // SAFETY: forwarded from this function's contract.
    let (session, key) = unsafe { (session(session_ptr), borrowed_str(key, key_len, "click key")) };
    session.runtime.try_click(key).is_ok()
}

/// Types `text` into the focused field, one key event per character.
///
/// # Safety
/// `session` is open; `bytes` points at `len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ysa_rune_type(session_ptr: *mut Session, bytes: *const u8, len: u64) {
    // SAFETY: forwarded from this function's contract.
    let (session, typed) = unsafe { (session(session_ptr), borrowed_str(bytes, len, "typed text")) };
    for character in typed.chars() {
        session.runtime.key(KeyEvent { key: Key::Text(character.to_string()), mods: Mods::default() });
        session.runtime.frame(FRAME);
    }
}

/// Named keys for [`ysa_rune_press`].
const KEY_ENTER: u32 = 0;
const KEY_ESCAPE: u32 = 1;
const KEY_TAB: u32 = 2;
const KEY_BACKSPACE: u32 = 3;

/// Presses a named key: 0 Enter, 1 Escape, 2 Tab, 3 Backspace.
///
/// # Safety
/// `session` is open.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ysa_rune_press(session_ptr: *mut Session, named: u32) {
    // SAFETY: forwarded from this function's contract.
    let session = unsafe { session(session_ptr) };
    let key = match named {
        KEY_ENTER => Key::Enter,
        KEY_ESCAPE => Key::Escape,
        KEY_TAB => Key::Tab,
        KEY_BACKSPACE => Key::Backspace,
        other => panic!("key {other} is not one of 0 (Enter), 1 (Escape), 2 (Tab), 3 (Backspace)"),
    };
    session.runtime.key(KeyEvent { key, mods: Mods::default() });
    session.runtime.frame(FRAME);
}

/// Writes the session's frame size in pixels.
///
/// # Safety
/// `session` is open; `width` and `height` are writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ysa_rune_frame_size(session_ptr: *mut Session, width: *mut u32, height: *mut u32) {
    // SAFETY: forwarded from this function's contract.
    let session = unsafe { session(session_ptr) };
    assert!(!width.is_null() && !height.is_null(), "the ysa program passed a null size pointer");
    // SAFETY: the caller guarantees both pointers are writable.
    unsafe {
        *width = session.target.width;
        *height = session.target.height;
    }
}

/// Finishes every animation, renders the frame, and writes it as straight
/// sRGB RGBA bytes, row by row from the top. Returns false, writing nothing,
/// when `len` is not exactly the frame's width × height × 4.
///
/// # Safety
/// `session` is open; `pixels` points at `len` writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ysa_rune_render(session_ptr: *mut Session, pixels: *mut u8, len: u64) -> bool {
    // SAFETY: forwarded from this function's contract.
    let session = unsafe { session(session_ptr) };
    let expected = u64::from(session.target.width) * u64::from(session.target.height) * 4;
    if len != expected {
        return false;
    }
    assert!(!pixels.is_null(), "the ysa program passed a null pixel buffer");
    session.runtime.settle_all();
    session.runtime.frame(FRAME);
    let Session { gpu, renderer, target, runtime } = session;
    renderer.render_runtime_to_offscreen(&gpu.device, &gpu.queue, target, runtime);
    let rgba = target.read(&gpu.device);
    assert_eq!(rgba.len() as u64, expected, "Rune read back a frame of the wrong size");
    // SAFETY: the caller guarantees `len` writable bytes at `pixels`, and `rgba` holds exactly `len`.
    unsafe { std::ptr::copy_nonoverlapping(rgba.as_ptr(), pixels, rgba.len()) };
    true
}
