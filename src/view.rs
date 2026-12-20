// SPDX-License-Identifier: LicenseRef-Unknown
//! Native Files toplevel: navigation, tabs, previews, selection and file actions.

use super::ops::{
    self, category, contract_home, ellipsize, ellipsize_left, format_modified, format_size,
    free_folder_name, glyph, kind_label, looks_like_path, metadata_rows, path_title, path_to_uri,
    read_folder, resolve_typed_path, sort_shown, text_width_estimate, wrap_text, Category, Entry,
    FilesPrefs, PreviewData, SortKey, TrashedItem,
};
use super::*;
use crate::render::{mix_rgb, text_vcenter, with_alpha, FontFamily, TextAnchor};
use glint::theme::ThemePalette;
use smithay_client_toolkit::seat::pointer::AxisScroll;
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::io::Write;
use wayland_client::protocol::wl_pointer::AxisSource;

const BTN_RIGHT: u32 = 0x111;
const BTN_MIDDLE: u32 = 0x112;
const ROW_H: f32 = 42.0;
const SIDEBAR_W: f32 = 236.0;
const PREVIEW_W: f32 = 312.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EditMode {
    Path,
    Filter,
}

struct BarEdit {
    mode: EditMode,
    text: String,
}

pub struct Tab {
    history: Vec<PathBuf>,
    current: usize,
    entries: Vec<Entry>,
    shown: Vec<usize>,
    pending: Option<Receiver<std::io::Result<Vec<Entry>>>>,
    error: Option<String>,
    query: String,
    scroll_y: f32,
    scroll_target: f32,
    scroll_anim: Option<ScrollAnim>,
    pad_velocity: f32,
    coasting: bool,
    selected: BTreeSet<usize>,
    focus: Option<usize>,
    anchor: Option<usize>,
    pending_select: Option<String>,
}

impl Tab {
    pub fn new(path: PathBuf) -> Self {
        Self {
            history: vec![path],
            current: 0,
            entries: Vec::new(),
            shown: Vec::new(),
            pending: None,
            error: None,
            query: String::new(),
            scroll_y: 0.0,
            scroll_target: 0.0,
            scroll_anim: None,
            pad_velocity: 0.0,
            coasting: false,
            selected: BTreeSet::new(),
            focus: None,
            anchor: None,
            pending_select: None,
        }
    }

    pub fn path(&self) -> &Path {
        &self.history[self.current]
    }
}

#[derive(Clone, Copy)]
struct ScrollAnim {
    from: f32,
    to: f32,
    elapsed: f32,
    duration: f32,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Hit {
    SidebarToggle,
    Back,
    Forward,
    Up,
    Refresh,
    Hidden,
    ViewMode,
    Preview,
    SortButton,
    More,
    NewFolder,
    TrashSelected,
    Sort(SortKey),
    Crumb(PathBuf),
    Place(PathBuf),
    Section(usize),
    Tab(usize),
    TabClose(usize),
    NewTab,
    Row(usize),
    PathBar,
    EditClear,
    Background,
    SidebarBackground,
    DrawerScrim,
    ModalScrim,
    DialogCard,
    DialogChoice(usize),
    MenuScrim,
    MenuCard,
    MenuRow(usize),
    SnackAction,
    PreviewOpen,
    PreviewProperties,
    ChooserAccept,
    ChooserFolder,
    ChooserCancel,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
    Open,
    OpenTab,
    Cut,
    Copy,
    PasteInto,
    Rename,
    CopyPath,
    Properties,
    Trash,
    NewFolder,
    Paste,
    SelectAll,
    Sort(SortKey),
    SortReverse,
    ToggleHidden,
    ToggleGrid,
    TogglePreview,
    ToggleSidebar,
    Refresh,
}

pub struct MenuItem {
    label: String,
    icon: &'static str,
    hint: &'static str,
    action: Option<MenuAction>,
    danger: bool,
    checked: bool,
    disabled: bool,
    sep: bool,
}

impl MenuItem {
    pub fn action(label: &str, icon: &'static str, hint: &'static str, action: MenuAction) -> Self {
        Self {
            label: label.to_owned(),
            icon,
            hint,
            action: Some(action),
            danger: false,
            checked: false,
            disabled: false,
            sep: false,
        }
    }

    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn sep() -> Self {
        Self {
            label: String::new(),
            icon: "",
            hint: "",
            action: None,
            danger: false,
            checked: false,
            disabled: false,
            sep: true,
        }
    }
}

pub struct Menu {
    x: f32,
    y: f32,
    items: Vec<MenuItem>,
    focus: Option<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ConflictResolution {
    Cancel,
    Skip,
    KeepBoth,
    Replace,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DialogChoice {
    Close,
    Conflict(ConflictResolution),
}

struct DialogButton {
    label: String,
    choice: DialogChoice,
    primary: bool,
    danger: bool,
}

enum DialogKind {
    Properties,
    Conflict,
}

pub struct Dialog {
    kind: DialogKind,
    title: String,
    text: String,
    rows: Vec<(String, String)>,
    buttons: Vec<DialogButton>,
}

impl Dialog {
    pub fn primary_choice(&self) -> DialogChoice {
        self.buttons
            .iter()
            .find(|button| button.primary)
            .map(|button| button.choice)
            .unwrap_or(DialogChoice::Close)
    }

    pub fn cancel_choice(&self) -> DialogChoice {
        match self.kind {
            DialogKind::Conflict => DialogChoice::Conflict(ConflictResolution::Cancel),
            DialogKind::Properties => DialogChoice::Close,
        }
    }
}

struct Snack {
    message: String,
    action: Option<String>,
    has_undo: bool,
    expires: Instant,
    opacity: f32,
    closing: bool,
}

pub enum UndoEntry {
    Trash(Vec<TrashedItem>),
    Move(Vec<(PathBuf, PathBuf)>),
    Rename { from: PathBuf, to: PathBuf },
    Create { made: Vec<PathBuf> },
}

#[derive(Clone)]
struct Clipboard {
    paths: Vec<PathBuf>,
    cut: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TransferKind {
    Copy,
    Move,
}

pub struct PendingTransfer {
    kind: TransferKind,
    items: VecDeque<PathBuf>,
    current: Option<(PathBuf, PathBuf)>,
    dest_dir: PathBuf,
    moved: Vec<(PathBuf, PathBuf)>,
    completed: usize,
    affected: BTreeSet<PathBuf>,
    errors: Vec<String>,
    clear_cut: bool,
}

struct DragState {
    paths: Vec<PathBuf>,
}

struct DragCandidate {
    start: (f32, f32),
    paths: Vec<PathBuf>,
}

#[derive(Clone)]
pub struct BandState {
    from: (f32, f32),
    to: (f32, f32),
    base: BTreeSet<usize>,
}

#[derive(Clone, PartialEq, Eq)]
pub enum PreviewSubject {
    One(PathBuf),
    Folder(PathBuf),
    Many(Vec<PathBuf>),
}

struct PreviewState {
    subject: Option<PreviewSubject>,
    wanted: Option<(PreviewSubject, Instant)>,
    pending: Option<Receiver<PreviewData>>,
    pending_for: Option<PathBuf>,
    data: Option<PreviewData>,
    cache: HashMap<PathBuf, PreviewData>,
}

impl Default for PreviewState {
    fn default() -> Self {
        Self {
            subject: None,
            wanted: None,
            pending: None,
            pending_for: None,
            data: None,
            cache: HashMap::new(),
        }
    }
}

struct RenameEdit {
    index: usize,
    path: PathBuf,
    original: String,
    text: String,
    cursor: usize,
    sel_start: Option<usize>,
}

pub fn zero_rect() -> Rect {
    Rect {
        x: 0.0,
        y: 0.0,
        w: 0.0,
        h: 0.0,
    }
}

pub struct LayoutInfo {
    sidebar: Rect,
    preview: Rect,
    viewport: Rect,
    sidebar_content_h: f32,
    grid_cols: usize,
    cell_w: f32,
    cell_h: f32,
    row_h: f32,
    more: Option<Rect>,
    select_folder: Option<Rect>,
    select_file: Option<Rect>,
    tabs: Vec<Rect>,
    chooser_rect: Rect,
}

impl Default for LayoutInfo {
    fn default() -> Self {
        Self {
            sidebar: zero_rect(),
            preview: zero_rect(),
            viewport: zero_rect(),
            sidebar_content_h: 0.0,
            grid_cols: 1,
            cell_w: 100.0,
            cell_h: 100.0,
            row_h: ROW_H,
            more: None,
            select_folder: None,
            select_file: None,
            tabs: Vec::new(),
            chooser_rect: zero_rect(),
        }
    }
}

pub(super) enum Outcome {
    None,
    Open(Vec<PathBuf>),
    Close,
    Choose(PathBuf),
}

pub(super) struct FilesWindow {
    // Release the Vulkan target before destroying its native window.
    pub target: SurfaceTarget,
    pub window: Window,
    pub dirty: bool,
    pub configured: bool,
    presented: bool,
    home: PathBuf,
    places: Vec<(String, &'static str, PathBuf)>,
    bookmarks: Vec<(String, PathBuf)>,
    mounts: Vec<(String, PathBuf)>,
    network: Vec<(String, PathBuf)>,
    sections_open: [bool; 4],
    sidebar_scroll: f32,
    sidebar_scroll_target: f32,
    tabs: Vec<Tab>,
    active: usize,
    closed_tabs: Vec<PathBuf>,
    prefs: FilesPrefs,
    prefs_error: Option<String>,
    narrow: bool,
    drawer_open: bool,
    dock_w: f32,
    preview_w: f32,
    bar_edit: Option<BarEdit>,
    rename: Option<RenameEdit>,
    hover: Option<Hit>,
    pressed: Option<Hit>,
    pressed_at: (f32, f32),
    pointer_pos: (f32, f32),
    pointer_down: bool,
    current_modifiers: Modifiers,
    layout_scale: f32,
    click_record: Option<(usize, Instant)>,
    drag_candidate: Option<DragCandidate>,
    drag: Option<DragState>,
    band: Option<BandState>,
    hover_anim: HashMap<Hit, f32>,
    press_anim: HashMap<Hit, f32>,
    select_anim: HashMap<PathBuf, f32>,
    tab_pill: Rect,
    tab_pill_target: Option<Rect>,
    tab_pill_init: bool,
    modal_alpha: f32,
    snack: Option<Snack>,
    undo_stack: Vec<UndoEntry>,
    clipboard: Option<Clipboard>,
    pending_transfer: Option<PendingTransfer>,
    dialog: Option<Dialog>,
    menu: Option<Menu>,
    preview: PreviewState,
    chooser: bool,
    layout_init: bool,
    regions: Vec<(Rect, Hit)>,
    layout: LayoutInfo,
    visible_items: Vec<(usize, Rect)>,
    max_scroll: f32,
    last_sidebar_refresh: Instant,
}

pub fn approach(current: f32, target: f32, dt: f32, rate: f32) -> f32 {
    if (target - current).abs() < 0.0005 {
        return target;
    }
    let factor = 1.0 - (-dt * rate).exp();
    current + (target - current) * factor
}

pub fn ease_out_cubic(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

pub fn apply_filter(tab: &mut Tab, prefs: &FilesPrefs) {
    let query = tab.query.to_lowercase();
    tab.shown = tab
        .entries
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| {
            ((prefs.hidden || !entry.name.starts_with('.'))
                && (query.is_empty() || entry.name.to_lowercase().contains(&query)))
            .then_some(index)
        })
        .collect();
    sort_shown(&mut tab.shown, &tab.entries, prefs.sort_key, prefs.sort_desc);
    tab.selected.clear();
    tab.focus = None;
    tab.anchor = None;
    tab.scroll_y = 0.0;
    tab.scroll_target = 0.0;
    tab.scroll_anim = None;
    tab.pad_velocity = 0.0;
    tab.coasting = false;
}

pub fn poll_tab(tab: &mut Tab, prefs: &FilesPrefs) -> bool {
    let Some(receiver) = &tab.pending else {
        return false;
    };
    match receiver.try_recv() {
        Err(TryRecvError::Empty) => false,
        result => {
            tab.pending = None;
            match result {
                Ok(Ok(entries)) => {
                    tab.entries = entries;
                    tab.error = None;
                    apply_filter(tab, prefs);
                    if let Some(name) = tab.pending_select.take() {
                        if let Some(index) = tab
                            .shown
                            .iter()
                            .position(|&item| tab.entries[item].name == name)
                        {
                            tab.selected.insert(index);
                            tab.focus = Some(index);
                        }
                    }
                }
                Ok(Err(err)) => tab.error = Some(err.to_string()),
                Err(_) => tab.error = Some("Directory reader stopped".into()),
            }
            true
        }
    }
}

pub fn retarget_hit_anim(
    map: &mut HashMap<Hit, f32>,
    target: Option<&Hit>,
    dt: f32,
    rate: f32,
) -> bool {
    let mut changed = false;
    if let Some(target) = target {
        map.entry(target.clone()).or_insert(0.0);
    }
    let keys: Vec<Hit> = map.keys().cloned().collect();
    for key in keys {
        let goal = if target == Some(&key) { 1.0 } else { 0.0 };
        let value = map.get(&key).copied().unwrap_or(0.0);
        let next = approach(value, goal, dt, rate);
        changed |= (next - value).abs() > 0.0001;
        if goal == 0.0 && next < 0.01 {
            map.remove(&key);
        } else {
            map.insert(key, next);
        }
    }
    changed
}

pub fn retarget_path_anim(
    map: &mut HashMap<PathBuf, f32>,
    targets: &BTreeSet<PathBuf>,
    dt: f32,
    rate: f32,
) -> bool {
    let mut changed = false;
    for path in targets {
        map.entry(path.clone()).or_insert(0.0);
    }
    let keys: Vec<PathBuf> = map.keys().cloned().collect();
    for key in keys {
        let goal = if targets.contains(&key) { 1.0 } else { 0.0 };
        let value = map.get(&key).copied().unwrap_or(0.0);
        let next = approach(value, goal, dt, rate);
        changed |= (next - value).abs() > 0.0001;
        if goal == 0.0 && next < 0.01 {
            map.remove(&key);
        } else {
            map.insert(key, next);
        }
    }
    changed
}


mod app;
mod input;
mod scene;

pub use app::*;
#[allow(unused_imports)]
pub use input::*;
pub use scene::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_folders_first_without_losing_the_original_filename() {
        let root = std::env::temp_dir().join(format!("bwliss-files-view-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        fs::create_dir(root.join("Z")).unwrap();
        fs::write(root.join("a\nb"), b"example").unwrap();
        let entries = read_folder(&root).unwrap();
        fs::remove_dir_all(&root).unwrap();
        assert!(entries[0].folder);
        assert_eq!(entries[1].name, "a b");
        assert_eq!(entries[1].path, root.join("a\nb"));
        assert!(read_folder(&root).is_err());
    }

    #[test]
    fn animation_helpers_converge_and_ease() {
        assert_eq!(approach(10.0, 10.0, 0.016, 20.0), 10.0);
        let next = approach(0.0, 1.0, 0.016, 20.0);
        assert!(next > 0.0 && next < 0.5);
        assert!((ease_out_cubic(1.0) - 1.0).abs() < 1e-6);
        assert!((ease_out_cubic(0.0) - 0.0).abs() < 1e-6);
        let mut map = HashMap::new();
        let hit = Hit::Back;
        assert!(retarget_hit_anim(&mut map, Some(&hit), 0.016, 20.0));
        for _ in 0..80 {
            retarget_hit_anim(&mut map, Some(&Hit::Back), 0.016, 20.0);
        }
        assert!(map.get(&hit).copied().unwrap_or(0.0) > 0.95);
    }

    #[test]
    fn filter_sort_and_selection_helpers() {
        let root = std::env::temp_dir().join(format!(
            "bwliss-files-view-sort-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        fs::create_dir(root.join("b")).unwrap();
        fs::write(root.join("z.txt"), b"zz").unwrap();
        fs::write(root.join("a.txt"), b"a").unwrap();
        let entries = read_folder(&root).unwrap();
        let mut tab = Tab::new(root.clone());
        tab.entries = entries;
        tab.query = "txt".into();
        let prefs = FilesPrefs::default();
        apply_filter(&mut tab, &prefs);
        assert_eq!(tab.shown.len(), 2);
        assert_eq!(tab.entries[tab.shown[0]].name, "a.txt");
        assert_eq!(tab.entries[tab.shown[1]].name, "z.txt");
        let mut prefs_desc = prefs.clone();
        prefs_desc.sort_key = SortKey::Size;
        prefs_desc.sort_desc = true;
        apply_filter(&mut tab, &prefs_desc);
        assert_eq!(tab.entries[tab.shown[0]].name, "z.txt");
        fs::remove_dir_all(&root).unwrap();
    }
}
