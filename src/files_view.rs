use viewkit::theme::component_metrics::browser as ui_size;
use viewkit::theme::SpacingTokens as UiSpacing;
mod standard_ui;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::batch::Batch as Operation;
use crate::browser::{Browser, EntryKind, FileEntry, ViewMode};
use crate::file_association::{self, Handler as AssociationHandler};
use crate::file_clipboard;
use crate::folder_tree::FolderTree;
use crate::operations::{Collision, Kind};
use crate::sidebar::SidebarBookmarks;
use appcore::localization::Language;
use appcore::task::{TaskContext, TaskResult, TaskScope, TaskSlot};
use viewkit::components::{
    Button, ButtonSize, ButtonStyle, Icon, IconName, Image, NavigationSplitView, SidebarResizeState,
    SidebarWidth, Svg, Text,
};
use viewkit::draw_command::DrawCommand;
use viewkit::event::{ContextMenuItem, ContextMenuRequest, EventContext, EventResult, ViewEvent};
use viewkit::geometry::{Point, Rect, Size};
use viewkit::platform::{Key, PointerButton};
use viewkit::prelude::{
    EmptyView, ImageContentMode, ImageData, InputMode, InteractionMetrics, State, SvgData,
    WindowEnvironment,
};
use viewkit::theme::Theme;
use viewkit::typography::{TextAlignment, TextRole};
use viewkit::view::{Constraints, MeasureContext, PaintContext, View};

const FOLDER_SVG: &[u8] = include_bytes!("../resources/icons/folder.svg");
const FILE_SVG: &[u8] = include_bytes!("../resources/icons/file.svg");
const APPLICATION_SVG: &[u8] = include_bytes!("../resources/icons/application.svg");

const DOUBLE_CLICK: Duration = Duration::from_millis(500);
#[derive(Clone, Copy, Debug)]
struct GridInsets {
    top: f32,
    bottom: f32,
    side: f32,
    label: f32,
    artwork: f32,
    artwork_top: f32,
}

impl GridInsets {
    fn new(theme: &Theme) -> Self {
        Self {
            top: theme.spacing.large,
            bottom: theme.spacing.medium,
            side: theme.spacing.extra_large,
            label: theme.spacing.medium / 2.0,
            artwork: theme.layout.avatar_size * 2.0,
            artwork_top: theme.spacing.small,
        }
    }

    fn label_top(self) -> f32 {
        self.artwork_top + self.artwork + self.label
    }
}

const CONTEXT_COMMAND_OPEN: u32 = 1;
const CONTEXT_COMMAND_RELOAD: u32 = 2;
const CONTEXT_COMMAND_NEW_FOLDER: u32 = 3;
const CONTEXT_COMMAND_RENAME: u32 = 4;
const CONTEXT_COMMAND_DELETE: u32 = 5;
const CONTEXT_COMMAND_CONFIRM_DELETE: u32 = 6;
const CONTEXT_COMMAND_CANCEL_DELETE: u32 = 7;
const CONTEXT_COMMAND_ADD_TO_SIDEBAR: u32 = 8;
const CONTEXT_COMMAND_REMOVE_FROM_SIDEBAR: u32 = 9;
const CONTEXT_COMMAND_OPEN_WITH: u32 = 10;
const CONTEXT_COMMAND_SET_DEFAULT: u32 = 11;
const CONTEXT_COMMAND_COPY: u32 = 12;
const CONTEXT_COMMAND_CUT: u32 = 13;
const CONTEXT_COMMAND_PASTE: u32 = 14;
const CONTEXT_COMMAND_PREVIEW: u32 = 15;
const CONTEXT_COMMAND_OPEN_WITH_FIRST_HANDLER: u32 = 1_000;
const CONTEXT_COMMAND_SET_DEFAULT_FIRST_HANDLER: u32 = 2_000;

const DEFAULT_SIDEBAR_DIRECTORIES: [(&str, &str); 6] = [
    ("Desktop", "デスクトップ"),
    ("Documents", "書類"),
    ("Downloads", "ダウンロード"),
    ("Movies", "ムービー"),
    ("Music", "ミュージック"),
    ("Pictures", "ピクチャ"),
];

#[derive(Clone, Copy)]
enum SidebarIcon {
    Application,
    Folder,
    File,
}

#[derive(Clone)]
struct SidebarItem {
    label: String,
    path: PathBuf,
    icon: SidebarIcon,
}

impl SidebarItem {
    fn new(label: impl Into<String>, path: PathBuf, icon: SidebarIcon) -> Self {
        Self {
            label: label.into(),
            path,
            icon,
        }
    }
}

struct FileIcons {
    application: Option<SvgData>,
    folder: Option<SvgData>,
    file: Option<SvgData>,
    documents: State<BTreeMap<String, ImageData>>,
    document_tasks: Option<TaskScope>,
    document_load: TaskSlot,
    thumbnails: crate::thumbnails::Thumbnails,
}

impl FileIcons {
    fn new() -> Self {
        Self {
            application: SvgData::decode(APPLICATION_SVG).ok(),
            folder: SvgData::decode(FOLDER_SVG).ok(),
            file: SvgData::decode(FILE_SVG).ok(),
            documents: State::new(BTreeMap::new()),
            document_tasks: None,
            document_load: TaskSlot::new(),
            thumbnails: crate::thumbnails::Thumbnails::new(),
        }
    }

    fn refresh_documents(&mut self, entries: Vec<&FileEntry>) {
        self.document_load = TaskSlot::new();
        self.documents.set(BTreeMap::new());
        self.thumbnails.invalidate();

        let extensions = entries.into_iter()
            .filter(|entry| !entry.is_directory())
            .filter_map(|entry| entry.path.extension().and_then(|value| value.to_str()))
            .map(str::to_ascii_lowercase)
            .collect::<BTreeSet<_>>();
        if extensions.is_empty() {
            return;
        }
        if self.document_tasks.is_none() {
            self.document_tasks = TaskScope::new().ok();
        }
        let Some(tasks) = &self.document_tasks else {
            return;
        };
        let documents = self.documents.clone();
        let _ = self.document_load.spawn(
            tasks,
            move |task| load_default_document_icons(extensions, task),
            move |result| {
                if let Ok(images) = result {
                    documents.set(images);
                }
            },
        );
    }

    fn document(&self, entry: &FileEntry) -> Option<ImageData> {
        if let Some(image) = self.thumbnails.image(&entry.path) {
            return Some(image);
        }
        let extension = entry
            .path
            .extension()
            .and_then(|extension| extension.to_str())?
            .to_ascii_lowercase();
        self.documents.with(|images| images.get(&extension).cloned())
    }

    fn entry(&self, entry: &FileEntry) -> Option<&SvgData> {
        if uses_application_icon(entry) {
            return self.application.as_ref();
        }
        match entry.kind {
            EntryKind::Directory => self.folder.as_ref(),
            EntryKind::Application => self.application.as_ref(),
            EntryKind::Image | EntryKind::Archive | EntryKind::Document | EntryKind::File => {
                self.file.as_ref()
            }
        }
    }

    fn sidebar(&self, icon: SidebarIcon) -> Option<&SvgData> {
        match icon {
            SidebarIcon::Application => self.application.as_ref(),
            SidebarIcon::Folder => self.folder.as_ref(),
            SidebarIcon::File => self.file.as_ref(),
        }
    }
}

fn uses_application_icon(entry: &FileEntry) -> bool {
    entry.kind == EntryKind::Application || entry.path == Path::new("/applications")
}

fn load_default_document_icons(
    extensions: BTreeSet<String>,
    task: TaskContext,
) -> TaskResult<BTreeMap<String, ImageData>, Infallible> {
    use appcore::document::{AssociationRoles, DocumentIconFormat, DocumentIconResolver};

    task.check_cancelled()?;
    let Ok(resolver) = DocumentIconResolver::new() else {
        return Ok(BTreeMap::new());
    };
    let mut decoded = BTreeMap::<(String, String), ImageData>::new();
    let mut icons = BTreeMap::new();
    for extension in extensions.into_iter().take(256) {
        task.check_cancelled()?;
        let probe = PathBuf::from(format!("document.{extension}"));
        let Ok(Some(icon)) = resolver.resolve(
            &extension,
            file_association::content_type(&probe),
            AssociationRoles::VIEW,
        ) else {
            continue;
        };
        let key = (icon.bundle_id.clone(), icon.resource.clone());
        let image = decoded.get(&key).cloned().or_else(|| {
            let image = match icon.format {
                DocumentIconFormat::Svg => SvgData::decode(icon.data())
                    .ok()
                    .filter(|svg| svg.width() <= 1024. && svg.height() <= 1024.)
                    .and_then(|svg| ImageData::from_svg(&svg, 72, 72).ok()),
                DocumentIconFormat::Png => ImageData::decode(icon.data()).ok(),
            }?;
            decoded.insert(key, image.clone());
            Some(image)
        });
        if let Some(image) = image {
            icons.insert(extension, image);
        }
    }
    Ok(icons)
}

fn is_default_sidebar_path(home: &Path, path: &Path) -> bool {
    DEFAULT_SIDEBAR_DIRECTORIES
        .iter()
        .any(|(name, _)| home.join(name) == path)
}

fn sidebar_items(home: &Path, bookmarks: &SidebarBookmarks, language: Language) -> Vec<SidebarItem> {
    let mut items = DEFAULT_SIDEBAR_DIRECTORIES
        .iter()
        .filter(|(name, _)| !bookmarks.hides_default(&home.join(name)))
        .map(|(name, japanese)| SidebarItem::new(language.text(name, japanese), home.join(name), SidebarIcon::Folder))
        .collect::<Vec<_>>();
    for path in bookmarks.paths() {
        if items.iter().any(|item| item.path == *path) {
            continue;
        }
        let label = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| path.display().to_string());
        let icon = if path.is_dir() {
            if path.file_name().is_some_and(|name| {
                name.to_string_lossy()
                    .to_ascii_lowercase()
                    .ends_with(".app")
            }) {
                SidebarIcon::Application
            } else {
                SidebarIcon::Folder
            }
        } else {
            SidebarIcon::File
        };
        items.push(SidebarItem::new(label, path.clone(), icon));
    }
    items
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum HitTarget {
    Back,
    Forward,
    ListMode,
    GridMode,
    Sidebar(usize),
    TreeExpand(usize),
    TreeNavigate(usize),
    Entry(usize),
    Content,
}

struct FilesState {
    language: Language,
    controls: standard_ui::Controls,
    browser: Browser,
    home_directory: PathBuf,
    sidebar_items: Vec<SidebarItem>,
    sidebar_bookmarks: SidebarBookmarks,
    folder_tree: FolderTree,
    sidebar_scroll: f32,
    icons: FileIcons,
    scroll: f32,
    path_focused: bool,
    path_input: String,
    search_focused: bool,
    last_click: Option<(PathBuf, Instant)>,
    next_context_request: u64,
    active_context_request: Option<u64>,
    context_anchor: Point,
    context_sidebar_path: Option<PathBuf>,
    name_edit: Option<NameEdit>,
    pending_delete: Option<Vec<PathBuf>>,
    modifiers: viewkit::platform::KeyModifiers,
    activation_modifiers: viewkit::platform::KeyModifiers,
    operation_summary: Option<String>,
    operation: Option<Operation>,
    open_with_path: Option<PathBuf>,
    open_with_handlers: Vec<AssociationHandler>,
    file_acceptance: Option<Rc<dyn Fn(&Path) -> bool>>,
    file_activation: Option<Rc<dyn Fn(&Path) -> Result<(), String>>>,
}

#[derive(Clone)]
struct NameEdit {
    input: viewkit::prelude::TextFieldInteractionState,
    path: PathBuf,
    value: String,
}

fn refresh_document_icons(state: &mut FilesState) {
    state.icons.refresh_documents(state.browser.entries());
}

#[derive(Clone)]
pub(crate) struct FilesView {
    state: Rc<RefCell<FilesState>>,
    sidebar_resize: (SidebarResizeState, &'static str),
    quick_look: Rc<RefCell<crate::quick_look::QuickLook>>,
    operation_action: Rc<Cell<Option<OperationAction>>>,
    operation_buttons: Rc<Vec<Button>>,
}

#[derive(Clone, Copy)]
enum OperationAction {
    Cancel,
    Replace,
    KeepBoth,
    Skip,
    ReplaceAll,
    SkipAll,
}

impl FilesView {
    pub(crate) fn language(&self) -> Language {
        self.state.borrow().language
    }

    pub(crate) fn new() -> Self {
        let initial_directory = std::env::var_os("MOCHIOS_PREVIEW_ROOT")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
            .filter(|path| path.is_dir())
            .unwrap_or_else(|| PathBuf::from("/"));
        Self::new_with_activation(initial_directory, Language::current(), None, None)
    }

    pub(crate) fn new_picker(
        initial_directory: impl Into<PathBuf>,
        language: Language,
        file_acceptance: impl Fn(&Path) -> bool + 'static,
        file_activation: impl Fn(&Path) -> Result<(), String> + 'static,
    ) -> Self {
        Self::new_with_activation(
            initial_directory.into(),
            language,
            Some(Rc::new(file_acceptance)),
            Some(Rc::new(file_activation)),
        )
    }

    fn new_with_activation(
        initial_directory: PathBuf,
        language: Language,
        file_acceptance: Option<Rc<dyn Fn(&Path) -> bool>>,
        file_activation: Option<Rc<dyn Fn(&Path) -> Result<(), String>>>,
    ) -> Self {
        let browser = Browser::new(initial_directory);
        let home = std::env::var_os("MOCHIOS_PREVIEW_ROOT")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
            .filter(|path| path.is_dir())
            .unwrap_or_else(|| browser.current_dir().to_path_buf());
        let mut icons = FileIcons::new();
        icons.refresh_documents(browser.entries());
        let sidebar_bookmarks = SidebarBookmarks::load();
        let sidebar_items = sidebar_items(&home, &sidebar_bookmarks, language);
        let folder_tree = FolderTree::new(browser.root_directory().to_path_buf());
        let operation_action = Rc::new(Cell::new(None));
        let operation_buttons = [
            (language.text("Cancel", "キャンセル"), OperationAction::Cancel),
            (language.text("Replace", "置き換える"), OperationAction::Replace),
            (language.text("Keep Both", "両方を残す"), OperationAction::KeepBoth),
            (language.text("Skip", "スキップ"), OperationAction::Skip),
            (language.text("Replace All", "すべて置き換える"), OperationAction::ReplaceAll),
            (language.text("Skip All", "すべてスキップ"), OperationAction::SkipAll),
        ]
        .into_iter()
        .map(|(label, action)| {
            let pending = operation_action.clone();
            Button::new(label)
                .size(ButtonSize::Small)
                .style(ButtonStyle::Standard)
                .on_click(move || pending.set(Some(action)))
        })
        .collect();
        Self {
            sidebar_resize: (SidebarResizeState::default(), language.text("Sidebar", "サイドバー")),
            quick_look: Rc::new(RefCell::new(crate::quick_look::QuickLook::new())),
            operation_action,
            operation_buttons: Rc::new(operation_buttons),
            state: Rc::new(RefCell::new(FilesState {
                language,
                controls: standard_ui::Controls::new(),
                browser,
                home_directory: home,
                sidebar_items,
                sidebar_bookmarks,
                folder_tree,
                sidebar_scroll: 0.0,
                icons,
                scroll: 0.0,
                path_focused: false,
                path_input: String::new(),
                search_focused: false,
                last_click: None,
                next_context_request: 0,
                active_context_request: None,
                context_anchor: Point::new(0.0, 0.0),
                context_sidebar_path: None,
                name_edit: None,
                pending_delete: None,
                modifiers: Default::default(),
                activation_modifiers: Default::default(),
                operation_summary: None,
                operation: None,
                open_with_path: None,
                open_with_handlers: Vec::new(),
                file_acceptance,
                file_activation,
            })),
        }
    }

    pub(crate) fn current_directory(&self) -> PathBuf {
        self.state.borrow().browser.current_dir().to_path_buf()
    }

    pub(crate) fn report_error(&self, message: impl Into<String>) {
        self.state.borrow_mut().browser.report_error(message);
    }

    pub(crate) fn can_activate_selected(&self) -> bool {
        let state = self.state.borrow();
        state.browser.selected_visible_entry()
            .is_some_and(|entry| Self::can_open_entry(&state, entry))
    }

    pub(crate) fn activate_selected(&self) -> bool {
        Self::open_selected(&mut self.state.borrow_mut())
    }

    fn navigate(state: &mut FilesState, path: impl Into<PathBuf>) -> bool {
        if state.browser.navigate(path) {
            refresh_document_icons(state);
            state.scroll = 0.0;
            state.last_click = None;
            return true;
        }
        false
    }

    fn activate_entry(state: &mut FilesState, index: usize, touch: bool) -> bool {
        let Some(entry) = state.browser.entries().get(index).cloned().cloned() else {
            return false;
        };

        if state.file_activation.is_none()
            && (state.activation_modifiers.shortcut() || state.activation_modifiers.shift())
        {
            state.browser.select_modified(
                entry.path,
                state.activation_modifiers.shortcut(),
                state.activation_modifiers.shift(),
            );
            state.last_click = None;
            return true;
        }
        state.browser.select(entry.path.clone());
        let now = Instant::now();
        let is_double_click = state.last_click.as_ref().is_some_and(|(path, clicked_at)| {
            path == &entry.path && now.saturating_duration_since(*clicked_at) <= DOUBLE_CLICK
        });
        state.last_click = Some((entry.path.clone(), now));
        if is_double_click || (touch && (entry.is_directory() || state.file_activation.is_none())) {
            return Self::open_path(state, &entry);
        }
        true
    }

    fn can_open_entry(state: &FilesState, entry: &FileEntry) -> bool {
        entry.is_directory()
            || state.file_acceptance.as_ref().is_none_or(|accepts| accepts(&entry.path))
    }

    fn open_path(state: &mut FilesState, entry: &FileEntry) -> bool {
        if entry.is_directory() {
            return Self::navigate(state, entry.path.clone());
        }
        if !Self::can_open_entry(state, entry) {
            state.browser.report_error(state.language.text(
                "This file type is not allowed",
                "このファイル形式は開けません。",
            ));
            return true;
        }
        if let Some(activate) = state.file_activation.clone() {
            match activate(&entry.path) {
                Ok(()) => state.browser.clear_error(),
                Err(error) => state.browser.report_error(error),
            }
            return true;
        }
        match file_association::open(&entry.path, None) {
            Ok(()) => {
                state.browser.clear_error();
                true
            }
            Err(error) => {
                state.browser.report_error(error);
                true
            }
        }
    }

    fn open_selected(state: &mut FilesState) -> bool {
        let Some(entry) = state.browser.selected_visible_entry().cloned() else {
            return false;
        };
        Self::open_path(state, &entry)
    }

    fn activate_sidebar_item(state: &mut FilesState, index: usize) -> bool {
        let Some(path) = state.sidebar_items.get(index).map(|item| item.path.clone()) else {
            return false;
        };
        if path.is_dir() || is_default_sidebar_path(&state.home_directory, &path) {
            return Self::navigate(state, path);
        }
        if !path.is_file() {
            state
                .browser
                .report_error(format!("Cannot open {}", path.display()));
            return false;
        }
        let Some(parent) = path.parent().map(Path::to_path_buf) else {
            return false;
        };
        if !Self::navigate(state, parent) {
            return false;
        }
        state.browser.select(path);
        true
    }

    fn add_selected_to_sidebar(state: &mut FilesState) -> bool {
        let Some(path) = state.browser.selected().map(Path::to_path_buf) else {
            return false;
        };
        if state.sidebar_items.iter().any(|item| item.path == path) {
            return false;
        }
        let mut updated = state.sidebar_bookmarks.clone();
        let restored_default =
            is_default_sidebar_path(&state.home_directory, &path) && updated.restore_default(&path);
        if !restored_default && !updated.add(path) {
            return false;
        }
        if let Err(error) = updated.save() {
            eprintln!("Files: failed to save sidebar bookmarks: {error}");
            state
                .browser
                .report_error(format!("Cannot save sidebar: {error}"));
            return false;
        }
        state.sidebar_bookmarks = updated;
        state.sidebar_items = sidebar_items(&state.home_directory, &state.sidebar_bookmarks, state.language);
        state.browser.clear_error();
        true
    }

    fn remove_context_item_from_sidebar(state: &mut FilesState) -> bool {
        let Some(path) = state.context_sidebar_path.take() else {
            return false;
        };
        let mut updated = state.sidebar_bookmarks.clone();
        let removed = if is_default_sidebar_path(&state.home_directory, &path) {
            updated.hide_default(path.clone())
        } else {
            updated.remove(&path)
        };
        if !removed {
            return false;
        }
        if let Err(error) = updated.save() {
            eprintln!("Files: failed to save sidebar bookmarks: {error}");
            state
                .browser
                .report_error(format!("Cannot save sidebar: {error}"));
            return false;
        }
        state.sidebar_bookmarks = updated;
        state.sidebar_items = sidebar_items(&state.home_directory, &state.sidebar_bookmarks, state.language);
        state.browser.clear_error();
        true
    }

    fn apply_target(state: &mut FilesState, layout: &Layout, target: Option<HitTarget>) -> bool {
        match target {
            Some(HitTarget::Back) => {
                let changed = state.browser.go_back();
                if changed {
                    refresh_document_icons(state);
                    state.last_click = None;
                }
                state.scroll = 0.0;
                changed
            }
            Some(HitTarget::Forward) => {
                let changed = state.browser.go_forward();
                if changed {
                    refresh_document_icons(state);
                    state.last_click = None;
                }
                state.scroll = 0.0;
                changed
            }
            Some(HitTarget::ListMode) => {
                state.browser.set_view_mode(ViewMode::List);
                state.scroll = 0.0;
                true
            }
            Some(HitTarget::GridMode) => {
                state.browser.set_view_mode(ViewMode::Grid);
                state.scroll = 0.0;
                true
            }
            Some(HitTarget::Sidebar(index)) => Self::activate_sidebar_item(state, index),
            Some(HitTarget::TreeExpand(index)) => {
                if let Some(row) = state.folder_tree.rows().get(index) {
                    let path = row.path.clone();
                    if let Err(error) = state.folder_tree.toggle(&path) {
                        state
                            .browser
                            .report_error(format!("Cannot expand folder: {error}"));
                    }
                    state.sidebar_scroll = state
                        .sidebar_scroll
                        .min(maximum_sidebar_scroll(layout, state));
                }
                true
            }
            Some(HitTarget::TreeNavigate(index)) => state
                .folder_tree
                .rows()
                .get(index)
                .map(|row| row.path.clone())
                .is_some_and(|path| Self::navigate(state, path)),
            Some(HitTarget::Entry(index)) => {
                Self::activate_entry(state, index, layout.input == InputMode::Touch)
            }
            Some(HitTarget::Content) => {
                state.browser.clear_selection();
                state.last_click = None;
                true
            }
            None => true,
        }
    }

    fn begin_rename(state: &mut FilesState, path: PathBuf, name: String) {
        state.browser.select(path.clone());
        let input = viewkit::prelude::TextFieldInteractionState::new();
        input.set_value(name.clone());
        input.set_selection(0..name.len());
        input.set_focused(true);
        state.name_edit = Some(NameEdit {
            input,
            path,
            value: name,
        });
        state.path_focused = false;
        state.search_focused = false;
    }

    fn commit_name_edit(state: &mut FilesState) -> bool {
        let Some(edit) = state.name_edit.take() else {
            return true;
        };
        state.browser.select(edit.path.clone());
        if state.browser.rename_selected(&edit.value) {
            true
        } else {
            state.name_edit = Some(edit);
            false
        }
    }

    fn confirm_delete(
        state: &mut FilesState,
        position: Point,
        context: &mut EventContext<'_>,
    ) -> bool {
        let paths = state.browser.selected_paths();
        if paths.is_empty() || state.operation.is_some() {
            return false;
        }
        let label = if paths.len() == 1 {
            format!(
                "Permanently Delete \"{}\"",
                paths[0].file_name().unwrap_or_default().to_string_lossy()
            )
        } else {
            format!("Permanently Delete {} Items", paths.len())
        };
        state.pending_delete = Some(paths);
        Self::show_context_menu(
            state,
            position,
            vec![
                ContextMenuItem {
                    command_id: CONTEXT_COMMAND_CONFIRM_DELETE,
                    label,
                    enabled: true,
                    checked: false,
                    destructive: true,
                    separator: false,
                },
                ContextMenuItem {
                    command_id: CONTEXT_COMMAND_CANCEL_DELETE,
                    label: "Cancel".into(),
                    enabled: true,
                    checked: false,
                    destructive: false,
                    separator: false,
                },
            ],
            context,
        );
        true
    }

    fn clipboard_selection(state: &mut FilesState, kind: Kind) -> bool {
        let paths = state.browser.selected_paths();
        if !paths.is_empty() {
            if let Err(error) = file_clipboard::set_many(kind, &paths) {
                state.browser.report_error(error);
            }
        }
        true
    }

    fn start_operation(state: &mut FilesState, kind: Kind, source: PathBuf) -> bool {
        Self::start_operations(state, kind, vec![source])
    }
    fn start_operations(state: &mut FilesState, kind: Kind, sources: Vec<PathBuf>) -> bool {
        if state.operation.is_some() || !Self::commit_name_edit(state) {
            return false;
        }
        let root = state.browser.root_directory();
        if sources.len() > 1024 {
            state
                .browser
                .report_error("Select up to 1024 items per batch");
            return true;
        }
        if sources.is_empty() {
            return false;
        }
        if sources.iter().any(|source| {
            source.file_name().is_none()
                || !source
                    .parent()
                    .and_then(|path| std::fs::canonicalize(path).ok())
                    .is_some_and(|parent| parent.starts_with(root))
        }) {
            state
                .browser
                .report_error("An item is outside the available filesystem");
            return true;
        }
        match Operation::new_many(kind, sources, state.browser.current_dir()) {
            Ok(operation) => {
                state.operation_summary = None;
                state.operation = Some(operation);
            }
            Err(error) => state.browser.report_error(error.to_string()),
        }
        true
    }
    fn paste(state: &mut FilesState) -> bool {
        if let Some((kind, sources)) = file_clipboard::get() {
            Self::start_operations(state, kind, sources)
        } else {
            false
        }
    }

    fn layout(
        &self, bounds: Rect, environment: WindowEnvironment, theme: &Theme, font_scale: f32,
    ) -> Layout {
        Layout::with_sidebar(bounds, environment, theme, self.sidebar_resize.clone(), font_scale)
    }

    fn operation_frame(bounds: Rect, content: Rect) -> Rect {
        let compact = content.size.width < ui_size::COMPACT_WIDTH;
        let width = if compact {
            (bounds.size.width - UiSpacing::DEFAULT.double_extra_large).max(0.)
        } else {
            content.size.width
        };
        let height = if compact { ui_size::COMPACT_HEIGHT } else { ui_size::REGULAR_HEIGHT };
        Rect::new(
            if compact {
                bounds.origin.x + UiSpacing::DEFAULT.large
            } else {
                content.origin.x
            },
            (bounds.origin.y + bounds.size.height - height).max(content.origin.y),
            width,
            height.min(content.size.height),
        )
    }
    fn operation_button(frame: Rect, index: usize) -> Rect {
        let columns = if frame.size.width < ui_size::COMPACT_WIDTH { 2 } else { 3 };
        let width = ((frame.size.width - UiSpacing::DEFAULT.double_extra_large) / columns as f32 - UiSpacing::DEFAULT.small).clamp(0., ui_size::ACTION_WIDTH);
        Rect::new(
            frame.origin.x + UiSpacing::DEFAULT.large + (index % columns) as f32 * (width + UiSpacing::DEFAULT.small),
            frame.origin.y + ui_size::ACTION_TOP + (index / columns) as f32 * ui_size::ACTION_PITCH,
            width,
            ui_size::ACTION_HEIGHT,
        )
    }

    fn advance_operation(&self) {
        let mut state = self.state.borrow_mut();
        let Some(operation) = state.operation.as_mut() else {
            return;
        };
        operation.tick();
        let result = operation.take_result();
        if let Some(result) = result {
            let operation = state.operation.take().unwrap();
            if operation.kind == Kind::Move {
                let moved: Vec<_> = result
                    .completed
                    .iter()
                    .map(|(source, _)| source.clone())
                    .collect();
                file_clipboard::clear_moved(&operation.sources, &moved);
            }
            let previous = state.browser.selected_paths();
            state.browser.reload();
            state.folder_tree = FolderTree::new(state.browser.root_directory().to_path_buf());
            refresh_document_icons(&mut state);
            let destinations: Vec<_> = result
                .completed
                .iter()
                .filter_map(|(_, destination)| destination.clone())
                .filter(|path| path.parent() == Some(state.browser.current_dir()))
                .collect();
            state.browser.select_paths(if destinations.is_empty() {
                previous
            } else {
                destinations
            });
            state.operation_summary = Some(format!(
                "{}{} of {} completed · {} skipped · {} failed{}",
                if result.cancelled {
                    "Cancelled · "
                } else {
                    ""
                },
                result.completed.len(),
                result.total,
                result.skipped,
                result.failed,
                if result.cancelled && operation.kind == Kind::Delete {
                    " · Deleted items cannot be restored"
                } else {
                    ""
                }
            ));
            if !result.errors.is_empty() {
                state.browser.report_error(
                    result
                        .errors
                        .iter()
                        .take(8)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join("\n"),
                );
            }
        }
    }

    fn show_context_menu(
        state: &mut FilesState,
        position: Point,
        items: Vec<ContextMenuItem>,
        context: &mut EventContext<'_>,
    ) {
        state.next_context_request = state.next_context_request.wrapping_add(1).max(1);
        let request_id = state.next_context_request;
        state.active_context_request = Some(request_id);
        state.context_anchor = position;
        context.show_context_menu(ContextMenuRequest {
            request_id,
            position,
            items,
        });
    }
}

impl View for FilesView {
    fn measure(&self, constraints: Constraints, _context: &mut MeasureContext<'_>) -> Size {
        constraints.constrain(constraints.maximum)
    }

    fn paint(&self, bounds: Rect, context: &mut PaintContext<'_>) {
        self.advance_operation();
        let layout = self.layout(
            bounds, context.environment(), context.theme, context.text_measurer.font_scale(),
        );
        {
            let mut state = self.state.borrow_mut();
            state.scroll = state.scroll.clamp(0.0, maximum_scroll(&layout, &state));
            state.sidebar_scroll = state
                .sidebar_scroll
                .clamp(0.0, maximum_sidebar_scroll(&layout, &state));
            let paths = standard_ui::thumbnail_paths(&layout, &state);
            state.icons.thumbnails.request(paths);
        }
        let state = self.state.borrow();

        viewkit::prelude::Surface::app().paint(bounds, context);
        paint_toolbar(&layout, &state, context);
        standard_ui::paint_split(&layout, &state, context);
        if state.operation.is_none() {
            let item_count = state.browser.entries().len();
            let selected = state.browser.selection_count();
            let mut status = match state.language {
                Language::English => {
                    let items = if item_count == 1 { "item" } else { "items" };
                    format!("{item_count} {items} · {selected} selected")
                }
                Language::Japanese => format!("{item_count}項目 · {selected}項目を選択中"),
            };
            if let Some(summary) = &state.operation_summary {
                status.push_str(" · ");
                status.push_str(summary);
            }
            Text::caption(status).single_line(true).center_visible_ink(true).paint(
                Rect::new(
                    layout.status.origin.x + UiSpacing::DEFAULT.large,
                    layout.status.origin.y,
                    (layout.status.size.width - UiSpacing::DEFAULT.double_extra_large).max(0.),
                    layout.status.size.height,
                ),
                context,
            );
        }
        if let Some(operation) = &state.operation {
            let frame = Self::operation_frame(bounds, layout.content);
            viewkit::prelude::Surface::pane().paint(frame, context);
            let message = if let Some(target) = operation.conflict() {
                format!(
                    "“{}” already exists",
                    target.file_name().unwrap_or_default().to_string_lossy()
                )
            } else {
                let label = operation.label();
                let name = operation
                    .source
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy();
                if operation.kind == Kind::Delete {
                    format!(
                        "{label} “{name}” — {} of {} completed · {} entries (permanent)",
                        operation.processed(),
                        operation.total(),
                        operation.items
                    )
                } else {
                    format!(
                        "{label} “{name}” — {} of {} completed · {}",
                        operation.processed(),
                        operation.total(),
                        crate::browser::format_size(operation.bytes)
                    )
                }
            };
            Text::label(message).single_line(true).paint(
                Rect::new(
                    frame.origin.x + UiSpacing::DEFAULT.large,
                    frame.origin.y + UiSpacing::DEFAULT.medium,
                    (frame.size.width - UiSpacing::DEFAULT.double_extra_large).max(0.0),
                    ui_size::PROMPT_HEADING,
                ),
                context,
            );
            for (index, button) in self.operation_buttons.iter().enumerate() {
                if (index == 0 && operation.cancellable())
                    || (index > 0 && operation.conflict().is_some())
                {
                    button.paint(Self::operation_button(frame, index), context);
                }
            }
            if operation.conflict().is_none() {
                context.request_redraw_at(Instant::now() + Duration::from_millis(16));
            }
        }
        self.quick_look.borrow().paint(bounds, context);
    }

    fn handle_event(
        &self,
        bounds: Rect,
        event: &ViewEvent,
        context: &mut EventContext<'_>,
    ) -> EventResult {
        match event {
            ViewEvent::ModifiersChanged { modifiers }
            | ViewEvent::KeyPressed { modifiers, .. }
            | ViewEvent::KeyReleased { modifiers, .. } => {
                self.state.borrow_mut().modifiers = *modifiers
            }
            ViewEvent::FocusChanged { focused: false } => {
                self.state.borrow_mut().modifiers = Default::default()
            }
            _ => {}
        }
        if matches!(
            event,
            ViewEvent::PointerPressed {
                button: PointerButton::Primary,
                ..
            } | ViewEvent::KeyPressed { .. }
        ) {
            let mut state = self.state.borrow_mut();
            state.activation_modifiers = state.modifiers;
        }
        let font_scale = context.measure_context().text_measurer.font_scale();
        if self.quick_look.borrow().is_open() {
            let outcome = self.quick_look.borrow_mut().handle(bounds, event, context);
            match outcome {
                crate::quick_look::Outcome::Selected(path) => {
                    let mut state = self.state.borrow_mut();
                    state.browser.context_select(path);
                    state.last_click = None;
                }
                crate::quick_look::Outcome::Open(path) => {
                    let mut state = self.state.borrow_mut();
                    state.browser.select(path);
                    Self::open_selected(&mut state);
                }
                crate::quick_look::Outcome::Closed => {
                    let mut state = self.state.borrow_mut();
                    state.last_click = None;
                    context.clear_keyboard_focus();
                    standard_ui::focus_selected(
                        &self.layout(bounds, context.environment(), context.theme(), font_scale),
                        &mut state,
                        context,
                    );
                }
                _ => {}
            }
            context.request_redraw();
            return EventResult::Consumed;
        }
        if matches!(event, ViewEvent::KeyPressed { key: Key::Space, modifiers } if !modifiers.shortcut() && !modifiers.alt())
        {
            let state = self.state.borrow();
            if state.operation.is_none()
                && state.name_edit.is_none()
                && !state.path_focused
                && !state.search_focused
            {
                let group = state.browser.selection_count() > 1;
                let paths: Vec<_> = state
                    .browser
                    .entries()
                    .iter()
                    .filter(|entry| {
                        !entry.is_directory() && (!group || state.browser.is_selected(&entry.path))
                    })
                    .map(|entry| entry.path.clone())
                    .collect();
                let selected = state
                    .browser
                    .selected()
                    .filter(|path| paths.iter().any(|entry| entry == path))
                    .map(Path::to_path_buf)
                    .or_else(|| group.then(|| paths.first().cloned()).flatten());
                if let Some(selected) = selected {
                    if self.quick_look.borrow_mut().show(paths, &selected) {
                        context.request_redraw();
                        return EventResult::Consumed;
                    }
                }
            }
        }
        let layout = self.layout(bounds, context.environment(), context.theme(), font_scale);
        if self.state.borrow().operation.is_some() {
            let frame = Self::operation_frame(bounds, layout.content);
            let (cancellable, conflict) = {
                let state = self.state.borrow();
                let operation = state.operation.as_ref().unwrap();
                (operation.cancellable(), operation.conflict().is_some())
            };
            for (index, button) in self.operation_buttons.iter().enumerate() {
                if (index == 0 && cancellable) || (index > 0 && conflict) {
                    button.handle_event(Self::operation_button(frame, index), event, context);
                }
            }
            if matches!(
                event,
                ViewEvent::KeyPressed {
                    key: Key::Escape,
                    ..
                }
            ) && cancellable
            {
                self.operation_action.set(Some(OperationAction::Cancel));
            }
            if let Some(action) = self.operation_action.take() {
                let mut state = self.state.borrow_mut();
                if let Some(operation) = state.operation.as_mut() {
                    let result = match action {
                        OperationAction::Cancel => {
                            operation.cancel();
                            Ok(())
                        }
                        OperationAction::Replace => operation.resolve(Collision::Replace),
                        OperationAction::KeepBoth => operation.resolve(Collision::KeepBoth),
                        OperationAction::Skip => operation.resolve(Collision::Skip),
                        OperationAction::ReplaceAll => operation.resolve_all(Collision::Replace),
                        OperationAction::SkipAll => operation.resolve_all(Collision::Skip),
                    };
                    if let Err(error) = result {
                        state.browser.report_error(error.to_string());
                    }
                }
                context.request_redraw_in(bounds);
                return EventResult::Consumed;
            }
            if event.position().is_some_and(|p| frame.contains(p)) {
                return EventResult::Consumed;
            }
        }
        if matches!(event, ViewEvent::SelectAll) {
            let mut state = self.state.borrow_mut();
            if !state.path_focused
                && !state.search_focused
                && state.name_edit.is_none()
                && state.file_activation.is_none()
            {
                state.browser.select_all();
                state.last_click = None;
                context.request_redraw();
                return EventResult::Consumed;
            }
        }
        if matches!(event, ViewEvent::Delete) {
            let mut state = self.state.borrow_mut();
            if !state.path_focused
                && !state.search_focused
                && state.name_edit.is_none()
                && state.file_activation.is_none()
            {
                if Self::confirm_delete(
                    &mut state,
                    Point::new(layout.content.origin.x + UiSpacing::DEFAULT.extra_large, layout.content.origin.y + UiSpacing::DEFAULT.extra_large),
                    context,
                ) {
                    context.request_redraw();
                    return EventResult::Consumed;
                }
            }
        }
        let divider = layout.split(EmptyView, EmptyView);
        if divider.handle_event(layout.body, event, context).is_consumed() {
            return EventResult::Consumed;
        }
        if standard_ui::handle(self, &layout, event, context) {
            return EventResult::Consumed;
        }
        match event {
            ViewEvent::PointerPressed {
                position,
                button: PointerButton::Primary,
            } => {
                let mut state = self.state.borrow_mut();
                let target = hit_test(&layout, *position, &state);
                let clicked_path = match target {
                    Some(HitTarget::Entry(index)) => state
                        .browser
                        .entries()
                        .get(index)
                        .map(|entry| entry.path.clone()),
                    _ => None,
                };
                if let Some(edit) = state.name_edit.as_ref() {
                    if clicked_path.as_ref() == Some(&edit.path) {
                        return EventResult::Consumed;
                    }
                    if !Self::commit_name_edit(&mut state) {
                        context.request_redraw_in(layout.content);
                        return EventResult::Consumed;
                    }
                }
                state.path_focused = false;
                state.search_focused = false;
                let changed = Self::apply_target(&mut state, &layout, target);
                if changed {
                    context.request_redraw_in(bounds);
                }
                EventResult::Consumed
            }
            ViewEvent::PointerPressed {
                position,
                button: PointerButton::Secondary,
            } => {
                let mut state = self.state.borrow_mut();
                if !Self::commit_name_edit(&mut state) {
                    context.request_redraw_in(layout.content);
                    return EventResult::Consumed;
                }
                let target = hit_test(&layout, *position, &state);
                let sidebar_path = match target.as_ref() {
                    Some(HitTarget::Sidebar(index)) => state
                        .sidebar_items
                        .get(*index)
                        .map(|item| item.path.clone()),
                    _ => None,
                };
                state.context_sidebar_path = sidebar_path.clone();
                let selected_entry = if let Some(HitTarget::Entry(index)) = target.as_ref() {
                    let entry = state.browser.entries().get(*index).cloned().cloned();
                    if let Some(entry) = entry {
                        state.browser.context_select(entry.path.clone());
                        Some(entry)
                    } else {
                        None
                    }
                } else {
                    state.browser.clear_selection();
                    None
                };
                state.open_with_path = None;
                state.open_with_handlers.clear();
                let is_sidebar = sidebar_path.is_some();
                let mut items = if let Some(_path) = sidebar_path {
                    vec![ContextMenuItem {
                        command_id: CONTEXT_COMMAND_REMOVE_FROM_SIDEBAR,
                        label: String::from("Remove from Sidebar"),
                        enabled: true,
                        checked: false,
                        destructive: false,
                        separator: false,
                    }]
                } else if let Some(entry) = selected_entry {
                    let sidebar_contains = state
                        .sidebar_items
                        .iter()
                        .any(|item| item.path == entry.path);
                    state.open_with_path = (!entry.is_directory()).then(|| entry.path.clone());
                    state.open_with_handlers = if entry.is_directory() {
                        Vec::new()
                    } else {
                        match file_association::handlers(&entry.path) {
                            Ok(handlers) => handlers,
                            Err(error) => {
                                state.browser.report_error(error);
                                Vec::new()
                            }
                        }
                    };
                    let mut items = vec![ContextMenuItem {
                        command_id: CONTEXT_COMMAND_OPEN,
                        label: String::from("Open"),
                        enabled: true,
                        checked: false,
                        destructive: false,
                        separator: false,
                    }];
                    if !entry.is_directory() && state.browser.selection_count() == 1 {
                        items.push(ContextMenuItem {
                            command_id: CONTEXT_COMMAND_PREVIEW,
                            label: String::from("Quick Look"),
                            enabled: true,
                            checked: false,
                            destructive: false,
                            separator: false,
                        });
                        items.push(ContextMenuItem {
                            command_id: CONTEXT_COMMAND_OPEN_WITH,
                            label: String::from("Open With…"),
                            enabled: !state.open_with_handlers.is_empty(),
                            checked: false,
                            destructive: false,
                            separator: false,
                        });
                        items.push(ContextMenuItem {
                            command_id: CONTEXT_COMMAND_SET_DEFAULT,
                            label: String::from("Set Default Application…"),
                            enabled: !state.open_with_handlers.is_empty(),
                            checked: false,
                            destructive: false,
                            separator: false,
                        });
                    }
                    items.extend([
                        ContextMenuItem {
                            command_id: CONTEXT_COMMAND_ADD_TO_SIDEBAR,
                            label: String::from("Add to Sidebar"),
                            enabled: !sidebar_contains && state.browser.selection_count() == 1,
                            checked: false,
                            destructive: false,
                            separator: false,
                        },
                        ContextMenuItem {
                            command_id: 0,
                            label: String::new(),
                            enabled: false,
                            checked: false,
                            destructive: false,
                            separator: true,
                        },
                        ContextMenuItem {
                            command_id: CONTEXT_COMMAND_RENAME,
                            label: String::from("Rename"),
                            enabled: state.browser.selection_count() == 1,
                            checked: false,
                            destructive: false,
                            separator: false,
                        },
                        ContextMenuItem {
                            command_id: CONTEXT_COMMAND_DELETE,
                            label: String::from("Delete"),
                            enabled: true,
                            checked: false,
                            destructive: true,
                            separator: false,
                        },
                        ContextMenuItem {
                            command_id: 0,
                            label: String::new(),
                            enabled: false,
                            checked: false,
                            destructive: false,
                            separator: true,
                        },
                        ContextMenuItem {
                            command_id: CONTEXT_COMMAND_NEW_FOLDER,
                            label: String::from("New Folder"),
                            enabled: true,
                            checked: false,
                            destructive: false,
                            separator: false,
                        },
                        ContextMenuItem {
                            command_id: CONTEXT_COMMAND_RELOAD,
                            label: String::from("Reload"),
                            enabled: true,
                            checked: false,
                            destructive: false,
                            separator: false,
                        },
                    ]);
                    items
                } else {
                    vec![
                        ContextMenuItem {
                            command_id: CONTEXT_COMMAND_NEW_FOLDER,
                            label: String::from("New Folder"),
                            enabled: true,
                            checked: false,
                            destructive: false,
                            separator: false,
                        },
                        ContextMenuItem {
                            command_id: 0,
                            label: String::new(),
                            enabled: false,
                            checked: false,
                            destructive: false,
                            separator: true,
                        },
                        ContextMenuItem {
                            command_id: CONTEXT_COMMAND_RELOAD,
                            label: String::from("Reload"),
                            enabled: true,
                            checked: false,
                            destructive: false,
                            separator: false,
                        },
                    ]
                };
                if !is_sidebar {
                    let idle = state.operation.is_none();
                    let selected = state.browser.selected().is_some();
                    for (id, label, enabled) in [
                        (CONTEXT_COMMAND_COPY, "Copy", selected),
                        (CONTEXT_COMMAND_CUT, "Cut", selected && idle),
                        (
                            CONTEXT_COMMAND_PASTE,
                            "Paste",
                            idle && file_clipboard::get().is_some(),
                        ),
                    ] {
                        items.push(ContextMenuItem {
                            command_id: id,
                            label: label.into(),
                            enabled,
                            checked: false,
                            destructive: false,
                            separator: false,
                        });
                    }
                    if !idle {
                        for item in &mut items {
                            if matches!(
                                item.command_id,
                                CONTEXT_COMMAND_NEW_FOLDER
                                    | CONTEXT_COMMAND_RENAME
                                    | CONTEXT_COMMAND_DELETE
                            ) {
                                item.enabled = false;
                            }
                        }
                    }
                }
                Self::show_context_menu(&mut state, *position, items, context);
                context.request_redraw_in(layout.content);
                EventResult::Consumed
            }
            ViewEvent::ContextMenuResult {
                request_id,
                command_id,
            } => {
                let mut state = self.state.borrow_mut();
                if state.active_context_request != Some(*request_id) {
                    return EventResult::Ignored;
                }
                state.active_context_request = None;
                let sidebar_command = matches!(
                    *command_id,
                    Some(CONTEXT_COMMAND_ADD_TO_SIDEBAR | CONTEXT_COMMAND_REMOVE_FROM_SIDEBAR)
                );
                let changed = match command_id {
                    Some(CONTEXT_COMMAND_COPY) => Self::clipboard_selection(&mut state, Kind::Copy),
                    Some(CONTEXT_COMMAND_CUT) => Self::clipboard_selection(&mut state, Kind::Move),
                    Some(CONTEXT_COMMAND_PASTE) => Self::paste(&mut state),
                    Some(CONTEXT_COMMAND_OPEN) => Self::open_selected(&mut state),
                    Some(CONTEXT_COMMAND_PREVIEW) => {
                        if let Some(selected) = state.browser.selected() {
                            let paths = state
                                .browser
                                .entries()
                                .iter()
                                .filter(|entry| !entry.is_directory())
                                .map(|entry| entry.path.clone())
                                .collect();
                            self.quick_look.borrow_mut().show(paths, selected);
                        }
                        state.last_click = None;
                        true
                    }
                    Some(CONTEXT_COMMAND_OPEN_WITH) => {
                        let items = state
                            .open_with_handlers
                            .iter()
                            .enumerate()
                            .filter_map(|(index, handler)| {
                                let command_id = CONTEXT_COMMAND_OPEN_WITH_FIRST_HANDLER
                                    .checked_add(u32::try_from(index).ok()?)?;
                                Some(ContextMenuItem {
                                    command_id,
                                    label: handler.name.clone(),
                                    enabled: true,
                                    checked: false,
                                    destructive: false,
                                    separator: false,
                                })
                            })
                            .collect();
                        let anchor = state.context_anchor;
                        Self::show_context_menu(&mut state, anchor, items, context);
                        false
                    }
                    Some(CONTEXT_COMMAND_SET_DEFAULT) => {
                        let items = state
                            .open_with_handlers
                            .iter()
                            .enumerate()
                            .filter_map(|(index, handler)| {
                                let command_id = CONTEXT_COMMAND_SET_DEFAULT_FIRST_HANDLER
                                    .checked_add(u32::try_from(index).ok()?)?;
                                Some(ContextMenuItem {
                                    command_id,
                                    label: format!("Use {} by Default", handler.name),
                                    enabled: true,
                                    checked: false,
                                    destructive: false,
                                    separator: false,
                                })
                            })
                            .collect();
                        let anchor = state.context_anchor;
                        Self::show_context_menu(&mut state, anchor, items, context);
                        false
                    }
                    Some(CONTEXT_COMMAND_NEW_FOLDER) => {
                        let created = state.browser.create_folder();
                        if let Some(path) = created {
                            let name = path
                                .file_name()
                                .map(|name| name.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            Self::begin_rename(&mut state, path, name);
                        }
                        true
                    }
                    Some(CONTEXT_COMMAND_RENAME) => {
                        if state.browser.selection_count() != 1 {
                            return EventResult::Consumed;
                        }
                        let selected = state.browser.selected().map(Path::to_path_buf);
                        if let Some(path) = selected {
                            let name = path
                                .file_name()
                                .map(|name| name.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            Self::begin_rename(&mut state, path, name);
                        }
                        true
                    }
                    Some(CONTEXT_COMMAND_DELETE) => {
                        let anchor = state.context_anchor;
                        Self::confirm_delete(&mut state, anchor, context);
                        false
                    }
                    Some(CONTEXT_COMMAND_CONFIRM_DELETE) => {
                        if let Some(path) = state.pending_delete.take() {
                            Self::start_operations(&mut state, Kind::Delete, path)
                        } else {
                            false
                        }
                    }
                    Some(CONTEXT_COMMAND_CANCEL_DELETE) | None => {
                        state.pending_delete = None;
                        false
                    }
                    Some(CONTEXT_COMMAND_RELOAD) => {
                        state.browser.reload();
                        refresh_document_icons(&mut state);
                        true
                    }
                    Some(CONTEXT_COMMAND_ADD_TO_SIDEBAR) => {
                        Self::add_selected_to_sidebar(&mut state)
                    }
                    Some(CONTEXT_COMMAND_REMOVE_FROM_SIDEBAR) => {
                        Self::remove_context_item_from_sidebar(&mut state)
                    }
                    Some(command_id)
                        if *command_id >= CONTEXT_COMMAND_SET_DEFAULT_FIRST_HANDLER =>
                    {
                        let index =
                            (*command_id - CONTEXT_COMMAND_SET_DEFAULT_FIRST_HANDLER) as usize;
                        let path = state.open_with_path.clone();
                        let bundle_id = state
                            .open_with_handlers
                            .get(index)
                            .map(|handler| handler.bundle_id.clone());
                        match (path, bundle_id) {
                            (Some(path), Some(bundle_id)) => {
                                match file_association::set_default(&path, &bundle_id) {
                                    Ok(()) => {
                                        state.browser.clear_error();
                                        refresh_document_icons(&mut state);
                                    }
                                    Err(error) => state.browser.report_error(error),
                                }
                                true
                            }
                            _ => false,
                        }
                    }
                    Some(command_id) if *command_id >= CONTEXT_COMMAND_OPEN_WITH_FIRST_HANDLER => {
                        let index =
                            (*command_id - CONTEXT_COMMAND_OPEN_WITH_FIRST_HANDLER) as usize;
                        let path = state.open_with_path.clone();
                        let bundle_id = state
                            .open_with_handlers
                            .get(index)
                            .map(|handler| handler.bundle_id.clone());
                        match (path, bundle_id) {
                            (Some(path), Some(bundle_id)) => {
                                match file_association::open(&path, Some(&bundle_id)) {
                                    Ok(()) => state.browser.clear_error(),
                                    Err(error) => state.browser.report_error(error),
                                }
                                true
                            }
                            _ => false,
                        }
                    }
                    _ => false,
                };
                if changed {
                    state.scroll = 0.0;
                }
                if changed || sidebar_command {
                    context.request_redraw_in(bounds);
                }
                EventResult::Consumed
            }
            ViewEvent::ArrowLeft
            | ViewEvent::ArrowRight
            | ViewEvent::SelectLeft
            | ViewEvent::SelectRight => {
                let mut state = self.state.borrow_mut();
                if state.path_focused || state.search_focused || state.name_edit.is_some() {
                    return EventResult::Ignored;
                }
                let offset = if matches!(event, ViewEvent::ArrowLeft | ViewEvent::SelectLeft) {
                    -1
                } else {
                    1
                };
                let extend = matches!(event, ViewEvent::SelectLeft | ViewEvent::SelectRight)
                    && state.file_activation.is_none();
                state.browser.select_relative_modified(offset, extend);
                standard_ui::focus_selected(&layout, &mut state, context);
                context.request_redraw();
                EventResult::Consumed
            }
            ViewEvent::KeyPressed { key, modifiers } => {
                let mut state = self.state.borrow_mut();
                if modifiers.shortcut()
                    && !state.path_focused
                    && !state.search_focused
                    && state.name_edit.is_none()
                {
                    let handled = match key {
                        Key::Character('a' | 'A') if state.file_activation.is_none() => {
                            state.browser.select_all();
                            true
                        }
                        Key::Character('c' | 'C') => {
                            Self::clipboard_selection(&mut state, Kind::Copy)
                        }
                        Key::Character('x' | 'X') if state.operation.is_none() => {
                            Self::clipboard_selection(&mut state, Kind::Move)
                        }
                        Key::Character('v' | 'V') => Self::paste(&mut state),
                        _ => false,
                    };
                    if handled {
                        context.request_redraw_in(bounds);
                        return EventResult::Consumed;
                    }
                }
                let changed = match key {
                    Key::Escape if state.name_edit.is_some() => {
                        state.name_edit = None;
                        true
                    }
                    Key::Enter if state.name_edit.is_some() => Self::commit_name_edit(&mut state),
                    Key::Escape if state.path_focused => {
                        state.path_focused = false;
                        state.path_input.clear();
                        true
                    }
                    Key::Escape if state.search_focused => {
                        state.browser.clear_search();
                        state.search_focused = false;
                        state.scroll = 0.0;
                        true
                    }
                    Key::ArrowUp if !state.path_focused && state.name_edit.is_none() => {
                        let extend = modifiers.shift() && state.file_activation.is_none();
                        let offset = if state.browser.view_mode() == ViewMode::Grid {
                            -(grid_column_count(&layout) as isize)
                        } else {
                            -1
                        };
                        state.browser.select_relative_modified(offset, extend);
                        standard_ui::focus_selected(&layout, &mut state, context);
                        true
                    }
                    Key::ArrowDown if !state.path_focused && state.name_edit.is_none() => {
                        let extend = modifiers.shift() && state.file_activation.is_none();
                        let offset = if state.browser.view_mode() == ViewMode::Grid {
                            grid_column_count(&layout) as isize
                        } else {
                            1
                        };
                        state.browser.select_relative_modified(offset, extend);
                        standard_ui::focus_selected(&layout, &mut state, context);
                        true
                    }
                    Key::Enter if state.path_focused => {
                        let path = standard_ui::location_target(&state.path_input, &state.home_directory);
                        if Self::navigate(&mut state, path) {
                            state.path_focused = false;
                            state.path_input.clear();
                        }
                        true
                    }
                    Key::Enter => {
                        let opened = Self::open_selected(&mut state);
                        if opened {
                            state.scroll = 0.0;
                        }
                        opened
                    }
                    _ => false,
                };
                if changed {
                    context.request_redraw_in(bounds);
                    EventResult::Consumed
                } else {
                    EventResult::Ignored
                }
            }
            ViewEvent::FocusChanged { focused: false } => {
                let mut state = self.state.borrow_mut();
                let _ = Self::commit_name_edit(&mut state);
                state.path_focused = false;
                state.path_input.clear();
                state.search_focused = false;
                context.request_redraw_in(layout.toolbar);
                EventResult::Consumed
            }
            _ => EventResult::Ignored,
        }
    }
}

struct Layout {
    input: InputMode,
    metrics: InteractionMetrics,
    stacked_toolbar: bool,
    toolbar_field_width: f32,
    favorite_pitch: f32,
    heading_height: f32,
    list_header_height: f32,
    grid: GridInsets,
    grid_title_height: f32,
    grid_name_height: f32,
    tree_pitch: f32,
    bounds: Rect,
    body: Rect,
    sidebar_policy: SidebarWidth,
    sidebar_resize: (SidebarResizeState, &'static str),
    toolbar: Rect,
    sidebar: Rect,
    content: Rect,
    status: Rect,
    sidebar_width: f32,
}

impl Layout {
    #[cfg(test)]
    fn new(bounds: Rect) -> Self {
        Self::with_environment(bounds, WindowEnvironment::default())
    }
    #[cfg(test)]
    fn with_environment(bounds: Rect, environment: WindowEnvironment) -> Self {
        Self::with_theme(bounds, environment, &Theme::current())
    }
    #[cfg(test)]
    fn with_theme(bounds: Rect, environment: WindowEnvironment, theme: &Theme) -> Self {
        Self::with_sidebar(
            bounds, environment, theme, (SidebarResizeState::default(), "Sidebar"), 1.0,
        )
    }

    fn with_sidebar(
        bounds: Rect,
        environment: WindowEnvironment,
        theme: &Theme,
        sidebar_resize: (SidebarResizeState, &'static str),
        font_scale: f32,
    ) -> Self {
        let bounds = environment.content_bounds(bounds);
        let caption = theme.typography.style(TextRole::Caption);
        let heading_height = ui_size::CAPTION_HEIGHT.max((caption.line_height.max(caption.size) * font_scale).ceil());
        let title = theme.typography.style(TextRole::TitleSmall);
        let grid_title_height = UiSpacing::DEFAULT.double_extra_large.max((title.line_height.max(title.size) * font_scale).ceil());
        let list_header_height = theme.layout.compact_control_height
            .max(heading_height + theme.spacing.small);
        let mut metrics = InteractionMetrics::new(theme, environment.input_mode);
        let name_style = theme.typography.style(grid_name_role(environment.input_mode));
        let grid = GridInsets::new(theme);
        let grid_name_height = theme.layout.compact_control_height
            .max((name_style.line_height.max(name_style.size) * font_scale).ceil());
        let touch = environment.input_mode == InputMode::Touch;
        let stacked_toolbar = touch
            && bounds.size.width
                < theme.layout.navigation_sidebar_width
                    + metrics.control_height * 4.0
                    + theme.layout.form_control_width * 2.0;
        let toolbar_height = if stacked_toolbar {
            metrics.toolbar_height + metrics.control_height + theme.spacing.small
        } else {
            metrics.toolbar_height
        };
        let body = Rect::new(
            bounds.origin.x,
            bounds.origin.y + toolbar_height,
            bounds.size.width,
            (bounds.size.height - toolbar_height).max(0.),
        );
        let preferred = if touch {
            theme.layout.navigation_sidebar_width.min(body.size.width * ui_size::SIDEBAR_FRACTION)
        } else {
            theme.layout.navigation_sidebar_width
        };
        let sidebar_policy = SidebarWidth::Flexible {
            minimum: ui_size::SIDEBAR_MIN.min(body.size.width * ui_size::SIDEBAR_FRACTION),
            ideal: Some(preferred),
            maximum: preferred.max(ui_size::SIDEBAR_MAX),
        };
        let (sidebar, _, content) =
            files_split(EmptyView, EmptyView, sidebar_policy, &sidebar_resize)
                .content_regions(body, theme);
        let sidebar_width = sidebar.size.width;
        let grid_width = (content.size.width - grid.side * 2.0).max(1.0);
        let name_insets = grid.label * 2.0;
        metrics.grid_cell.width = ((metrics.grid_cell.width - name_insets) * font_scale.max(1.0)
            + name_insets)
            .ceil()
            .min(grid_width);
        metrics.grid_cell.height = metrics.grid_cell.height.max(
            grid.label_top() + grid_name_height + theme.spacing.extra_small,
        );
        let status_height = (heading_height + ui_size::STATUS_PADDING).min(content.size.height);
        Self {
            input: environment.input_mode,
            metrics,
            stacked_toolbar,
            toolbar_field_width: theme.layout.form_control_width,
            favorite_pitch: metrics.sidebar_row_height,
            heading_height,
            list_header_height,
            grid,
            grid_title_height,
            grid_name_height,
            tree_pitch: if touch { metrics.row_height } else { UiSpacing::DEFAULT.double_extra_large },
            bounds,
            body,
            sidebar_policy,
            sidebar_resize,
            toolbar: Rect::new(
                bounds.origin.x,
                bounds.origin.y,
                bounds.size.width,
                toolbar_height,
            ),
            sidebar,
            content: Rect::new(
                content.origin.x,
                content.origin.y,
                content.size.width,
                content.size.height - status_height,
            ),
            status: Rect::new(
                content.origin.x,
                content.origin.y + content.size.height - status_height,
                content.size.width,
                status_height,
            ),
            sidebar_width,
        }
    }
    fn split<Sidebar, Detail>(
        &self,
        sidebar: Sidebar,
        detail: Detail,
    ) -> NavigationSplitView<Sidebar, Detail> {
        files_split(sidebar, detail, self.sidebar_policy, &self.sidebar_resize)
    }

    fn header_height(&self, mode: ViewMode) -> f32 {
        match mode {
            ViewMode::List => self.list_header_height,
            ViewMode::Grid => self.grid.top + self.grid_title_height + self.grid.bottom,
        }
    }

    fn favorite_heading(&self, scroll: f32) -> Rect {
        Rect::new(
            self.sidebar.origin.x + UiSpacing::DEFAULT.large,
            self.sidebar.origin.y + UiSpacing::DEFAULT.large - scroll,
            (self.sidebar_width - ui_size::SIDEBAR_RESERVED).max(0.0),
            self.heading_height,
        )
    }

    fn favorite_start(&self) -> f32 {
        self.heading_height + UiSpacing::DEFAULT.extra_large
    }

    fn favorite_rect(&self, index: usize, scroll: f32) -> Rect {
        Rect::new(
            self.sidebar.origin.x + UiSpacing::DEFAULT.small,
            self.sidebar.origin.y + self.favorite_start() + index as f32 * self.favorite_pitch - scroll,
            (self.sidebar_width - UiSpacing::DEFAULT.large).max(0.0),
            if self.input == InputMode::Touch {
                self.metrics.control_height
            } else {
                ui_size::FAVORITE_HEIGHT
            },
        )
    }
    fn disclosure_width(&self) -> f32 {
        if self.input == InputMode::Touch {
            self.metrics.control_height
        } else {
            ui_size::ICON
        }
    }
}

#[test]
fn expanded_caption_fonts_reserve_space_for_headings_and_the_status_line() {
    let bounds = Rect::new(0., 0., 920., 640.);
    for mut theme in [Theme::MATERIAL_LIGHT, Theme::MATERIAL_DARK] {
        theme.typography.caption.size = 26.0;
        theme.typography.caption.line_height = 32.0;
        let layout = Layout::with_theme(bounds, WindowEnvironment::default(), &theme);
        let first = layout.favorite_rect(0, 0.0);
        assert!(first.origin.y - layout.sidebar.origin.y - 16.0 >= 36.0,
            "caption line exceeds its allocated height");
        assert!(layout.status.size.height >= 32.0);
        assert_eq!(layout.content.origin.y + layout.content.size.height, layout.status.origin.y);
    }
}

fn files_split<Sidebar, Detail>(
    sidebar: Sidebar,
    detail: Detail,
    policy: SidebarWidth,
    resize: &(SidebarResizeState, &'static str),
) -> NavigationSplitView<Sidebar, Detail> {
    NavigationSplitView::new(sidebar, detail)
        .sidebar_width(policy)
        .sidebar_insets(viewkit::edge_insets::EdgeInsets::ZERO)
        .resizable_sidebar(resize.0.clone(), resize.1)
}

fn paint_toolbar(layout: &Layout, state: &FilesState, context: &mut PaintContext<'_>) {
    standard_ui::paint_toolbar(layout, state, context);
}

fn tree_start_y(layout: &Layout, state: &FilesState) -> f32 {
    layout.sidebar.origin.y + layout.favorite_start() + state.sidebar_items.len() as f32 * layout.favorite_pitch + UiSpacing::DEFAULT.extra_large
        - state.sidebar_scroll
}
fn tree_row_rect(layout: &Layout, state: &FilesState, index: usize) -> Rect {
    Rect::new(
        layout.sidebar.origin.x + UiSpacing::DEFAULT.small,
        tree_start_y(layout, state) + index as f32 * layout.tree_pitch,
        layout.sidebar_width - UiSpacing::DEFAULT.large,
        layout.tree_pitch - 2.0,
    )
}
fn maximum_sidebar_scroll(layout: &Layout, state: &FilesState) -> f32 {
    (layout.favorite_start()
        + state.sidebar_items.len() as f32 * layout.favorite_pitch
        + UiSpacing::DEFAULT.extra_large
        + state.folder_tree.rows().len() as f32 * layout.tree_pitch
        + UiSpacing::DEFAULT.medium
        - layout.sidebar.size.height)
        .max(0.0)
}

fn list_columns(bounds: Rect) -> [Rect; 4] {
    let theme = Theme::current();
    let gap = theme.spacing.medium;
    let width = bounds.size.width.max(0.);
    // Content columns use the spacing grid, not button minimum widths.
    let unit = theme.spacing.extra_large;
    let name_min = unit * ui_size::NAME_EM;
    let size_width = if width >= unit * ui_size::METADATA_EM + gap * 3. {
        unit * ui_size::SIZE_EM
    } else {
        0.
    };
    let kind_width = if width >= name_min + unit * ui_size::METADATA_EM + gap * 4. {
        unit * ui_size::KIND_EM
    } else {
        0.
    };
    let date_width = if width >= name_min + unit * (ui_size::METADATA_EM + ui_size::DATE_EM) + gap * 5. {
        unit * ui_size::DATE_EM
    } else {
        0.
    };
    let visible = 1
        + usize::from(size_width > 0.)
        + usize::from(kind_width > 0.)
        + usize::from(date_width > 0.);
    let name_width =
        (width - gap * (visible + 1) as f32 - size_width - kind_width - date_width).max(0.);
    let mut x = bounds.origin.x + gap;
    [name_width, date_width, size_width, kind_width].map(|width| {
        let rect = Rect::new(x, bounds.origin.y, width, bounds.size.height);
        if width > 0. {
            x += width + gap;
        }
        rect
    })
}

fn hit_test(layout: &Layout, point: Point, state: &FilesState) -> Option<HitTarget> {
    if layout.sidebar.contains(point) {
        for index in 0..state.sidebar_items.len() {
            let row = layout.favorite_rect(index, state.sidebar_scroll);
            if row.contains(point) {
                return Some(HitTarget::Sidebar(index));
            }
        }
    }
    if layout.sidebar.contains(point) {
        for (index, row) in state.folder_tree.rows().iter().enumerate() {
            let rect = tree_row_rect(layout, state, index);
            if rect.contains(point) {
                let indent = (row.depth as f32 * UiSpacing::DEFAULT.large).min((layout.sidebar_width - ui_size::TREE_MIN_CONTENT).max(0.0));
                return Some(
                    if point.x < rect.origin.x + indent + layout.disclosure_width() && row.expandable {
                        HitTarget::TreeExpand(index)
                    } else {
                        HitTarget::TreeNavigate(index)
                    },
                );
            }
        }
    }
    if layout.content.contains(point) {
        let count = state.browser.entries().len();
        let mode = state.browser.view_mode();
        let header_height = layout.header_height(mode);
        if point.y < layout.content.origin.y + header_height {
            return Some(HitTarget::Content);
        }
        let index = match mode {
            ViewMode::List => {
                let relative = point.y
                    - layout.content.origin.y
                    - header_height
                    + state.scroll;
                (relative >= 0.0)
                    .then_some((relative / layout.metrics.row_height) as usize)
            }
            ViewMode::Grid => {
                let columns = grid_column_count(&layout);
                let left = layout.content.origin.x + layout.grid.side;
                let x = point.x - left;
                let y =
                    point.y - layout.content.origin.y - header_height - UiSpacing::DEFAULT.medium + state.scroll;
                if y >= 0.0
                    && x >= 0.0
                    && (x / layout.metrics.grid_cell.width) < columns as f32
                {
                    Some(
                        (y / layout.metrics.grid_cell.height) as usize * columns
                            + (x / layout.metrics.grid_cell.width) as usize,
                    )
                } else {
                    None
                }
            }
        };
        return Some(
            index
                .filter(|index| *index < count)
                .map(HitTarget::Entry)
                .unwrap_or(HitTarget::Content),
        );
    }
    None
}

fn maximum_scroll(layout: &Layout, state: &FilesState) -> f32 {
    let count = state.browser.entries().len();
    let content_height = match state.browser.view_mode() {
        ViewMode::List => {
            layout.header_height(ViewMode::List) + count as f32 * layout.metrics.row_height
        }
        ViewMode::Grid => {
            let columns = grid_column_count(&layout);
            layout.header_height(ViewMode::Grid)
                + ui_size::GRID_VERTICAL_PADDING
                + count.div_ceil(columns) as f32 * layout.metrics.grid_cell.height
        }
    };
    (content_height - layout.content.size.height).max(0.0)
}

fn grid_name_role(input: InputMode) -> TextRole {
    match input {
        InputMode::Touch => TextRole::Label,
        InputMode::Pointer => TextRole::Caption,
    }
}

fn grid_column_count(layout: &Layout) -> usize {
    ((layout.content.size.width - layout.grid.side * 2.0) / layout.metrics.grid_cell.width)
        .floor()
        .max(1.0) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_columns_prioritize_names_and_hide_optional_metadata_when_narrow() {
        let wide = list_columns(Rect::new(0., 0., 680., 28.));
        assert!(wide.iter().all(|column| column.size.width > 0.));
        let narrow = list_columns(Rect::new(0., 0., 400., 28.));
        assert_eq!(narrow[1].size.width, 0.);
        assert_eq!(narrow[3].size.width, 0.);
        assert!(narrow[0].size.width > narrow[2].size.width);
        for width in [160., 220., 400., 680., 1200.] {
            let mut right = 0.;
            for column in list_columns(Rect::new(0., 0., width, 28.)) {
                if column.size.width == 0. {
                    continue;
                }
                assert!(column.origin.x >= right);
                right = column.origin.x + column.size.width;
                assert!(right <= width);
            }
        }
    }

    #[test]
    fn keyboard_copy_and_paste_runs_job_and_selects_completed_file() {
        let root = std::env::temp_dir().join(format!("files-ui-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("destination")).unwrap();
        std::fs::write(root.join("note.txt"), b"clipboard copy").unwrap();
        let view = FilesView::new_with_activation(root.clone(), Language::English, None, None);
        view.state
            .borrow_mut()
            .browser
            .select(root.join("note.txt"));
        let bounds = Rect::new(0.0, 0.0, 920.0, 640.0);
        let theme = Theme::current();
        let mut measurer = viewkit::typography::TextMeasurer::new();
        let mut context = EventContext::new(&theme, &theme.typography, &mut measurer);
        let shortcut = |key| ViewEvent::KeyPressed {
            key: Key::Character(key),
            modifiers: viewkit::platform::KeyModifiers::from_bits(
                viewkit::platform::KeyModifiers::CONTROL,
            ),
        };
        assert!(
            view.handle_event(bounds, &shortcut('c'), &mut context)
                .is_consumed()
        );
        view.state
            .borrow_mut()
            .browser
            .navigate(root.join("destination"));
        assert!(
            view.handle_event(bounds, &shortcut('v'), &mut context)
                .is_consumed()
        );
        assert!(view.state.borrow().operation.is_some());
        for _ in 0..100 {
            view.advance_operation();
            if view.state.borrow().operation.is_none() {
                break;
            }
        }
        assert_eq!(
            std::fs::read(root.join("destination/note.txt")).unwrap(),
            b"clipboard copy"
        );
        assert_eq!(
            view.state.borrow().browser.selected(),
            Some(root.join("destination/note.txt").as_path())
        );
        assert!(root.join("note.txt").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_files_sidebar_exposes_resize_focus_and_retains_its_width_across_reflow() {
        use viewkit::accessibility::AccessibilityRole;
        use viewkit::draw_command::DisplayList;
        use viewkit::typography::TextMeasurer;
        let fixture = std::env::temp_dir().join(format!("files-sidebar-resize-{}", std::process::id()));
        std::fs::create_dir(&fixture).unwrap();
        for (theme, language, label) in [
            (Theme::MATERIAL_LIGHT, Language::Japanese, "サイドバー"),
            (Theme::MATERIAL_DARK, Language::English, "Sidebar"),
        ] {
            let view = FilesView::new_with_activation(fixture.clone(), language, None, None);
            let bounds = Rect::new(0., 0., 920., 640.);
            let environment = WindowEnvironment::default();
            let initial = view.layout(bounds, environment, &theme, 1.0);
            let mut measure = TextMeasurer::new();
            let mut draw = DisplayList::new();
            let mut nodes = Vec::new();
            view.paint(
                bounds,
                &mut PaintContext::new(&mut draw, &theme, &theme.typography, &mut measure)
                    .with_accessibility_nodes(&mut nodes),
            );
            let handle = nodes.iter().find(|node| node.role == AccessibilityRole::Separator
                && node.label.as_deref() == Some(label)).unwrap();
            assert!(handle.focusable);
            assert_eq!(handle.numeric_value, Some(initial.sidebar_width));
            let mut events = EventContext::new(&theme, &theme.typography, &mut measure);
            view.handle_event(
                bounds,
                &ViewEvent::KeyboardFocusRequested { bounds: Some(handle.bounds) },
                &mut events,
            );
            assert!(view.handle_event(
                bounds,
                &ViewEvent::KeyPressed { key: Key::ArrowRight, modifiers: Default::default() },
                &mut events,
            ).is_consumed());
            let keyboard = view.layout(bounds, environment, &theme, 1.0);
            assert!(keyboard.sidebar_width > initial.sidebar_width);
            let origin = Point::new(keyboard.sidebar_width + 0.5, keyboard.body.origin.y + 165.);
            for event in [
                ViewEvent::PointerPressed { position: origin, button: PointerButton::Primary },
                ViewEvent::PointerMoved { position: Point::new(origin.x + 46., origin.y) },
                ViewEvent::PointerReleased {
                    position: Point::new(origin.x + 46., origin.y),
                    button: PointerButton::Primary,
                },
            ] {
                assert!(view.handle_event(bounds, &event, &mut events).is_consumed());
            }
            let pointer = view.layout(bounds, environment, &theme, 1.0);
            assert!(pointer.sidebar_width >= keyboard.sidebar_width + 40.);
            assert!(pointer.content.origin.x > keyboard.content.origin.x);
            let narrower = view.layout(Rect::new(0., 0., 515., 640.), environment, &theme, 1.0);
            assert!(narrower.sidebar_width < pointer.sidebar_width);
            assert!(narrower.content.size.width >= 320.);
            assert_eq!(view.clone().layout(bounds, environment, &theme, 1.0).sidebar_width, pointer.sidebar_width);
        }
        std::fs::remove_dir(fixture).unwrap();
    }

    #[test]
    fn conflict_keep_both_button_resumes_a_paused_job() {
        let root = std::env::temp_dir().join(format!("files-ui-conflict-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("destination")).unwrap();
        std::fs::write(root.join("note.txt"), b"new").unwrap();
        std::fs::write(root.join("destination/note.txt"), b"old").unwrap();
        let view = FilesView::new_with_activation(root.join("destination"), Language::English, None, None);
        FilesView::start_operation(
            &mut view.state.borrow_mut(),
            Kind::Copy,
            root.join("note.txt"),
        );
        let bounds = Rect::new(0.0, 0.0, 920.0, 640.0);
        let theme = Theme::current();
        let mut measurer = viewkit::typography::TextMeasurer::new();
        let mut list = viewkit::draw_command::DisplayList::new();
        view.paint(
            bounds,
            &mut PaintContext::new(&mut list, &theme, &theme.typography, &mut measurer),
        );
        let content = view.layout(bounds, WindowEnvironment::default(), &theme, 1.0).content;
        let frame = FilesView::operation_button(FilesView::operation_frame(bounds, content), 2);
        let position = Point::new(frame.origin.x + 20.0, frame.origin.y + 12.0);
        let mut context = EventContext::new(&theme, &theme.typography, &mut measurer);
        view.handle_event(
            bounds,
            &ViewEvent::PointerPressed {
                position,
                button: PointerButton::Primary,
            },
            &mut context,
        );
        view.handle_event(
            bounds,
            &ViewEvent::PointerReleased {
                position,
                button: PointerButton::Primary,
            },
            &mut context,
        );
        for _ in 0..100 {
            view.advance_operation();
            if view.state.borrow().operation.is_none() {
                break;
            }
        }
        assert_eq!(
            std::fs::read(root.join("destination/note.txt")).unwrap(),
            b"old"
        );
        assert_eq!(
            std::fs::read(root.join("destination/note 2.txt")).unwrap(),
            b"new"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn default_sidebar_uses_standard_home_directories_in_order() {
        let home = Path::new("/home/tester");
        let items = sidebar_items(home, &SidebarBookmarks::default(), Language::English);
        assert_eq!(
            items
                .iter()
                .map(|item| item.label.as_str())
                .collect::<Vec<_>>(),
            DEFAULT_SIDEBAR_DIRECTORIES.map(|(name, _)| name)
        );
        assert_eq!(items[0].path, home.join("Desktop"));
        assert_eq!(items[5].path, home.join("Pictures"));
    }

    #[test]
    fn default_sidebar_navigation_handles_missing_and_existing_folders() {
        let root = std::env::temp_dir().join(format!("files-sidebar-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let view = FilesView::new_with_activation(root.clone(), Language::English, None, None);
        let mut state = view.state.borrow_mut();
        state.home_directory = root.clone();
        state.sidebar_items = sidebar_items(&root, &SidebarBookmarks::default(), Language::English);
        let downloads = root.join("Downloads");
        let index = state
            .sidebar_items
            .iter()
            .position(|item| item.path == downloads)
            .unwrap();

        assert!(!FilesView::activate_sidebar_item(&mut state, index));
        assert_eq!(state.browser.current_dir(), root);
        assert_eq!(state.browser.selection_count(), 0);
        assert!(!state.browser.can_go_back());

        std::fs::create_dir(&downloads).unwrap();
        assert!(FilesView::activate_sidebar_item(&mut state, index));
        assert_eq!(state.browser.current_dir(), downloads);
        assert_eq!(state.browser.selection_count(), 0);
        assert!(state.browser.go_back());
        assert_eq!(state.browser.current_dir(), root);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn supplied_file_icons_decode() {
        assert!(SvgData::decode(include_bytes!("../appicon.svg")).is_ok());
        assert!(SvgData::decode(APPLICATION_SVG).is_ok());
        assert!(SvgData::decode(FOLDER_SVG).is_ok());
        assert!(SvgData::decode(FILE_SVG).is_ok());
    }

    #[test]
    fn applications_use_application_icon() {
        let applications = FileEntry {
            path: PathBuf::from("/applications"),
            name: "applications".to_owned(),
            kind: EntryKind::Directory,
            size: 0,
            modified: String::new(),
        };
        let app_bundle = FileEntry {
            path: PathBuf::from("/applications/Files.app"),
            name: "Files.app".to_owned(),
            kind: EntryKind::Application,
            size: 0,
            modified: String::new(),
        };

        assert!(uses_application_icon(&applications));
        assert!(uses_application_icon(&app_bundle));
    }
}
