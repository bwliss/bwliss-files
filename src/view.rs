// SPDX-License-Identifier: MPL-2.0
//! Native Files toplevel: navigation, tabs, previews, selection.

#[cfg(test)]
use super::ops::read_folder;
use super::ops::{
    self, category, contract_home, ellipsize, format_modified, format_size, free_folder_name,
    glyph, kind_label, looks_like_path, metadata_rows, path_title, path_to_uri, pill_geometry,
    resolve_typed_path, sort_shown, text_width_estimate, wrap_mono_text, wrap_text, Category,
    Entry, FilesPrefs, FolderError, FolderLoadResult, PreviewData, SortKey, TrashedItem,
};
use super::*;
use crate::render::{text_vcenter, with_alpha, FontFamily, TextAnchor};
use glint::shapes::MaterialShape;
use glint::theme::ThemePalette;
use glint::typography::TypeRole;
use glint::widgets::{
    self, Elevation, FoldTween, MenuEnterTween, ScrollbarMetrics, TooltipAnchor, TooltipStyle,
};
use smithay_client_toolkit::seat::pointer::AxisScroll;
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use wayland_client::protocol::wl_pointer::AxisSource;

const BTN_RIGHT: u32 = 0x111;
const BTN_MIDDLE: u32 = 0x112;
const ROW_H: f32 = 42.0;
const SIDEBAR_W: f32 = 236.0;
const PREVIEW_W: f32 = 304.0;
const HEADER_H: f32 = 64.0;
const TAB_STRIP_H: f32 = 44.0;
const TAB_CHIP_H: f32 = 36.0;

static NEXT_TAB_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EditMode {
    Path,
    Filter,
}

struct BarEdit {
    mode: EditMode,
    text: String,
    suggestions: Vec<ops::PathSuggestion>,
    suggestion_pick: usize,
}

struct SearchJob {
    query: String,
    cancel: Arc<AtomicBool>,
    receiver: std::sync::mpsc::Receiver<ops::FolderSearchResult>,
}

pub struct Tab {
    pub id: u64,
    history: Vec<PathBuf>,
    current: usize,
    entries: Vec<Entry>,
    shown: Vec<usize>,
    pending: Option<Receiver<FolderLoadResult>>,
    loading_since: Option<Instant>,
    error: Option<FolderError>,
    as_admin: bool,
    free_bytes: Option<u64>,
    query: String,
    folder_entries: Option<Vec<Entry>>,
    search_job: Option<SearchJob>,
    search_due: Option<Instant>,
    search_results_query: Option<String>,
    search_truncated: bool,
    scroll_y: f32,
    scroll_target: f32,
    scroll_anim: Option<ScrollAnim>,
    pad_velocity: f32,
    coasting: bool,
    selected: BTreeSet<usize>,
    focus: Option<usize>,
    anchor: Option<usize>,
    pending_select: Option<String>,
    view_push: f32,
    view_settle_y: f32,
    view_fade: f32,
    soft_reload: bool,
}

impl Tab {
    pub fn new(path: PathBuf) -> Self {
        Self {
            id: NEXT_TAB_ID.fetch_add(1, Ordering::Relaxed),
            history: vec![path],
            current: 0,
            entries: Vec::new(),
            shown: Vec::new(),
            pending: None,
            loading_since: None,
            error: None,
            as_admin: false,
            free_bytes: None,
            query: String::new(),
            folder_entries: None,
            search_job: None,
            search_due: None,
            search_results_query: None,
            search_truncated: false,
            scroll_y: 0.0,
            scroll_target: 0.0,
            scroll_anim: None,
            pad_velocity: 0.0,
            coasting: false,
            selected: BTreeSet::new(),
            focus: None,
            anchor: None,
            pending_select: None,
            view_push: 0.0,
            view_settle_y: 0.0,
            view_fade: 1.0,
            soft_reload: false,
        }
    }

    pub fn path(&self) -> &Path {
        &self.history[self.current]
    }

    pub fn searching(&self) -> bool {
        self.search_job.is_some() || self.search_due.is_some()
    }
}

impl Drop for Tab {
    fn drop(&mut self) {
        if let Some(job) = self.search_job.take() {
            job.cancel.store(true, Ordering::Relaxed);
        }
    }
}

#[derive(Clone)]
pub struct ItemAnim {
    pub last_x: f32,
    pub last_y: f32,
    pub last_slot: usize,
    pub last_grid: bool,
    pub placed: bool,
    pub slide_x: glint::motion::Spring,
    pub slide_y: glint::motion::Spring,
    pub enter: f32,
    pub enter_delay: f32,
    pub pop: glint::motion::Spring,
}

impl ItemAnim {
    pub fn new(cascading: bool, slot: usize, motion_scale: f32) -> Self {
        use glint::motion::{active_style, MotionRole, Spring};
        let style = active_style();
        let mut pop = Spring::new(
            if cascading { 0.86 } else { 1.0 },
            style.spatial_spec(MotionRole::FastSpatial),
        );
        if cascading {
            pop.retarget(1.0);
        }
        Self {
            last_x: 0.0,
            last_y: 0.0,
            last_slot: slot,
            last_grid: false,
            placed: false,
            slide_x: Spring::new(0.0, style.spatial_spec(MotionRole::DefaultSpatial)),
            slide_y: Spring::new(0.0, style.spatial_spec(MotionRole::DefaultSpatial)),
            enter: if cascading { 0.0 } else { 1.0 },
            enter_delay: if cascading {
                (slot.min(24) as f32) * 0.016 * motion_scale.max(0.0) * style.duration_scale()
            } else {
                0.0
            },
            pop,
        }
    }
}

#[derive(Clone)]
pub struct ExitingItem {
    pub name: String,
    pub icon: &'static str,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub icon_px: f32,
    pub elapsed: f32,
    pub duration: f32,
    pub grid: bool,
}

#[derive(Clone, Copy)]
pub struct TabChipAnim {
    pub enter: f32,
}

impl Default for TabChipAnim {
    fn default() -> Self {
        Self { enter: 1.0 }
    }
}

#[derive(Clone)]
pub struct ClosingTab {
    pub icon: &'static str,
    pub x: f32,
    pub w: f32,
    pub keep: f32,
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
    ViewMode,
    Preview,
    SortButton,
    HeaderMore,
    UnlockFolder,
    RetryFolder,
    ContentScrollbar,
    PathScrollbar,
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
    OpenWithRow(usize),
    OpenWithAlways,
    OpenWithScrollbar,
    DialogInput,
    MenuScrim,
    MenuCard,
    MenuRow(usize),
    SnackAction,
    PreviewOpen,
    PreviewProperties,
    ChooserAccept,
    ChooserFolder,
    ChooserCancel,
    ChooserNameInput,
    ChooserFilterButton,
    ChooserFilterOption(usize),
    Suggestion(usize),
    SuggestionPanel,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
    Open,
    OpenTab,
    OpenAsRoot,
    OpenAsRootHere,
    OpenWith,
    Cut,
    Copy,
    PasteInto,
    Rename,
    CopyPath,
    OpenInTerminal,
    OpenInZed,
    ConvertMedia,
    BookmarkCurrent,
    OpenInTerminalHere,
    OpenInZedHere,
    Properties,
    Trash,
    DeleteForever,
    Restore,
    EmptyTrash,
    RemoveBookmark,
    OpenPlace,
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
    OpenWith,
    CreateFolder,
    DeleteForever,
    ConfirmOverwrite,
}

#[derive(Clone)]
struct DialogButton {
    label: String,
    choice: DialogChoice,
    primary: bool,
    danger: bool,
}

#[derive(Clone)]
enum DialogKind {
    Properties,
    Conflict,
    OpenWith,
    NameFolder,
    ConfirmDelete,
    ConfirmOverwrite,
}

#[derive(Clone)]
pub struct OpenWithDialogApp {
    pub app: ops::DesktopApp,
    pub icon: Option<std::sync::Arc<glint::icons::IconAsset>>,
    pub glyph: &'static str,
    pub default: bool,
}

#[derive(Clone)]
pub struct OpenWithData {
    pub apps: Vec<OpenWithDialogApp>,
    pub mime: String,
    pub paths: Vec<PathBuf>,
    pub picked: usize,
    pub always: bool,
    pub pick_pos: f32,
    pub always_t: f32,
    pub scroll_rows: f32,
    pub scroll_target: f32,
}

#[derive(Clone)]
pub struct NameInputData {
    pub dest: PathBuf,
    pub text: String,
    pub cursor: usize,
    pub anchor: usize,
}

#[derive(Clone)]
pub struct Dialog {
    kind: DialogKind,
    title: String,
    text: String,
    rows: Vec<(String, String)>,
    buttons: Vec<DialogButton>,
    open_with: Option<OpenWithData>,
    name_input: Option<NameInputData>,

    delete_paths: Vec<PathBuf>,

    delete_infos: Vec<PathBuf>,

    empty_trash: bool,
}

impl Dialog {

    pub fn name_problem(&self, taken: &[String]) -> String {
        let Some(input) = &self.name_input else {
            return String::new();
        };
        let t = input.text.trim();
        if t.is_empty() {
            return " ".to_owned();
        }
        if t.contains('/') {
            return "A name can’t contain “/”".to_owned();
        }
        if t == "." || t == ".." {
            return "That name is reserved".to_owned();
        }
        if taken.iter().any(|name| name == t) {
            return "Something here already has that name".to_owned();
        }
        String::new()
    }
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
            DialogKind::Properties
            | DialogKind::OpenWith
            | DialogKind::NameFolder
            | DialogKind::ConfirmDelete
            | DialogKind::ConfirmOverwrite => DialogChoice::Close,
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
    scrollbar_metrics: Option<ScrollbarMetrics>,
    path_bar: Rect,
    path_max_scroll: f32,
    path_scroll_metrics: Option<ScrollbarMetrics>,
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
            scrollbar_metrics: None,
            path_bar: zero_rect(),
            path_max_scroll: 0.0,
            path_scroll_metrics: None,
        }
    }
}

pub(super) enum Outcome {
    None,
    Open(Vec<PathBuf>),
    Spawn {
        program: String,
        args: Vec<String>,
        env: Vec<(String, String)>,
        label: String,
    },
    Close,
    Choose(Vec<PathBuf>),
}

pub(super) struct FilesWindow {
    thumbnails: glint::thumbnails::Thumbnails,

    pub target: SurfaceTarget,
    pub window: Window,
    pub dirty: bool,
    pub configured: bool,
    presented: bool,
    home: PathBuf,

    trash_files: PathBuf,
    places: Vec<(String, &'static str, PathBuf)>,
    bookmarks: Vec<(String, PathBuf)>,

    sidebar_menu_path: Option<PathBuf>,
    mounts: Vec<(String, PathBuf)>,
    network: Vec<(String, PathBuf)>,
    sections_open: [FoldTween; 4],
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
    suggestions_cache: Vec<ops::PathSuggestion>,
    suggestions_pick_cache: usize,
    suggestions_open: glint::motion::Spring,
    suggestions_rows: glint::motion::Spring,
    suggestions_pick_y: glint::motion::Spring,
    suggestions_swap: f32,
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
    dnd_start: Option<(u32, Vec<PathBuf>)>,
    press_serial: Option<u32>,

    dnd_hover: Option<(f32, f32)>,
    band: Option<BandState>,
    hover_anim: HashMap<Hit, f32>,
    press_anim: HashMap<Hit, f32>,
    ripples: Vec<(Hit, (f32, f32), glint::widgets::RippleTween)>,
    select_anim: HashMap<PathBuf, f32>,
    item_anims: HashMap<PathBuf, ItemAnim>,
    exiting_items: Vec<ExitingItem>,
    display_icon_size: f32,
    view_shift_y: glint::motion::Spring,
    cascading: bool,
    cascade_elapsed: f32,
    scrollbar_motion: widgets::ScrollbarMotion,
    tab_anims: HashMap<u64, TabChipAnim>,
    closing_tabs: Vec<ClosingTab>,
    tab_pill: Rect,
    tab_pill_target: Option<Rect>,
    tab_pill_init: bool,
    sidebar_pill_top: f32,
    sidebar_pill_bottom: f32,
    sidebar_pill_alpha: f32,
    sidebar_pill_target: Option<(f32, f32)>,
    sidebar_pill_init: bool,
    loading_phase: f32,
    caret_elapsed: f32,
    tooltip_hit: Option<Hit>,
    tooltip_delay: f32,
    tooltip_alpha: f32,
    scrollbar_drag: Option<f32>,
    path_scroll: f32,
    path_scroll_follow_end: bool,
    path_scroll_drag: Option<f32>,
    modal_progress: f32,
    menu_alpha: f32,
    menu_enter: MenuEnterTween,

    popup_menu: Option<glint::context_menu::ContextMenu>,

    popup_pressed: Option<usize>,

    menu_popup_active: bool,
    snack: Option<Snack>,
    undo_stack: Vec<UndoEntry>,
    clipboard: Option<Clipboard>,
    pending_transfer: Option<PendingTransfer>,
    dialog: Option<Dialog>,
    dialog_closing: Option<Dialog>,
    menu: Option<Menu>,
    preview: PreviewState,
    chooser: Option<crate::chooser::ChooserConfig>,
    chooser_name: String,
    chooser_name_cursor: usize,
    chooser_name_anchor: usize,
    chooser_name_focused: bool,
    chooser_filter_open: bool,
    pending_overwrite: Option<PathBuf>,

    admin: bool,
    layout_init: bool,
    regions: Vec<(Rect, Hit)>,
    layout: LayoutInfo,
    visible_items: Vec<(usize, Rect)>,
    max_scroll: f32,
    last_sidebar_refresh: Instant,

    motion_scale: f32,

    reduced_motion: bool,
}

pub fn approach(current: f32, target: f32, dt: f32, rate: f32) -> f32 {
    if (target - current).abs() < 0.0005 {
        return target;
    }
    let factor = 1.0 - (-dt * rate).exp();
    current + (target - current) * factor
}

pub fn ease_out_cubic(t: f32) -> f32 {
    glint::motion::active_style().decel_curve(t.clamp(0.0, 1.0))
}

pub fn motion_snap(motion_scale: f32, reduced_motion: bool) -> bool {
    reduced_motion || !motion_scale.is_finite() || motion_scale <= 0.01
}

pub fn motion_dt(dt: f32, motion_scale: f32, reduced_motion: bool) -> f32 {
    if motion_snap(motion_scale, reduced_motion) {
        return f32::INFINITY;
    }
    if dt.is_finite() && dt > 0.0 {
        dt / motion_scale
    } else {
        0.0
    }
}

pub fn scroll_duration(base: f32, motion_scale: f32, reduced_motion: bool) -> f32 {
    if motion_snap(motion_scale, reduced_motion) || !base.is_finite() || base <= 0.0 {
        0.0
    } else {
        base * motion_scale * glint::motion::active_style().duration_scale()
    }
}

pub fn step_corner_scale(
    current: f32,
    target: f32,
    dt: f32,
    motion_scale: f32,
    reduced_motion: bool,
) -> f32 {
    let target = if target.is_finite() { target } else { current };
    if !current.is_finite() {
        return target;
    }
    approach(
        current,
        target,
        motion_dt(dt, motion_scale, reduced_motion),
        12.0,
    )
}

pub fn sidebar_section_full_height(
    row_count: usize,
    row_h: f32,
    trailing_gap: f32,
    empty_h: f32,
) -> f32 {
    if row_count == 0 {
        empty_h
    } else {
        row_count as f32 * row_h + trailing_gap
    }
}

pub fn sidebar_section_body_height(
    row_count: usize,
    row_h: f32,
    trailing_gap: f32,
    empty_h: f32,
    tween: &FoldTween,
) -> f32 {
    tween.height(sidebar_section_full_height(
        row_count,
        row_h,
        trailing_gap,
        empty_h,
    ))
}

pub(super) fn role_size(look: &LookConfig, role: TypeRole) -> f32 {
    look.type_size_for(role)
}

pub(super) fn role_weight(role: TypeRole) -> u16 {
    role.weight()
}

pub(super) fn files_ui_style(
    theme: &ThemePalette,
    look: &LookConfig,
    logical_w: f32,
) -> glint::files_ui::FilesStyle {
    let scale = (look.dp(100.) / 100.).clamp(0.7, 1.5).min(logical_w / 540.);
    let role = |role: TypeRole| (role_size(look, role), role_weight(role));
    let mut style = glint::files_ui::FilesStyle::new(
        *theme,
        scale,
        look.corner_scale,
        look.files_background_alpha(),
    );
    style.body_small = role(TypeRole::BodySmall);
    style.body_medium = role(TypeRole::BodyMedium);
    style.label_small = role(TypeRole::LabelSmall);
    style.label_medium = role(TypeRole::LabelMedium);
    style.label_large = role(TypeRole::LabelLarge);
    style.title_small = role(TypeRole::TitleSmall);
    style.title_medium = role(TypeRole::TitleMedium);
    style.headline_small = role(TypeRole::HeadlineSmall);
    style
}

pub(super) fn secondary_alpha(theme: &ThemePalette, alpha: f32) -> f32 {
    if theme.is_light() {
        alpha.clamp(0.82, 1.0)
    } else {
        alpha
    }
}

pub fn apply_filter(tab: &mut Tab, prefs: &FilesPrefs) {
    apply_filter_with_chooser(tab, prefs, None, false);
}

fn cancel_search(tab: &mut Tab) {
    if let Some(job) = tab.search_job.take() {
        job.cancel.store(true, Ordering::Relaxed);
    }
    tab.search_due = None;
}

pub fn apply_filter_with_chooser(
    tab: &mut Tab,
    prefs: &FilesPrefs,
    filter: Option<&crate::chooser::ChooserFilter>,
    dirs_only: bool,
) {
    let trimmed = tab.query.trim().to_string();
    let query = trimmed.to_lowercase();
    let path_query = looks_like_path(&trimmed);
    if query.is_empty() || path_query {
        cancel_search(tab);
        tab.search_results_query = None;
        tab.search_truncated = false;
        if let Some(saved) = tab.folder_entries.take() {
            tab.entries = saved;
        }
    } else if tab.search_results_query.as_deref() == Some(trimmed.as_str()) {
        // The recursive worker produced this list; keep it while it matches.
    } else {
        cancel_search(tab);
        tab.search_results_query = None;
        tab.search_truncated = false;
        if let Some(saved) = tab.folder_entries.take() {
            tab.entries = saved;
        }
        tab.search_due = Some(Instant::now() + Duration::from_millis(120));
    }
    let showing_search =
        !query.is_empty() && tab.search_results_query.as_deref() == Some(trimmed.as_str());
    tab.shown = tab
        .entries
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| {
            let hidden_ok = prefs.hidden || !entry.name.starts_with('.');
            let query_ok = query.is_empty()
                || showing_search
                || entry.name.to_lowercase().contains(&query);
            let chooser_ok = if entry.folder {
                true
            } else if dirs_only {
                false
            } else {
                filter.is_none_or(|f| f.matches_name(&entry.name))
            };
            (hidden_ok && query_ok && chooser_ok).then_some(index)
        })
        .collect();
    sort_shown(
        &mut tab.shown,
        &tab.entries,
        prefs.sort_key,
        prefs.sort_desc,
    );
    tab.selected.clear();
    tab.focus = None;
    tab.anchor = None;
    tab.scroll_y = 0.0;
    tab.scroll_target = 0.0;
    tab.scroll_anim = None;
    tab.pad_velocity = 0.0;
    tab.coasting = false;
}

pub fn poll_search(tab: &mut Tab, prefs: &FilesPrefs) -> bool {
    if let Some(due) = tab.search_due {
        if Instant::now() >= due {
            tab.search_due = None;
            let query = tab.query.trim().to_string();
            if !query.is_empty() && !looks_like_path(&query) {
                cancel_search(tab);
                let cancel = Arc::new(AtomicBool::new(false));
                let (sender, receiver) = std::sync::mpsc::channel();
                let root = tab.path().to_path_buf();
                let worker_query = query.clone();
                let worker_cancel = Arc::clone(&cancel);
                let show_hidden = prefs.hidden;
                if atomical::spawn_named("bwliss-files-search", move || {
                    let result =
                        ops::search_folder_worker(&root, &worker_query, show_hidden, &worker_cancel);
                    let _ = sender.send(result);
                })
                .is_ok()
                {
                    tab.search_job = Some(SearchJob {
                        query,
                        cancel,
                        receiver,
                    });
                }
            }
        }
    }
    let result = match tab.search_job.as_ref().map(|job| job.receiver.try_recv()) {
        Some(Ok(result)) => Some(result),
        Some(Err(TryRecvError::Disconnected)) => {
            tab.search_job = None;
            return true;
        }
        _ => None,
    };
    let Some(result) = result else {
        return false;
    };
    let Some(job) = tab.search_job.take() else {
        return false;
    };
    if job.query != tab.query.trim() || looks_like_path(&tab.query) {
        return false;
    }
    if job.cancel.load(Ordering::Relaxed) {
        return false;
    }
    if tab.folder_entries.is_none() {
        tab.folder_entries = Some(std::mem::take(&mut tab.entries));
    }
    tab.entries = result.entries;
    tab.search_results_query = Some(job.query);
    tab.search_truncated = result.truncated;
    apply_filter(tab, prefs);
    true
}

pub fn tab_loading_visible(tab: &Tab) -> bool {
    tab.pending.is_some()
        && tab
            .loading_since
            .is_some_and(|since| since.elapsed() >= Duration::from_millis(500))
}

pub fn poll_tab(tab: &mut Tab, prefs: &FilesPrefs) -> bool {
    let Some(receiver) = &tab.pending else {
        return false;
    };
    match receiver.try_recv() {
        Err(TryRecvError::Empty) => false,
        result => {
            tab.pending = None;
            tab.loading_since = None;
            match result {
                Ok(load) => {
                    if let Some(free) = load.free_bytes {
                        tab.free_bytes = Some(free);
                    }
                    match load.entries {
                        Ok(entries) => {
                            let soft = tab.soft_reload;
                            tab.soft_reload = false;
                            cancel_search(tab);
                            tab.folder_entries = None;
                            tab.search_results_query = None;
                            tab.search_truncated = false;
                            tab.entries = entries;
                            tab.error = None;
                            tab.as_admin = load.as_admin;
                            if !soft {
                                tab.view_fade = 0.0;
                            }
                            apply_filter(tab, prefs);
                            tab.selected.retain(|&idx| idx < tab.shown.len());
                            if tab.focus.is_some_and(|idx| idx >= tab.shown.len()) {
                                tab.focus = tab.shown.len().checked_sub(1);
                            }
                            if tab.anchor.is_some_and(|idx| idx >= tab.shown.len()) {
                                tab.anchor = tab.focus;
                            }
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
                        Err(err) => {
                            tab.free_bytes = None;
                            tab.as_admin = false;
                            tab.error = Some(err);
                        }
                    }
                }
                Err(_) => {
                    tab.error = Some(FolderError::Other("Directory reader stopped".into()));
                }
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
    fn motion_scaling_stretches_rates_and_snaps_when_reduced() {

        assert_eq!(motion_dt(0.016, 1.0, false), 0.016);

        assert!((motion_dt(0.016, 2.0, false) - 0.008).abs() < 1e-9);
        assert!((motion_dt(0.016, 0.5, false) - 0.032).abs() < 1e-9);

        for (scale, reduced) in [
            (0.0, false),
            (0.01, false),
            (-1.0, false),
            (f32::NAN, false),
            (1.0, true),
        ] {
            assert!(
                motion_snap(scale, reduced),
                "scale={scale} reduced={reduced}"
            );
            assert_eq!(motion_dt(0.016, scale, reduced), f32::INFINITY);
            assert_eq!(scroll_duration(0.16, scale, reduced), 0.0);

            assert_eq!(
                approach(0.0, 1.0, motion_dt(0.016, scale, reduced), 20.0),
                1.0
            );
        }
        assert!(!motion_snap(0.5, false));
        assert!(!motion_snap(2.0, false));

        assert!((scroll_duration(0.16, 2.0, false) - 0.32).abs() < 1e-9);
        assert!((scroll_duration(0.16, 0.5, false) - 0.08).abs() < 1e-9);
        assert!((scroll_duration(0.16, 1.0, false) - 0.16).abs() < 1e-9);
    }

    #[test]
    fn corner_scale_step_is_monotonic_motion_scaled_and_settles() {

        let mut value = 0.0;
        for _ in 0..30 {
            let next = step_corner_scale(value, 1.5, 0.016, 1.0, false);
            assert!(next >= value && next <= 1.5);
            value = next;
        }
        assert!(value > 1.4 && value < 1.5);
        for _ in 0..300 {
            value = step_corner_scale(value, 1.5, 0.016, 1.0, false);
        }
        assert_eq!(value, 1.5);

        let slow = step_corner_scale(0.0, 1.0, 0.016, 2.0, false);
        let normal = step_corner_scale(0.0, 1.0, 0.016, 1.0, false);
        let fast = step_corner_scale(0.0, 1.0, 0.016, 0.5, false);
        assert!(slow < normal && normal < fast);

        assert_eq!(step_corner_scale(0.2, 1.3, 0.016, 1.0, true), 1.3);
        assert_eq!(step_corner_scale(0.2, 1.3, 0.016, 0.0, false), 1.3);

        assert_eq!(step_corner_scale(1.0, 1.0, 0.016, 2.0, false), 1.0);
    }

    #[test]
    fn sidebar_sections_share_animated_body_heights_and_snap() {
        let row_h = 42.0;
        let gap = 6.0;
        let empty_h = 26.0;
        assert_eq!(sidebar_section_full_height(3, row_h, gap, empty_h), 132.0);
        assert_eq!(sidebar_section_full_height(0, row_h, gap, empty_h), 26.0);

        let mut tween = FoldTween::new(true);
        assert_eq!(
            sidebar_section_body_height(3, row_h, gap, empty_h, &tween),
            132.0
        );
        tween.set_open(false);
        let mut prev = sidebar_section_body_height(3, row_h, gap, empty_h, &tween);
        for _ in 0..60 {
            tween.advance(1.0 / 60.0);
            let h = sidebar_section_body_height(3, row_h, gap, empty_h, &tween);
            assert!(h <= prev && h >= 0.0, "{prev} -> {h}");
            prev = h;
        }
        assert_eq!(prev, 0.0);

        tween.toggle();
        tween.advance(0.1);
        let mid = sidebar_section_body_height(3, row_h, gap, empty_h, &tween);
        assert!(mid > 0.0 && mid < 132.0);
        tween.toggle();
        assert_eq!(
            sidebar_section_body_height(3, row_h, gap, empty_h, &tween),
            mid
        );

        let mut reduced = FoldTween::new(false);
        reduced.reduced_motion = true;
        reduced.toggle();
        assert_eq!(
            sidebar_section_body_height(3, row_h, gap, empty_h, &reduced),
            132.0
        );
        assert_eq!(
            sidebar_section_body_height(0, row_h, gap, empty_h, &reduced),
            26.0
        );
    }

    #[test]
    fn filter_sort_and_selection_helpers() {
        let root =
            std::env::temp_dir().join(format!("bwliss-files-view-sort-{}", std::process::id()));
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

    #[test]
    fn chooser_filter_keeps_folders_and_respects_dirs_only() {
        let root = std::env::temp_dir()
            .join(format!("bwliss-files-view-chooser-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(root.join("photo.png"), b"png").unwrap();
        fs::write(root.join("notes.txt"), b"txt").unwrap();
        let entries = read_folder(&root).unwrap();
        let mut tab = Tab::new(root.clone());
        tab.entries = entries;
        let prefs = FilesPrefs::default();
        let images = crate::chooser::ChooserFilter {
            label: "Images".into(),
            patterns: vec!["*.png".into()],
        };

        apply_filter_with_chooser(&mut tab, &prefs, Some(&images), false);
        let names: Vec<&str> = tab
            .shown
            .iter()
            .map(|&idx| tab.entries[idx].name.as_str())
            .collect();
        assert_eq!(names, vec!["sub", "photo.png"]);

        apply_filter_with_chooser(&mut tab, &prefs, Some(&images), true);
        let dirs: Vec<&str> = tab
            .shown
            .iter()
            .map(|&idx| tab.entries[idx].name.as_str())
            .collect();
        assert_eq!(dirs, vec!["sub"]);

        fs::remove_dir_all(&root).unwrap();
    }
}
